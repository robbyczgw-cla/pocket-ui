//! Curator's pages (docs/CURATOR.md "Screens"): what a press on them does. The App opens them, keeps them, acts on
//! what they ask for and paints them (`app_curator.rs`); nothing here touches files or the screen, so every path is
//! a plain test.

use std::time::{Duration, Instant};

use crate::curator::echoes::Echo;
use crate::curator::sort::Order;
use crate::curator::{Facet, Index, Lens};
use crate::pad::{Button, PadEvent, PadState};

const CONFIRM: Button = Button::East;
const CANCEL: Button = Button::South;
/// L1/R1 move this many rows.
const PAGE: usize = 6;

/// Which column of the Lens has the selection.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Col {
    Facets,
    Values,
}

/// What a press on the Lens asks for.
#[derive(Debug, PartialEq, Eq)]
pub enum LensOut {
    None,
    Back,
    /// START: the games.
    Show,
    /// X: save as a smart shelf.
    Save,
    /// SELECT: the order of the games (a sheet of [`Order::ALL`]).
    Order,
}

/// The Lens: facets on the left, the selected facet's values on the right with their counts.
#[derive(Clone, Debug, Default)]
pub struct LensPage {
    pub lens: Lens,
    pub col: Option<Col>,
    /// Index into the shown facets, and into the selected facet's values.
    pub facet: usize,
    pub value: usize,
    /// Editing this smart shelf (X saves over it).
    pub shelf: Option<usize>,
    /// The order START shows the games in, and X saves with a shelf.
    pub order: Order,
}

fn step(at: usize, b: Button, len: usize) -> usize {
    let last = len.saturating_sub(1);
    match b {
        Button::Up => at.saturating_sub(1),
        Button::Down => (at + 1).min(last),
        Button::L1 => at.saturating_sub(PAGE),
        Button::R1 => (at + PAGE).min(last),
        _ => at,
    }
}

/// X on the Lens: its picks become a smart shelf. A label of its own, not the game's "Save" (Japanese セーブ is a game's
/// save; the shelf is 保存).
pub const SAVE: &str = "Save shelf";

impl LensPage {
    pub fn new(lens: Lens, shelf: Option<usize>) -> LensPage {
        LensPage { lens, col: Some(Col::Facets), facet: 0, value: 0, shelf, order: Order::Name }
    }

    pub fn column(&self) -> Col {
        self.col.unwrap_or(Col::Facets)
    }

    /// The facet the selection is on, among those `index` shows.
    pub fn selected_facet(&self, index: &Index) -> Option<Facet> {
        index.shown_facets().get(self.facet).copied()
    }

    /// Keeps the selection inside what the index offers (it may have been rebuilt with fewer facets or values).
    pub fn clamp(&mut self, index: &Index) {
        let facets = index.shown_facets();
        self.facet = self.facet.min(facets.len().saturating_sub(1));
        let n = facets.get(self.facet).map_or(0, |f| index.facet(*f).values.len());
        self.value = self.value.min(n.saturating_sub(1));
    }

    pub fn press(&mut self, b: Button, index: &Index) -> LensOut {
        self.clamp(index);
        let facets = index.shown_facets();
        let values = facets.get(self.facet).map_or(0, |f| index.facet(*f).values.len());
        match (b, self.column()) {
            (b, _) if b == CANCEL => return LensOut::Back,
            (Button::Start, _) => return LensOut::Show,
            (Button::North, _) => return LensOut::Save,
            (Button::Select, _) => return LensOut::Order,
            (Button::West, _) => {
                if let Some(f) = facets.get(self.facet) {
                    self.lens.clear(*f);
                }
            }
            (Button::Up | Button::Down | Button::L1 | Button::R1, Col::Facets) => {
                let to = step(self.facet, b, facets.len());
                if to != self.facet {
                    self.facet = to;
                    self.value = 0;
                }
            }
            (Button::Up | Button::Down | Button::L1 | Button::R1, Col::Values) => self.value = step(self.value, b, values),
            (Button::Right, Col::Facets) | (CONFIRM, Col::Facets) if values > 0 => self.col = Some(Col::Values),
            (Button::Left, Col::Values) => self.col = Some(Col::Facets),
            (CONFIRM, Col::Values) => {
                if let Some(f) = facets.get(self.facet) {
                    if let Some(v) = index.facet(*f).values.get(self.value) {
                        let key = v.key.clone();
                        self.lens.toggle(*f, &key);
                    }
                }
            }
            _ => {}
        }
        LensOut::None
    }

    /// What a Y going down here is about (`ClearKey`); None with nothing picked, where Y has nothing to do.
    pub fn clear_spot(&self, index: &Index) -> Option<ClearSpot> {
        if self.lens.is_empty() {
            return None;
        }
        Some(ClearSpot { shelf: self.shelf, at: self.facet, facet: self.selected_facet(index)? })
    }

    /// Where the page stands, for the UI sounds and haptics.
    pub fn mark(&self) -> (usize, usize, Col, usize) {
        (self.facet, self.value, self.column(), self.lens.picks.values().map(Vec::len).sum())
    }

    /// The bar: A, START Show and B always, then what this moment needs most (before 0.9: a bar with four places always
    /// showed X Save, also with nothing picked, and never Y Clear or SELECT Order, the one way to sort the games):
    /// X Save once anything is picked, then Y Clear where the facet under the cursor has picks (only there), else SELECT Order. Every
    /// key stays in the list (a wider bar shows more, a TV remote's sheet offers them all).
    pub fn hints_at(&self, index: &Index) -> Vec<(&'static str, &'static str)> {
        let here = index.shown_facets().get(self.facet).is_some_and(|f| !self.lens.keys(*f).is_empty());
        let any = !self.lens.is_empty();
        let a = if self.column() == Col::Values { "Pick" } else { "Open" };
        // Once something is picked, saving it as a shelf comes first (Clear in its place hid the
        // shelf's one cue on the Brick); A on a pick takes it off again.
        let mut h = vec![("A", a), ("START", "Show")];
        if any {
            h.push(("X", SAVE));
        }
        if here {
            h.push(("Y", "Clear"));
        }
        h.push(("SELECT", "Order"));
        if !any {
            h.push(("X", SAVE));
        }
        // Without picks in this facet Y clears nothing: no hint for it (it took X Save's place on the Brick).
        h.push(("B", "Back"));
        h
    }

    /// The bar's hints before the library is read (nothing picked, nothing to clear).
    pub fn hints(&self) -> Vec<(&'static str, &'static str)> {
        let a = if self.column() == Col::Values { "Pick" } else { "Open" };
        vec![("A", a), ("START", "Show"), ("SELECT", "Order"), ("X", SAVE), ("B", "Back")]
    }
}

/// How long Y stays down on the Lens before it clears every filter: as long as SELECT's hold (`select_key::HOLD`), longer
/// than X's on a game, because a whole filter is more work to pick again than a box is to close.
pub const CLEAR_HOLD: Duration = Duration::from_millis(500);

/// What a Y on the Lens clears.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Clear {
    /// The picks of the highlighted facet (Y let go before [`CLEAR_HOLD`]).
    Facet,
    /// Every pick (Y held).
    All,
}

/// Where on the Lens Y went down. Its release and its hold count only while the page still stands there: the same shelf
/// being edited, the same facet in the same place (an index made anew may move or drop it).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ClearSpot {
    shelf: Option<usize>,
    at: usize,
    facet: Facet,
}

/// Y on the Lens: a tap clears the highlighted facet on its release, a hold clears every filter while Y is still down.
/// Nothing is cleared as Y goes down, so a hold is one step and not two.
#[derive(Default, Debug)]
pub struct ClearKey {
    /// When Y went down, on which controller and where, while it has not become a hold.
    armed: Option<(Instant, usize, ClearSpot)>,
}

impl ClearKey {
    /// `b` went down on the Lens; `spot`: `LensPage::clear_spot`. True when it was Y with something to clear: its release or
    /// its hold decides.
    pub fn pressed(&mut self, b: Button, source: usize, spot: Option<ClearSpot>, now: Instant) -> bool {
        self.armed = spot.filter(|_| b == Button::West).map(|spot| (now, source, spot));
        self.armed.is_some()
    }

    /// `PadState::merge`, with the release of the Y that waits here kept. All controllers together have one Y, and that one is
    /// up only once the last of them let go: the release of the controller whose Y this is would be lost while another holds
    /// its own, and come later under this one's number. So it is passed on as it happens; the other's release then finds
    /// nothing waiting. Everything else is the merged pad's.
    pub fn merge(&self, pad: &mut PadState, ev: PadEvent) -> Vec<PadEvent> {
        let own = match (&ev, self.armed) {
            (PadEvent::Button { source, button: Button::West, pressed: false }, Some((_, from, _))) if *source == from => Some(ev.clone()),
            _ => None,
        };
        let mut merged = pad.merge(ev);
        if merged.is_empty() {
            merged.extend(own);
        }
        merged
    }

    /// Any other input while Y is held ends it: another button, a stick or trigger moved past the activity threshold, its
    /// own controller going away (another one that goes away is no input).
    pub fn cancel_on_pad(&mut self, ev: &PadEvent) {
        let cancels = match ev {
            PadEvent::Button { button, pressed: true, .. } => *button != Button::West,
            PadEvent::Axis { .. } => crate::pad::counts_as_input(ev),
            PadEvent::Disconnected { source } => self.armed.is_some_and(|(_, from, _)| from == *source),
            _ => false,
        };
        if cancels {
            self.armed = None;
        }
    }

    /// `b` went up: the facet when Y was let go before [`CLEAR_HOLD`], everything when after it (a busy frame came late to
    /// `due`: the hold is not lost to a tap). Another controller's release is not this Y's.
    pub fn released(&mut self, b: Button, source: usize, spot: Option<ClearSpot>, now: Instant) -> Option<Clear> {
        let (at, from, armed) = self.armed?;
        if b != Button::West || source != from {
            return None;
        }
        self.armed = None;
        if spot != Some(armed) {
            return None;
        }
        Some(if now.saturating_duration_since(at) < CLEAR_HOLD { Clear::Facet } else { Clear::All })
    }

    /// Everything, once Y has been down for [`CLEAR_HOLD`] on the same spot, while it is still held (once per press).
    pub fn due(&mut self, spot: Option<ClearSpot>, now: Instant) -> Option<Clear> {
        let (at, _, armed) = self.armed?;
        if spot != Some(armed) {
            self.armed = None;
            return None;
        }
        if now.saturating_duration_since(at) < CLEAR_HOLD {
            return None;
        }
        self.armed = None;
        Some(Clear::All)
    }

    /// When `due` will have something, for the loop's wake-up.
    pub fn wake(&self) -> Option<Instant> {
        self.armed.map(|(at, ..)| at + CLEAR_HOLD)
    }

    /// The page, the focus or the finger on the screen took over: this Y clears nothing.
    pub fn disarm(&mut self) {
        self.armed = None;
    }
}

/// What a press on a list of games (Echoes, Versions) asks for.
#[derive(Debug, PartialEq, Eq)]
pub enum ListOut {
    None,
    Back,
    /// A: start this entry's game.
    Play(usize),
    /// X on Echoes: the entry's card.
    Details(usize),
    /// Y on Versions: this entry is the preferred version.
    Prefer(usize),
}

/// The full Echoes of a game: up to 12 with covers and reasons.
#[derive(Clone, Debug, Default)]
pub struct EchoesPage {
    /// The seed, as the catalog numbers it, and its name.
    pub seed: usize,
    pub seed_name: String,
    pub echoes: Vec<Echo>,
    pub sel: usize,
    /// "Not on this device" (Settings → Curator): names only, from gamedb.
    pub elsewhere: Vec<String>,
    /// "Why these?": the games of your taste profile that changed the order (`Index::why`), if any.
    pub why: Option<String>,
}

impl EchoesPage {
    pub fn press(&mut self, b: Button) -> ListOut {
        match b {
            b if b == CANCEL => ListOut::Back,
            b if b == CONFIRM && !self.echoes.is_empty() => ListOut::Play(self.sel),
            Button::North if !self.echoes.is_empty() => ListOut::Details(self.sel),
            Button::Up | Button::Down | Button::L1 | Button::R1 => {
                self.sel = step(self.sel, b, self.echoes.len());
                ListOut::None
            }
            _ => ListOut::None,
        }
    }

    pub fn hints(&self) -> Vec<(&'static str, &'static str)> {
        if self.echoes.is_empty() {
            return vec![("B", "Back")];
        }
        vec![("A", "Play"), ("X", "Details"), ("B", "Back")]
    }
}

/// One version of a game on the Versions page.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct VersionRow {
    /// The catalog's number of the version.
    pub game: usize,
    /// System id, for the stripe.
    pub system: String,
    /// "Super Nintendo".
    pub system_name: String,
    /// The file's name as the shelf shows it, when it differs from the game's.
    pub title: String,
    /// "USA · English", "Japan · English (fan translation)".
    pub release: String,
    /// "Snes9x on pocket-core".
    pub runs: String,
    /// "2 save states · last played 3 days ago · 4 h 10 min played".
    pub saves: String,
    pub preferred: bool,
    /// Not a version: a remake of the game, or the game this one remakes ("Related: remake"). A plays it; it can't
    /// be the preferred version.
    pub related: bool,
}

/// One page per game across systems.
#[derive(Clone, Debug, Default)]
pub struct VersionsPage {
    pub title: String,
    pub rows: Vec<VersionRow>,
    pub sel: usize,
}

impl VersionsPage {
    pub fn press(&mut self, b: Button) -> ListOut {
        match b {
            b if b == CANCEL => ListOut::Back,
            b if b == CONFIRM && !self.rows.is_empty() => ListOut::Play(self.sel),
            Button::West if self.rows.get(self.sel).is_some_and(|r| !r.related) => ListOut::Prefer(self.sel),
            Button::Up | Button::Down | Button::L1 | Button::R1 => {
                self.sel = step(self.sel, b, self.rows.len());
                ListOut::None
            }
            _ => ListOut::None,
        }
    }

    /// Marks the preferred version (after the App saved it).
    pub fn prefer(&mut self, i: usize) {
        for (k, r) in self.rows.iter_mut().enumerate() {
            r.preferred = k == i;
        }
    }

    pub fn hints(&self) -> Vec<(&'static str, &'static str)> {
        match self.rows.get(self.sel) {
            Some(r) if r.related => vec![("A", "Play"), ("B", "Back")],
            Some(r) if r.preferred => vec![("A", "Play"), ("Y", "Preferred"), ("B", "Back")],
            _ => vec![("A", "Play"), ("Y", "Prefer"), ("B", "Back")],
        }
    }
}

/// What a press on a picker sheet asks for.
#[derive(Debug, PartialEq, Eq)]
pub enum SheetOut {
    None,
    Back,
    /// A on entry `i`.
    Pick(usize),
    /// Left (-1) or Right (+1) on the sheet's adjustable row ([`Sheet::adjust`]): the Game of the year sticker's year.
    Adjust(usize, i32),
}

/// A short list over the dimmed page (the stickers of a game, a shelf's options), as the status picker is.
#[derive(Clone, Debug, Default)]
pub struct Sheet {
    pub title: String,
    /// Label, and a tick (None: no tick box, an action such as "New sticker…").
    pub rows: Vec<(String, Option<bool>)>,
    pub sel: usize,
    /// One choice of several (the order of a list): the tick marks the one chosen, A chooses another.
    pub single: bool,
    /// A row whose value Left and Right change (its label says the value), while Up and Down still move.
    pub adjust: Option<usize>,
}

impl Sheet {
    /// A sheet of one choice among `labels`, the `chosen` one ticked and selected.
    pub fn choice(title: &str, labels: &[&str], chosen: usize) -> Sheet {
        let rows = labels.iter().enumerate().map(|(i, l)| (l.to_string(), Some(i == chosen))).collect();
        Sheet { title: title.to_string(), rows, sel: chosen.min(labels.len().saturating_sub(1)), single: true, adjust: None }
    }

    pub fn press(&mut self, b: Button) -> SheetOut {
        match b {
            b if b == CANCEL => SheetOut::Back,
            b if b == CONFIRM && !self.rows.is_empty() => SheetOut::Pick(self.sel),
            Button::Left | Button::Right if self.adjust == Some(self.sel) => SheetOut::Adjust(self.sel, if b == Button::Left { -1 } else { 1 }),
            Button::Up | Button::Left => {
                self.sel = self.sel.saturating_sub(1);
                SheetOut::None
            }
            Button::Down | Button::Right => {
                self.sel = (self.sel + 1).min(self.rows.len().saturating_sub(1));
                SheetOut::None
            }
            _ => SheetOut::None,
        }
    }

    pub fn hints(&self) -> Vec<(&'static str, &'static str)> {
        let a = match self.rows.get(self.sel) {
            _ if self.single => "Choose",
            Some((_, Some(true))) => "Take off",
            Some((_, Some(false))) => "Put on",
            _ => "Choose",
        };
        if self.adjust == Some(self.sel) {
            return vec![("A", a), ("< >", "Year"), ("B", "Done")];
        }
        vec![("A", a), ("B", "Done")]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::curator::features::{features_for, GameRef};
    use crate::curator::{Catalog, SystemName, UserState};
    use crate::gamedb::GameInfo;
    use std::path::Path;
    use std::sync::Arc;

    fn index() -> Index {
        let games: Vec<_> = [("snes", "racing video game", 1992), ("gba", "racing video game", 2001), ("gba", "role-playing video game", 2003)]
            .iter()
            .enumerate()
            .map(|(i, (sys, genre, year))| {
                let info = GameInfo { qid: format!("Q{i}"), label: format!("G{i}"), year: Some(*year), genres: vec![genre.to_string()], ..Default::default() };
                let path = format!("/roms/{sys}/G{i} (USA).bin");
                features_for(GameRef { at: (0, i), system: sys, path: Path::new(&path), name: &format!("G{i}") }, Some(&info), &[])
            })
            .collect();
        let systems = vec![
            SystemName { id: "gba".into(), name: "Game Boy Advance".into(), short: "GBA".into() },
            SystemName { id: "snes".into(), name: "Super Nintendo".into(), short: "SNES".into() },
        ];
        let cat = Arc::new(Catalog::build(games, systems));
        Index::build(cat, UserState::default())
    }

    #[test]
    fn the_lens_saves_a_shelf_in_words_of_its_own_not_a_game_s_save() {
        // Japanese showed セーブ (a game's save) on the Lens, which saves a smart shelf.
        let _l = crate::i18n::for_this_thread(crate::i18n::Lang::Ja);
        assert_eq!(crate::i18n::tr(SAVE), "保存");
        assert_ne!(crate::i18n::tr(SAVE), crate::i18n::tr("Save"), "the game's save keeps its own word");
        for lang in [crate::i18n::Lang::De, crate::i18n::Lang::Es, crate::i18n::Lang::Pt, crate::i18n::Lang::Fr, crate::i18n::Lang::It, crate::i18n::Lang::Ko, crate::i18n::Lang::Zh, crate::i18n::Lang::Vi] {
            let _l = crate::i18n::for_this_thread(lang);
            assert_ne!(crate::i18n::tr(SAVE), SAVE, "{lang:?}: translated");
        }
        let p = LensPage::new(Lens::default(), None);
        assert!(p.hints().contains(&("X", SAVE)));
    }

    #[test]
    fn the_lens_bar_of_four_names_order_with_nothing_picked_and_clear_where_something_is() {
        // Found in the 0.9 hint-bar check: four places always held X Save, so SELECT Order (the one way to sort) and Y Clear never
        // showed. The fourth place now follows what is picked; every key stays for a wider bar and a TV remote's sheet.
        let ix = index();
        let mut p = LensPage::new(Lens::default(), None);
        let four = |p: &LensPage| crate::kit::top_hints(&p.hints_at(&ix), crate::kit::MAX_HINTS);
        assert!(four(&p).contains(&("SELECT", "Order")), "{:?}", four(&p));
        p.press(Button::Right, &ix);
        p.press(CONFIRM, &ix);
        assert!(!p.lens.is_empty());
        assert!(four(&p).contains(&("X", SAVE)), "something picked: save it: {:?}", four(&p));
        assert!(p.hints_at(&ix).iter().position(|h| h.0 == "Y") < p.hints_at(&ix).iter().position(|h| h.0 == "SELECT"), "Clear next where the facet has picks");
        p.press(Button::Left, &ix);
        p.press(Button::Down, &ix);
        assert!(four(&p).contains(&("X", SAVE)), "picks in another facet: save them: {:?}", four(&p));
        assert!(!p.hints_at(&ix).iter().any(|h| h.0 == "Y"), "nothing to clear in this facet: no Y");
        for k in ["START", "X", "SELECT", "B", "A"] {
            assert!(p.hints_at(&ix).iter().any(|(key, _)| *key == k), "{k} stays in the list");
        }
    }

    #[test]
    fn the_lens_moves_between_its_columns_and_picks_with_a() {
        let ix = index();
        let mut p = LensPage::new(Lens::default(), None);
        assert_eq!(p.selected_facet(&ix), Some(Facet::System));
        assert_eq!(p.hints()[0], ("A", "Open"));
        p.press(Button::Right, &ix);
        assert_eq!(p.column(), Col::Values);
        assert_eq!(p.hints()[0], ("A", "Pick"));
        // The System facet's values follow the shelf's order: GBA, then SNES.
        p.press(CONFIRM, &ix);
        assert!(p.lens.picked(Facet::System, "gba"));
        assert_eq!(ix.matches(&p.lens).count(), 2);
        p.press(Button::Down, &ix);
        p.press(CONFIRM, &ix);
        assert_eq!(ix.matches(&p.lens).count(), 3, "GBA or SNES");
        p.press(CONFIRM, &ix);
        assert!(!p.lens.picked(Facet::System, "snes"), "a second A drops it");
        // Left back to the facets; down to Family; Y clears only that facet.
        p.press(Button::Left, &ix);
        p.press(Button::Down, &ix);
        assert_eq!(p.selected_facet(&ix), Some(Facet::Family));
        assert_eq!(p.value, 0, "a new facet starts at its first value");
        p.press(CONFIRM, &ix);
        p.press(CONFIRM, &ix);
        assert_eq!(ix.matches(&p.lens).count(), 1, "GBA and Racing");
        p.press(Button::West, &ix);
        assert!(p.lens.keys(Facet::Family).is_empty() && p.lens.picked(Facet::System, "gba"));
        assert_eq!(p.press(Button::Start, &ix), LensOut::Show);
        assert_eq!(p.press(Button::North, &ix), LensOut::Save);
        assert_eq!(p.press(CANCEL, &ix), LensOut::Back);
    }

    #[test]
    fn the_lens_keeps_its_selection_inside_a_smaller_index() {
        let ix = index();
        let mut p = LensPage::new(Lens::default(), None);
        p.facet = 40;
        p.value = 40;
        p.clamp(&ix);
        assert!(p.facet < ix.shown_facets().len());
        let f = p.selected_facet(&ix).unwrap();
        assert!(p.value < ix.facet(f).values.len());
        for _ in 0..30 {
            p.press(Button::R1, &ix);
        }
        assert_eq!(p.facet, ix.shown_facets().len() - 1, "L1/R1 stop at the ends");
    }

    #[test]
    fn lists_and_sheets() {
        let mut e = EchoesPage { echoes: vec![Echo { game: 4, score: 1.0, reason: "Same series".into(), lift: 0.0 }, Echo { game: 7, score: 0.5, reason: String::new(), lift: 0.0 }], ..Default::default() };
        assert_eq!(e.press(Button::Down), ListOut::None);
        assert_eq!(e.press(CONFIRM), ListOut::Play(1));
        assert_eq!(e.press(Button::North), ListOut::Details(1));
        assert_eq!(e.press(Button::R1), ListOut::None);
        assert_eq!(e.sel, 1);
        assert_eq!(e.press(CANCEL), ListOut::Back);
        assert_eq!(EchoesPage::default().press(CONFIRM), ListOut::None, "nothing to play on an empty list");
        let mut v = VersionsPage { rows: vec![VersionRow { preferred: true, ..Default::default() }, VersionRow::default()], ..Default::default() };
        assert_eq!(v.hints()[1], ("Y", "Preferred"));
        v.press(Button::Down);
        assert_eq!(v.hints()[1], ("Y", "Prefer"));
        assert_eq!(v.press(Button::West), ListOut::Prefer(1));
        v.prefer(1);
        assert!(!v.rows[0].preferred && v.rows[1].preferred);
        v.rows.push(VersionRow { related: true, ..Default::default() });
        v.press(Button::Down);
        assert_eq!(v.press(Button::West), ListOut::None, "a remake is not a version to prefer");
        assert_eq!(v.hints(), [("A", "Play"), ("B", "Back")]);
        let mut s = Sheet { title: "Stickers & labels".into(), rows: vec![("Couch co-op".into(), Some(true)), ("New label…".into(), None)], sel: 0, single: false, adjust: None };
        assert_eq!(s.hints()[0], ("A", "Take off"));
        s.press(Button::Down);
        s.press(Button::Down);
        assert_eq!(s.press(CONFIRM), SheetOut::Pick(1));
        assert_eq!(s.hints()[0], ("A", "Choose"));
        assert_eq!(s.press(CANCEL), SheetOut::Back);
        // The Game of the year sticker's row: Left and Right change its year, Up and Down still move.
        let mut g = Sheet { rows: vec![("Completed".into(), Some(false)), ("Game of the year 1998".into(), Some(true))], adjust: Some(1), ..Default::default() };
        assert_eq!(g.press(Button::Right), SheetOut::None, "elsewhere Right moves");
        assert_eq!(g.sel, 1);
        assert_eq!(g.hints()[1], ("< >", "Year"));
        assert_eq!(g.press(Button::Left), SheetOut::Adjust(1, -1));
        assert_eq!(g.press(Button::Right), SheetOut::Adjust(1, 1));
        assert_eq!(g.press(Button::Up), SheetOut::None);
        assert_eq!(g.sel, 0);
        // The order of a list: one choice, the current one ticked and selected.
        let labels: Vec<&str> = Order::ALL.iter().map(|o| o.label()).collect();
        let mut o = Sheet::choice("Order", &labels, 1);
        assert_eq!((o.sel, o.rows[1].1, o.rows[0].1), (1, Some(true), Some(false)));
        assert_eq!(o.hints()[0], ("A", "Choose"));
        o.press(Button::Down);
        assert_eq!(o.press(CONFIRM), SheetOut::Pick(2));
    }

    /// A Lens with a pick in System and one in Family, the cursor on Family.
    fn two_picks(ix: &Index) -> LensPage {
        let mut p = LensPage::new(Lens::default(), None);
        for b in [Button::Right, CONFIRM, Button::Left, Button::Down, Button::Right, CONFIRM, Button::Left] {
            p.press(b, ix);
        }
        assert!(!p.lens.keys(Facet::System).is_empty() && !p.lens.keys(Facet::Family).is_empty());
        assert_eq!(p.selected_facet(ix), Some(Facet::Family));
        p
    }

    /// What the App does with an answer of `ClearKey` (`app_curator::lens_clear`).
    fn clear(p: &mut LensPage, ix: &Index, what: Option<Clear>) {
        match what {
            Some(Clear::Facet) => {
                p.press(Button::West, ix);
            }
            Some(Clear::All) => p.lens.clear_all(),
            None => {}
        }
    }

    const PAD: usize = 3;
    const TAP: Duration = Duration::from_millis(120);

    #[test]
    fn a_tapped_y_clears_the_facet_and_a_held_y_every_filter_once() {
        let (ix, t0) = (index(), Instant::now());
        let mut k = ClearKey::default();
        let mut p = two_picks(&ix);
        let before = p.lens.clone();
        assert!(k.pressed(Button::West, PAD, p.clear_spot(&ix), t0));
        assert_eq!(k.due(p.clear_spot(&ix), t0 + CLEAR_HOLD - Duration::from_millis(1)), None);
        assert_eq!(p.lens, before, "nothing goes as Y goes down");
        let what = k.released(Button::West, PAD, p.clear_spot(&ix), t0 + TAP);
        assert_eq!(what, Some(Clear::Facet));
        clear(&mut p, &ix, what);
        assert!(p.lens.keys(Facet::Family).is_empty() && !p.lens.keys(Facet::System).is_empty(), "only the highlighted facet");
        assert_eq!(k.released(Button::West, PAD, p.clear_spot(&ix), t0 + TAP), None, "one release, one clear");

        let mut p = two_picks(&ix);
        k.pressed(Button::West, PAD, p.clear_spot(&ix), t0);
        assert_eq!(k.wake(), Some(t0 + CLEAR_HOLD));
        let what = k.due(p.clear_spot(&ix), t0 + CLEAR_HOLD);
        assert_eq!(what, Some(Clear::All), "while Y is still down");
        clear(&mut p, &ix, what);
        assert!(p.lens.is_empty(), "every facet: {:?}", p.lens);
        assert_eq!(k.wake(), None);
        assert_eq!(k.due(p.clear_spot(&ix), t0 + CLEAR_HOLD * 2), None, "once per press");
        assert_eq!(k.released(Button::West, PAD, p.clear_spot(&ix), t0 + CLEAR_HOLD * 2), None, "letting go after the hold does nothing more");
    }

    #[test]
    fn a_y_let_go_late_after_a_busy_frame_is_still_the_hold() {
        let (ix, t0) = (index(), Instant::now());
        let mut k = ClearKey::default();
        let p = two_picks(&ix);
        k.pressed(Button::West, PAD, p.clear_spot(&ix), t0);
        assert_eq!(k.released(Button::West, PAD, p.clear_spot(&ix), t0 + CLEAR_HOLD), Some(Clear::All));
        assert_eq!(k.due(p.clear_spot(&ix), t0 + CLEAR_HOLD * 2), None);
    }

    #[test]
    fn on_a_facet_without_picks_a_tap_changes_nothing_and_a_hold_clears_the_others() {
        let (ix, t0) = (index(), Instant::now());
        let mut k = ClearKey::default();
        let mut p = two_picks(&ix);
        p.press(Button::Down, &ix);
        let before = p.lens.clone();
        assert!(p.lens.keys(p.selected_facet(&ix).unwrap()).is_empty());
        assert!(k.pressed(Button::West, PAD, p.clear_spot(&ix), t0));
        let what = k.released(Button::West, PAD, p.clear_spot(&ix), t0 + TAP);
        let mark = p.mark();
        clear(&mut p, &ix, what);
        assert_eq!((&p.lens, p.mark()), (&before, mark), "nothing to clear here, so nothing moves and nothing sounds");
        k.pressed(Button::West, PAD, p.clear_spot(&ix), t0);
        let what = k.due(p.clear_spot(&ix), t0 + CLEAR_HOLD);
        clear(&mut p, &ix, what);
        assert!(p.lens.is_empty(), "{:?}", p.lens);
    }

    #[test]
    fn with_nothing_picked_y_waits_for_nothing() {
        let (ix, t0) = (index(), Instant::now());
        let mut k = ClearKey::default();
        let p = LensPage::new(Lens::default(), None);
        assert_eq!(p.clear_spot(&ix), None);
        assert!(!k.pressed(Button::West, PAD, p.clear_spot(&ix), t0));
        assert_eq!((k.wake(), k.due(p.clear_spot(&ix), t0 + CLEAR_HOLD), k.released(Button::West, PAD, p.clear_spot(&ix), t0 + CLEAR_HOLD)), (None, None, None));
        // The picks went while Y was down (a sticker deleted from the web companion): no hold either.
        let mut p = two_picks(&ix);
        k.pressed(Button::West, PAD, p.clear_spot(&ix), t0);
        p.lens.clear_all();
        assert_eq!((k.due(p.clear_spot(&ix), t0 + CLEAR_HOLD), k.wake()), (None, None));
    }

    #[test]
    fn a_release_of_another_controller_is_not_this_y() {
        let (ix, t0) = (index(), Instant::now());
        let mut k = ClearKey::default();
        let p = two_picks(&ix);
        k.pressed(Button::West, PAD, p.clear_spot(&ix), t0);
        assert_eq!(k.released(Button::West, PAD + 1, p.clear_spot(&ix), t0 + CLEAR_HOLD), None);
        assert_eq!(k.released(Button::North, PAD, p.clear_spot(&ix), t0 + TAP), None);
        assert_eq!(k.released(Button::West, PAD, p.clear_spot(&ix), t0 + TAP), Some(Clear::Facet), "its own release still counts");
    }

    #[test]
    fn a_held_y_ends_with_any_other_input_and_with_the_spot_it_went_down_on() {
        use crate::pad::Axis;
        let (ix, t0) = (index(), Instant::now());
        let p = two_picks(&ix);
        let held = || {
            let mut k = ClearKey::default();
            assert!(k.pressed(Button::West, PAD, p.clear_spot(&ix), t0));
            k
        };
        let ended = |mut k: ClearKey, why: &str| {
            assert_eq!(k.wake(), None, "{why}");
            assert_eq!(k.due(p.clear_spot(&ix), t0 + CLEAR_HOLD), None, "{why}");
            assert_eq!(k.released(Button::West, PAD, p.clear_spot(&ix), t0 + TAP), None, "{why}");
        };
        for other in Button::ALL.into_iter().filter(|b| *b != Button::West) {
            let mut k = held();
            k.cancel_on_pad(&PadEvent::Button { source: PAD + 1, button: other, pressed: false });
            assert!(k.wake().is_some(), "{other:?} let go is no new input");
            k.cancel_on_pad(&PadEvent::Button { source: PAD + 1, button: other, pressed: true });
            ended(k, other.label());
            let mut k = held();
            assert!(!k.pressed(other, PAD, p.clear_spot(&ix), t0 + TAP));
            ended(k, other.label());
        }
        for axis in Axis::ALL {
            let mut k = held();
            k.cancel_on_pad(&PadEvent::Axis { source: PAD, axis, value: 0.12 });
            assert!(k.wake().is_some(), "{axis:?}: a resting stick is no input");
            k.cancel_on_pad(&PadEvent::Axis { source: PAD, axis, value: 0.9 });
            ended(k, "stick or trigger");
        }
        let mut k = held();
        k.cancel_on_pad(&PadEvent::Disconnected { source: PAD + 1 });
        assert_eq!(k.wake(), Some(t0 + CLEAR_HOLD), "another controller gone is no input");
        k.cancel_on_pad(&PadEvent::Disconnected { source: PAD });
        ended(k, "its controller gone");
        let mut k = held();
        k.disarm();
        ended(k, "touch, focus lost, suspended");

        // Another facet, another shelf, a place the index moved, no Lens at all: neither its hold nor its release.
        let (mut facet, mut shelf, mut moved) = (p.clone(), p.clone(), p.clone());
        facet.press(Button::Up, &ix);
        shelf.shelf = Some(1);
        moved.facet = 40;
        moved.clamp(&ix);
        for (why, spot) in [("facet", facet.clear_spot(&ix)), ("shelf", shelf.clear_spot(&ix)), ("clamped", moved.clear_spot(&ix)), ("page left", None)] {
            assert_ne!(spot, p.clear_spot(&ix), "{why}");
            let mut k = held();
            assert_eq!((k.due(spot, t0 + CLEAR_HOLD), k.wake()), (None, None), "{why}");
            for after in [TAP, CLEAR_HOLD] {
                let mut k = held();
                assert_eq!((k.released(Button::West, PAD, spot, t0 + after), k.wake()), (None, None), "{why}");
            }
        }
    }

    /// The Lens with two picks behind the merged pad, as the App feeds it (`app_players::merge_pad`, `curator_button`,
    /// `lens_clear_tick`).
    struct Rig {
        ix: Index,
        page: LensPage,
        key: ClearKey,
        pad: PadState,
        t0: Instant,
        /// What was cleared, in order: a sound each.
        cleared: Vec<Clear>,
    }

    const A: usize = 3;
    const B: usize = 4;
    const MS: fn(u64) -> Duration = Duration::from_millis;

    impl Rig {
        fn new() -> Rig {
            let ix = index();
            let mut pad = PadState::new(vec![]);
            for (source, key) in [(A, "builtin"), (B, "bt:b")] {
                let controller = crate::pad::Controller { key: key.into(), name: key.into(), gamepad: true, node: String::new() };
                pad.merge(PadEvent::Connected { source, controller });
            }
            Rig { page: two_picks(&ix), key: ClearKey::default(), pad, t0: Instant::now(), cleared: vec![], ix }
        }

        fn feed(&mut self, at: u64, ev: PadEvent) {
            if matches!(ev, PadEvent::Disconnected { .. }) {
                self.key.cancel_on_pad(&ev);
            }
            for e in self.key.merge(&mut self.pad, ev) {
                self.key.cancel_on_pad(&e);
                let PadEvent::Button { source, button, pressed } = e else { continue };
                let (spot, now) = (self.page.clear_spot(&self.ix), self.t0 + MS(at));
                if pressed {
                    self.key.pressed(button, source, spot, now);
                } else {
                    let what = self.key.released(button, source, spot, now);
                    self.clear(what);
                }
            }
        }

        fn y(&mut self, at: u64, source: usize, pressed: bool) {
            self.feed(at, PadEvent::Button { source, button: Button::West, pressed });
        }

        fn tick(&mut self, at: u64) {
            let what = self.key.due(self.page.clear_spot(&self.ix), self.t0 + MS(at));
            self.clear(what);
        }

        fn clear(&mut self, what: Option<Clear>) {
            clear(&mut self.page, &self.ix, what);
            self.cleared.extend(what);
        }

        /// The picks left in System and in Family, the facet under the cursor.
        fn left(&self) -> (usize, usize) {
            (self.page.lens.keys(Facet::System).len(), self.page.lens.keys(Facet::Family).len())
        }
    }

    #[test]
    fn two_short_presses_of_two_controllers_are_no_hold() {
        for tick in [true, false] {
            let mut r = Rig::new();
            r.y(0, A, true);
            r.y(250, B, true);
            r.y(300, A, false);
            assert_eq!((r.cleared.as_slice(), r.left()), (&[Clear::Facet][..], (1, 0)), "A's tap, as A lets go; ticked: {tick}");
            assert_eq!(r.key.wake(), None, "B's Y waits for nothing");
            assert!(r.pad.is_pressed(Button::West), "for everything else Y is down while B holds it");
            if tick {
                r.tick(500);
            }
            r.y(550, B, false);
            assert_eq!((r.cleared.as_slice(), r.left()), (&[Clear::Facet][..], (1, 0)), "once, ticked: {tick}");
            assert!(!r.pad.is_pressed(Button::West));
            // The next press is one of its own.
            r.y(600, B, true);
            r.tick(1100);
            assert_eq!((r.cleared.as_slice(), r.left()), (&[Clear::Facet, Clear::All][..], (0, 0)));
        }
    }

    #[test]
    fn another_controllers_y_let_go_first_changes_nothing_for_the_one_that_began() {
        for (up, tick, want, left) in [(400, false, Clear::Facet, (1, 0)), (550, false, Clear::All, (0, 0)), (550, true, Clear::All, (0, 0))] {
            let mut r = Rig::new();
            r.y(0, A, true);
            r.y(250, B, true);
            r.y(300, B, false);
            assert_eq!((r.cleared.len(), r.left()), (0, (1, 1)), "A still holds");
            assert_eq!(r.key.wake(), Some(r.t0 + CLEAR_HOLD), "from A's press");
            if tick {
                r.tick(500);
            }
            r.y(up, A, false);
            assert_eq!((r.cleared.as_slice(), r.left()), (&[want][..], left), "A up at {up}, ticked: {tick}");
        }
    }

    /// The reader's own order for a controller that is pulled with Y down (`pad::Held::disconnect`), through the Button layout
    /// and the merged pad: the picks stay, whether that is handled before the hold is due or after.
    #[test]
    fn a_controller_pulled_with_y_down_clears_nothing_in_either_layout() {
        use crate::button_layout::{ButtonLayout, Remap};
        use crate::pad::Held;
        for (layout, physical) in [(ButtonLayout::Nintendo, Button::West), (ButtonLayout::Xbox, Button::North)] {
            for at in [100, 700] {
                let (mut r, mut held, mut remap) = (Rig::new(), Held::default(), Remap::default());
                let down = PadEvent::Button { source: A, button: physical, pressed: true };
                held.observe(&down);
                r.feed(0, remap.event_with(layout, down));
                assert!(r.key.wake().is_some(), "{layout:?}: Y waits");
                for ev in held.disconnect(A) {
                    r.feed(at, remap.event_with(layout, ev));
                }
                r.tick(at + 1);
                r.tick(at + 1000);
                assert_eq!((r.cleared.len(), r.left(), r.key.wake()), (0, (1, 1), None), "{layout:?}, pulled at {at} ms");
                assert!(!r.pad.is_pressed(Button::West), "{layout:?}: nothing stays down");
            }
        }
    }

    #[test]
    fn a_held_y_goes_on_when_another_controller_is_pulled_and_ends_with_its_own() {
        let gone = |source| PadEvent::Disconnected { source };
        // B idle, or with a Y of its own down.
        for b_holds in [false, true] {
            for (up, want) in [(Some(300), Clear::Facet), (None, Clear::All)] {
                let mut r = Rig::new();
                r.y(0, A, true);
                if b_holds {
                    r.y(100, B, true);
                }
                r.feed(200, gone(B));
                match up {
                    Some(at) => r.y(at, A, false),
                    None => r.tick(500),
                }
                assert_eq!(r.cleared, [want], "B holds: {b_holds}");
            }
            let mut r = Rig::new();
            r.y(0, A, true);
            if b_holds {
                r.y(100, B, true);
            }
            r.feed(200, gone(A));
            r.tick(500);
            r.y(550, B, false);
            assert_eq!((r.cleared.len(), r.left()), (0, (1, 1)), "its own controller; B holds: {b_holds}");
        }
        // A press of another button on B still ends it.
        let mut r = Rig::new();
        r.y(0, A, true);
        r.feed(100, PadEvent::Button { source: B, button: Button::L2, pressed: true });
        r.tick(500);
        r.y(550, A, false);
        assert_eq!((r.cleared.len(), r.left()), (0, (1, 1)));
    }

    /// Android's key events name their device: with a number each (`android_pads::Sources`) two controllers are two there too.
    #[test]
    fn android_devices_with_numbers_of_their_own_tell_whose_y_was_let_go() {
        let mut numbers = crate::android_pads::Sources::default();
        let (a, b) = ("device 7", "device 12");
        let mut r = Rig::new();
        for (at, device, pressed) in [(0, a, true), (250, b, true), (300, b, false)] {
            let source = numbers.of(device);
            r.y(at, source, pressed);
        }
        assert_eq!((r.cleared.len(), r.left()), (0, (1, 1)), "B let go, A still holds");
        r.tick(500);
        assert_eq!(r.cleared, [Clear::All]);
    }

    #[test]
    fn select_on_the_lens_asks_for_the_order_and_the_hints_say_so() {
        let ix = index();
        let mut p = LensPage::new(Lens::default(), None);
        assert_eq!(p.order, Order::Name, "by name until the player picks another");
        assert_eq!(p.press(Button::Select, &ix), LensOut::Order);
        assert!(p.hints().contains(&("SELECT", "Order")));
    }
}
