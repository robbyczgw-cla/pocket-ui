//! Curator's pages (docs/CURATOR.md "Screens"): what a press on them does. The App opens them, keeps them, acts on
//! what they ask for and paints them (`app_curator.rs`); nothing here touches files or the screen, so every path is
//! a plain test.

use std::time::{Duration, Instant};

use crate::curator::bits::Bitset;
use crate::curator::echoes::Echo;
use crate::curator::sort::Order;
use crate::curator::lens::Masks;
use crate::curator::{Facet, Index, Lens, Mark, Marks};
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
    /// X in the filters: save as a smart shelf.
    Save,
    /// SELECT: the order of the games (a sheet of [`Order::ALL`]).
    Order,
}

/// The Lens: facets on the left, the selected facet's values on the right with their counts.
#[derive(Clone, Debug, Default)]
pub struct LensPage {
    pub lens: Lens,
    pub col: Option<Col>,
    /// The facet and the value (its key) the selection is on. Not their rows: a pick elsewhere, a clear or an index made
    /// anew moves rows, and the selection goes with its facet and value. None: the first one.
    facet: Option<Facet>,
    value: Option<String>,
    /// The rows they had last, for when the index no longer has them.
    facet_at: usize,
    value_at: usize,
    /// The values as they were listed when they were opened. They stand like that until they are left, so no row moves
    /// under the selection while the player picks and excludes.
    opened: Option<Opened>,
    /// Editing this smart shelf (X saves over it).
    pub shelf: Option<usize>,
    /// The order START shows the games in, and X saves with a shelf.
    pub order: Order,
}

/// A facet's values in the order the player found them in.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Opened {
    facet: Facet,
    /// By key: an index made anew has them at other positions.
    keys: Vec<String>,
    /// This many stand first (`Index::lens_values`).
    live: usize,
}

impl Opened {
    fn of(index: &Index, view: &LensView) -> Option<Opened> {
        let facet = view.selected_facet()?;
        let fv = index.facet(facet);
        Some(Opened { facet, keys: view.values.iter().map(|&i| fv.values[i].key.clone()).collect(), live: view.live })
    }

    /// The values of `index` in this order. Those it didn't have before come at the end of their part, as `now` lists them.
    fn rows(&self, index: &Index, now: (Vec<usize>, usize)) -> (Vec<usize>, usize) {
        let fv = index.facet(self.facet);
        let mut placed = vec![false; fv.values.len()];
        let mut place = |keys: &[String]| -> Vec<usize> { keys.iter().filter_map(|k| fv.position(k)).filter(|&i| !std::mem::replace(&mut placed[i], true)).collect() };
        let (first, rest) = self.keys.split_at(self.live);
        let (mut first, mut rest) = (place(first), place(rest));
        for (row, i) in now.0.into_iter().enumerate().filter(|&(_, i)| !placed[i]) {
            if row < now.1 { first.push(i) } else { rest.push(i) }
        }
        let live = first.len();
        first.append(&mut rest);
        (first, live)
    }
}

/// The rows of the Lens as they are listed now, for the presses, the painting and the touch rows alike.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LensView {
    /// The facets, and whether each has a mark or a value with games (`Index::lens_facets`).
    pub facets: Vec<(Facet, bool)>,
    /// The selected facet's row.
    pub facet: usize,
    /// The selected facet's values, as positions in its `FacetValues::values` (`Index::lens_values`).
    pub values: Vec<usize>,
    /// The selected value's row.
    pub value: usize,
    /// What is picked and excluded, as the index reads it.
    pub marks: Marks,
    /// The games the Lens lets through, and those one exclusion alone keeps out.
    pub masks: Masks,
    /// Those the picks of the other facets let through, for the selected facet's counts (`Index::matches_without`).
    pub others: Bitset,
    /// This many values come first; the ones below had no games and no mark when the list was put in order.
    live: usize,
}

impl LensView {
    pub fn selected_facet(&self) -> Option<Facet> {
        self.facets.get(self.facet).map(|f| f.0)
    }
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

/// X on the filters of the Lens: its picks become a smart shelf. A label of its own, not the game's "Save" (Japanese セーブ is a game's
/// save; the shelf is 保存).
pub const SAVE: &str = "Save shelf";

/// X on a value of the Lens: no game that has it.
pub const EXCLUDE: &str = "Exclude";

/// The Lens's bar has room for this many keys on every screen (`kit::room_for`): A, B, START Show, X (Save shelf on the filters,
/// Exclude on the values) and the one this moment needs, Y Clear where something is marked and SELECT Order where nothing is.
pub const BAR: usize = 5;

/// Which of them stay longest on the values (`kit::lead_ranks`): the bar's X is the only way for a finger to exclude.
pub const VALUES_LEAD: &[&str] = &["A", "X", "B", "START"];

impl LensPage {
    pub fn new(lens: Lens, shelf: Option<usize>) -> LensPage {
        LensPage { lens, col: Some(Col::Facets), shelf, order: Order::Name, ..Default::default() }
    }

    pub fn column(&self) -> Col {
        self.col.unwrap_or(Col::Facets)
    }

    /// The rows as the page lists them, with the selection's.
    pub fn view(&self, index: &Index) -> LensView {
        let marks = Marks::of(&self.lens, index);
        let masks = index.masks(&marks);
        let facets = index.lens_facets(&self.lens, &masks.games);
        let (facet, found) = self.facet_row(&facets);
        let Some(&(f, _)) = facets.get(facet) else {
            return LensView { facets, facet, values: Vec::new(), value: 0, others: masks.games.clone(), marks, masks, live: 0 };
        };
        // The selected facet went from the index: the one in its row starts at its first value.
        let stays = found || self.facet.is_none();
        let others = index.matches_without(&self.lens, f, &masks.games);
        let now = index.lens_values(f, &marks, &others);
        let (values, live) = match self.opened.as_ref().filter(|o| o.facet == f && self.column() == Col::Values) {
            Some(opened) => opened.rows(index, now),
            None => now,
        };
        let value = match self.value.as_deref().and_then(|k| index.facet(f).position(k)).and_then(|i| values.iter().position(|v| *v == i)) {
            _ if !stays => 0,
            Some(row) => row,
            None => self.value_at.min(values.len().saturating_sub(1)),
        };
        LensView { facets, facet, values, value, marks, masks, others, live }
    }

    /// The selection's row among the facets, and whether its facet is still one of them.
    fn facet_row(&self, facets: &[(Facet, bool)]) -> (usize, bool) {
        let row = self.facet.and_then(|f| facets.iter().position(|x| x.0 == f));
        (row.unwrap_or(self.facet_at.min(facets.len().saturating_sub(1))), row.is_some())
    }

    /// The facet the selection is on, among those `index` shows.
    pub fn selected_facet(&self, index: &Index) -> Option<Facet> {
        self.view(index).selected_facet()
    }

    /// For an index made anew, with fewer facets or values or in another order: lists them as it has them, and keeps the
    /// selection inside. An open list of values holds still for the player's marks alone.
    pub fn clamp(&mut self, index: &Index) -> LensView {
        self.opened = None;
        self.settle(index)
    }

    /// Notes what the selection is on and how the open list of values stands.
    fn settle(&mut self, index: &Index) -> LensView {
        let view = self.view(index);
        self.facet = view.selected_facet();
        self.opened = if self.column() == Col::Values { Opened::of(index, &view) } else { None };
        self.facet_at = view.facet;
        self.select_value(index, &view, view.value);
        view
    }

    /// The selection on row `to` of the values. Seen from the facets, the first row is the top of the list whatever stands
    /// there, so the list doesn't scroll away when its order changes.
    fn select_value(&mut self, index: &Index, view: &LensView, to: usize) {
        self.value_at = to;
        self.value = match (view.selected_facet(), view.values.get(to)) {
            (Some(f), Some(&i)) if to > 0 || self.column() == Col::Values => Some(index.facet(f).values[i].key.clone()),
            _ => None,
        };
    }

    pub fn press(&mut self, b: Button, index: &Index) -> LensOut {
        let view = self.settle(index);
        let facet = view.selected_facet();
        match (b, self.column()) {
            (b, _) if b == CANCEL => return LensOut::Back,
            (Button::Start, _) => return LensOut::Show,
            (Button::North, Col::Facets) => return LensOut::Save,
            (Button::Select, _) => return LensOut::Order,
            (Button::West, _) => {
                if let Some(f) = facet {
                    self.lens.clear(f);
                }
            }
            (Button::Up | Button::Down | Button::L1 | Button::R1, Col::Facets) => {
                let to = step(view.facet, b, view.facets.len());
                if to != view.facet {
                    (self.facet, self.facet_at) = (Some(view.facets[to].0), to);
                    (self.value, self.value_at) = (None, 0);
                }
                return LensOut::None;
            }
            (Button::Up | Button::Down | Button::L1 | Button::R1, Col::Values) => {
                self.select_value(index, &view, step(view.value, b, view.values.len()));
                return LensOut::None;
            }
            (Button::Right, Col::Facets) | (CONFIRM, Col::Facets) if !view.values.is_empty() => {
                self.opened = Opened::of(index, &view);
                self.col = Some(Col::Values);
            }
            (Button::Left, Col::Values) => self.col = Some(Col::Facets),
            // The same key again frees the value; the other one turns its mark round.
            (CONFIRM | Button::North, Col::Values) => {
                if let (Some(f), Some(&i)) = (facet, view.values.get(view.value)) {
                    let mark = if b == CONFIRM { Mark::Included } else { Mark::Excluded };
                    let fv = index.facet(f);
                    self.lens.set(fv, &fv.values[i].key, if view.marks.mark(f, i) == mark { Mark::Off } else { mark });
                }
            }
            _ => return LensOut::None,
        }
        // The picks or the column changed, and with them maybe the order: the selection goes with its facet and value.
        let now = self.settle(index);
        // But seen from the facets, a value that fell below the ones with games shows the top of its list, not its last rows.
        if self.column() == Col::Facets && view.value < view.live && now.value >= now.live {
            self.select_value(index, &now, 0);
        }
        LensOut::None
    }

    /// Y held: every pick and every exclusion of every facet goes; the selection stays on its facet and value.
    pub fn clear_all(&mut self, index: &Index) {
        self.lens.clear_all();
        // Every value is back: the open list is put in order anew too.
        self.clamp(index);
    }

    /// What a Y going down here is about (`ClearKey`); None with nothing picked or excluded, where Y has nothing to do.
    pub fn clear_spot(&self, index: &Index) -> Option<ClearSpot> {
        if self.lens.is_empty() {
            return None;
        }
        let facets = index.lens_facets(&self.lens, &index.matches(&self.lens));
        let (at, _) = self.facet_row(&facets);
        Some(ClearSpot { shelf: self.shelf, at, facet: facets.get(at)?.0 })
    }

    /// Where the page stands, for the UI sounds and haptics. The picks and the exclusions apart: X on a pick turns one into
    /// the other.
    pub fn mark(&self) -> (usize, usize, Col, usize, usize) {
        let excluded = Facet::ALL.into_iter().map(|f| self.lens.excluded_keys(f).len()).sum();
        (self.facet_at, self.value_at, self.column(), self.lens.picks.values().map(Vec::len).sum(), excluded)
    }

    /// The bar: A, START Show and B always, then what this moment needs most (before 0.9: a bar with four places always
    /// showed X Save, also with nothing picked, and never Y Clear or SELECT Order, the one way to sort the games):
    /// X Save once anything is picked, then Y Clear where the facet under the cursor has marks (only there), else SELECT Order. Every
    /// key stays in the list (a wider bar shows more, a TV remote's sheet offers them all). On the values X is Exclude, always.
    /// `facet`: the selected one (`LensView::selected_facet`).
    pub fn hints_at(&self, facet: Option<Facet>) -> Vec<(&'static str, &'static str)> {
        let here = facet.is_some_and(|f| !self.lens.keys(f).is_empty() || !self.lens.excluded_keys(f).is_empty());
        if self.column() == Col::Values {
            let clear = here.then_some(("Y", "Clear"));
            return [("A", "Pick"), ("X", EXCLUDE), ("START", "Show")].into_iter().chain(clear).chain([("SELECT", "Order"), ("B", "Back")]).collect();
        }
        let any = !self.lens.is_empty();
        // Once something is picked, saving it as a shelf comes first (Clear in its place hid the
        // shelf's one cue on the Brick); A on a pick takes it off again.
        let mut h = vec![("A", "Open"), ("START", "Show")];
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
        let (a, x) = if self.column() == Col::Values { ("Pick", EXCLUDE) } else { ("Open", SAVE) };
        vec![("A", a), ("START", "Show"), ("SELECT", "Order"), ("X", x), ("B", "Back")]
    }
}

/// How long Y stays down on the Lens before it clears every filter: as long as SELECT's hold (`select_key::HOLD`), longer
/// than X's on a game, because a whole filter is more work to pick again than a box is to close.
pub const CLEAR_HOLD: Duration = Duration::from_millis(500);

/// What a Y on the Lens clears.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Clear {
    /// The picks and exclusions of the highlighted facet (Y let go before [`CLEAR_HOLD`]).
    Facet,
    /// Every pick and exclusion (Y held).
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
        let four = |p: &LensPage| crate::kit::top_hints(&p.hints_at(p.selected_facet(&ix)), crate::kit::MAX_HINTS);
        assert!(four(&p).contains(&("SELECT", "Order")), "{:?}", four(&p));
        p.press(Button::Right, &ix);
        p.press(CONFIRM, &ix);
        assert!(!p.lens.is_empty());
        assert!(four(&p).contains(&("X", EXCLUDE)), "on a value X excludes: {:?}", four(&p));
        assert!(p.hints_at(p.selected_facet(&ix)).iter().position(|h| h.0 == "Y") < p.hints_at(p.selected_facet(&ix)).iter().position(|h| h.0 == "SELECT"), "Clear next where the facet has picks");
        p.press(Button::Left, &ix);
        p.press(Button::Down, &ix);
        assert!(four(&p).contains(&("X", SAVE)), "picks in another facet: save them: {:?}", four(&p));
        assert!(!p.hints_at(p.selected_facet(&ix)).iter().any(|h| h.0 == "Y"), "nothing to clear in this facet: no Y");
        for k in ["START", "X", "SELECT", "B", "A"] {
            assert!(p.hints_at(p.selected_facet(&ix)).iter().any(|(key, _)| *key == k), "{k} stays in the list");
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
        assert_eq!(p.view(&ix).value, 0, "a new facet starts at its first value");
        p.press(CONFIRM, &ix);
        p.press(CONFIRM, &ix);
        assert_eq!(ix.matches(&p.lens).count(), 1, "GBA and Racing");
        p.press(Button::West, &ix);
        assert!(p.lens.keys(Facet::Family).is_empty() && p.lens.picked(Facet::System, "gba"));
        assert_eq!(p.press(Button::Start, &ix), LensOut::Show);
        p.press(Button::Left, &ix);
        assert_eq!(p.press(Button::North, &ix), LensOut::Save);
        assert_eq!(p.press(CANCEL, &ix), LensOut::Back);
    }

    /// Six games whose filters have dead ends: the SNES game is a short racer without Story and Mood. `completed`: the
    /// puzzle game's status, a facet of the player's own.
    fn dead_ends(completed: bool) -> Index {
        let games: [(&str, &[(Facet, &str, &str)]); 6] = [
            ("snes", &[(Facet::Family, "racing", "Racing"), (Facet::Length, "length-short", "Under 5 hours")]),
            ("gba", &[(Facet::Family, "racing", "Racing"), (Facet::Story, "story-driven", "Story-driven")]),
            ("gba", &[(Facet::Family, "rpg", "Role-playing"), (Facet::Story, "story-driven", "Story-driven"), (Facet::Length, "length-long", "15-40 hours"), (Facet::Mood, "cosy", "Cosy")]),
            ("gba", &[(Facet::Family, "rpg", "Role-playing")]),
            ("gba", &[(Facet::Family, "rpg", "Role-playing")]),
            ("gba", &[(Facet::Family, "puzzle", "Puzzle")]),
        ];
        let features = games
            .iter()
            .enumerate()
            .map(|(i, (sys, facets))| {
                let mut all = vec![(Facet::System, sys.to_string(), sys.to_string())];
                all.extend(facets.iter().map(|(f, k, l)| (*f, k.to_string(), l.to_string())));
                crate::curator::features::Features { at: (0, i), system: sys.to_string(), path: format!("/roms/{sys}/G{i}.bin").into(), name: format!("G{i}"), facets: all, ..Default::default() }
            })
            .collect();
        let systems = ["gba", "snes"].map(|id| SystemName { id: id.into(), name: id.into(), short: id.into() }).to_vec();
        let mut user = UserState { games: vec![Default::default(); 6], ..Default::default() };
        if completed {
            user.games[5].status = crate::library_meta::Status::Completed;
        }
        Index::build(Arc::new(Catalog::build(features, systems)), user)
    }

    fn lens(picks: &[(Facet, &str)]) -> Lens {
        let mut l = Lens::default();
        picks.iter().for_each(|(f, k)| l.toggle(*f, k));
        l
    }

    /// The Lens with these picks, the cursor walked to `facet` with the buttons.
    fn on(ix: &Index, picks: &[(Facet, &str)], facet: Facet) -> LensPage {
        let mut p = LensPage::new(lens(picks), None);
        p.clamp(ix);
        for _ in 0..Facet::ALL.len() {
            if p.selected_facet(ix) != Some(facet) {
                p.press(Button::Down, ix);
            }
        }
        assert_eq!(p.selected_facet(ix), Some(facet));
        p
    }

    fn facets(p: &LensPage, ix: &Index) -> Vec<Facet> {
        p.view(ix).facets.iter().map(|f| f.0).collect()
    }

    /// The keys of the values as listed.
    fn values(p: &LensPage, ix: &Index) -> Vec<String> {
        let v = p.view(ix);
        v.selected_facet().map_or(Vec::new(), |f| v.values.iter().map(|&i| ix.facet(f).values[i].key.clone()).collect())
    }

    /// The key of the selected value.
    fn value(p: &LensPage, ix: &Index) -> Option<String> {
        values(p, ix).get(p.view(ix).value).cloned()
    }

    #[test]
    fn values_without_games_come_last_and_picked_ones_keep_their_place() {
        let ix = dead_ends(false);
        assert_eq!(values(&on(&ix, &[], Facet::Family), &ix), ["rpg", "racing", "puzzle"], "nothing picked: by how many games");
        // AND across facets: on the SNES there is only the racer.
        let snes = (Facet::System, "snes");
        assert_eq!(values(&on(&ix, &[snes], Facet::Family), &ix), ["racing", "rpg", "puzzle"]);
        assert_eq!(values(&on(&ix, &[snes], Facet::System), &ix), ["gba", "snes"], "OR within a facet: its own pick leaves its counts alone");
        // A pick keeps its place also with no games; both go with OR.
        assert_eq!(values(&on(&ix, &[snes, (Facet::Family, "puzzle")], Facet::Family), &ix), ["racing", "puzzle", "rpg"]);
        assert_eq!(values(&on(&ix, &[snes, (Facet::Family, "rpg"), (Facet::Family, "racing")], Facet::Family), &ix), ["rpg", "racing", "puzzle"]);
        // A fixed scale stays in its order on both sides.
        assert_eq!(values(&on(&ix, &[(Facet::Mood, "cosy")], Facet::Length), &ix), ["length-long", "length-short"]);
        assert_eq!(values(&on(&ix, &[], Facet::Length), &ix), ["length-short", "length-long"]);
    }

    #[test]
    fn facets_without_games_come_last_and_picked_ones_keep_their_place() {
        use Facet::*;
        let ix = dead_ends(false);
        assert_eq!(facets(&on(&ix, &[], System), &ix), ix.shown_facets(), "nothing picked: the fixed order");
        let p = on(&ix, &[(System, "snes")], System);
        assert_eq!(facets(&p, &ix), [System, Family, Length, Status, Rating, Played, Story, Mood]);
        let live: Vec<bool> = p.view(&ix).facets.iter().map(|f| f.1).collect();
        assert_eq!(live, [true, true, true, true, true, true, false, false], "painted grey: Story and Mood");
        // A facet with a pick stays, though the pick leaves no game; without any game left the others follow in their order.
        assert_eq!(facets(&on(&ix, &[(System, "snes"), (Story, "story-driven")], System), &ix), [System, Story, Family, Length, Status, Rating, Played, Mood]);
    }

    #[test]
    fn ticking_values_moves_no_row_until_the_list_is_left() {
        let ix = dead_ends(false);
        let mut p = on(&ix, &[(Facet::System, "snes"), (Facet::Family, "rpg")], Facet::Family);
        p.press(Button::Right, &ix);
        let listed = values(&p, &ix);
        assert_eq!((listed.join(" ").as_str(), value(&p, &ix).as_deref()), ("rpg racing puzzle", Some("rpg")));
        // Off: the value without games stays under the cursor, so a second A puts it back.
        for picked in [false, true, false] {
            p.press(CONFIRM, &ix);
            assert_eq!((values(&p, &ix), value(&p, &ix).as_deref()), (listed.clone(), Some("rpg")));
            assert_eq!(p.lens.picked(Facet::Family, "rpg"), picked);
        }
        // One without games ticked further down stays too, and Y drops the picks without moving anything.
        p.press(Button::R1, &ix);
        p.press(CONFIRM, &ix);
        assert!(p.lens.picked(Facet::Family, "puzzle"));
        assert_eq!((values(&p, &ix), value(&p, &ix).as_deref()), (listed.clone(), Some("puzzle")));
        p.press(Button::West, &ix);
        assert_eq!((values(&p, &ix), value(&p, &ix).as_deref()), (listed.clone(), Some("puzzle")));
        // Left settles the list. The value chosen among those without games is still the one.
        p.press(Button::Left, &ix);
        assert_eq!((values(&p, &ix).join(" ").as_str(), value(&p, &ix).as_deref()), ("racing rpg puzzle", Some("puzzle")));
        // Ticked and left, a value without games stands with the picked ones, still selected.
        p.press(Button::Right, &ix);
        p.press(CONFIRM, &ix);
        p.press(Button::Left, &ix);
        assert_eq!((values(&p, &ix).join(" ").as_str(), value(&p, &ix).as_deref()), ("racing puzzle rpg", Some("puzzle")));
        // Its pick gone, by A or by Y from either column, it falls to the end: the list shows its top, not its last rows.
        for y_in_facets in [None, Some(false), Some(true)] {
            let mut p = p.clone();
            if y_in_facets != Some(true) {
                p.press(Button::Right, &ix);
            }
            p.press(if y_in_facets.is_none() { CONFIRM } else { Button::West }, &ix);
            p.press(Button::Left, &ix);
            assert_eq!((values(&p, &ix).join(" ").as_str(), p.view(&ix).value), ("racing rpg puzzle", 0), "{y_in_facets:?}");
        }
    }

    /// X on a value leaves its games out and a second X lets them in again, A turns it into a pick; from the filters X saves. The
    /// row's number is what comes back, and Y and a held Y take exclusions like picks.
    #[test]
    fn x_excludes_on_the_values_and_saves_on_the_filters() {
        let ix = dead_ends(false);
        let mut p = on(&ix, &[], Facet::Family);
        assert_eq!(p.press(Button::North, &ix), LensOut::Save);
        assert!(p.lens.is_empty(), "nothing excluded from the filters");
        p.press(Button::Right, &ix);
        assert_eq!(value(&p, &ix).as_deref(), Some("rpg"));
        let mark = |p: &LensPage| {
            let v = p.view(&ix);
            v.marks.mark(Facet::Family, v.values[v.value])
        };
        for (b, want, games) in [
            (Button::North, Mark::Excluded, 3),
            (Button::North, Mark::Off, 6),
            (CONFIRM, Mark::Included, 3),
            (Button::North, Mark::Excluded, 3),
            (CONFIRM, Mark::Included, 3),
            (CONFIRM, Mark::Off, 6),
            (Button::North, Mark::Excluded, 3),
        ] {
            let before = p.mark();
            assert_eq!(p.press(b, &ix), LensOut::None);
            let v = p.view(&ix);
            assert_eq!((mark(&p), v.masks.games.count()), (want, games), "{b:?}");
            assert_ne!(p.mark(), before, "{b:?} is heard");
            if want == Mark::Excluded {
                assert_eq!(ix.comes_back(&v.masks, Facet::Family, v.values[v.value], false), 6 - games);
            }
        }
        assert!(p.hints_at(Some(Facet::Family)).contains(&("Y", "Clear")), "an exclusion alone can be cleared");
        let mut held = p.clone();
        assert!(held.clear_spot(&ix).is_some());
        held.clear_all(&ix);
        p.press(Button::West, &ix);
        assert!(p.lens.is_empty() && held.lens.is_empty());
    }

    /// Excluding a value takes the games from other values of the open list, or from itself: each stays in its row, the cursor on
    /// its own, until the list is left. An index made anew meanwhile lists what it has, the excluded value still among the first.
    #[test]
    fn excluding_moves_no_row_until_the_list_is_left() {
        let ix = dead_ends(false);
        // On the SNES alone the other system has no games left once it is excluded, and stood first.
        let mut p = on(&ix, &[(Facet::Story, "story-driven")], Facet::Family);
        p.press(Button::Right, &ix);
        let listed = values(&p, &ix);
        assert_eq!(listed, ["rpg", "racing", "puzzle"]);
        for _ in 0..2 {
            p.press(Button::North, &ix);
            assert_eq!(values(&p, &ix), listed);
            p.press(Button::Down, &ix);
        }
        assert_eq!((p.view(&ix).masks.games.count(), value(&p, &ix).as_deref()), (0, Some("puzzle")));
        // A system without games of its own once the first is excluded: the row falls to 0 and stays.
        let mut p = on(&ix, &[], Facet::System);
        p.press(Button::Right, &ix);
        let listed = values(&p, &ix);
        p.press(Button::North, &ix);
        p.press(Button::Down, &ix);
        p.press(Button::North, &ix);
        p.press(Button::Up, &ix);
        p.press(Button::North, &ix);
        assert_eq!((values(&p, &ix), value(&p, &ix).as_deref()), (listed.clone(), Some(listed[0].as_str())));
        // Status loses "completed" with the new index, between two presses.
        let old = dead_ends(true);
        let mut p = on(&old, &[], Facet::Status);
        p.press(Button::Right, &old);
        p.press(Button::North, &old);
        let still: Vec<String> = values(&p, &old).into_iter().filter(|k| k != "completed").collect();
        p.clamp(&ix);
        assert_eq!(values(&p, &ix), still);
        assert_eq!(p.lens.excluded_keys(Facet::Status), ["not_started"]);
        // Left settles it: an excluded value counts as marked and stays above those without games.
        let mut p = on(&ix, &[(Facet::System, "snes")], Facet::Family);
        p.press(Button::Right, &ix);
        p.press(Button::R1, &ix);
        p.press(Button::North, &ix);
        p.press(Button::Left, &ix);
        assert_eq!(values(&p, &ix), ["racing", "puzzle", "rpg"]);
    }

    /// A finger has only the bar to exclude with: X Exclude stands on it on every panel, in every language, text size and font.
    #[test]
    fn the_bar_always_has_exclude_on_the_values() {
        use crate::font_style::{self, FontStyle, RetroLetters};
        use crate::type_scale::{self, TextSize};
        let ix = index();
        let mut p = LensPage::new(Lens::default(), None);
        p.press(Button::Right, &ix);
        let free = p.hints_at(p.selected_facet(&ix));
        p.press(Button::North, &ix);
        let marked = p.hints_at(p.selected_facet(&ix));
        let _room = crate::kit::room_for(BAR);
        let _lead = crate::kit::lead_ranks(VALUES_LEAD);
        let mut missing = Vec::new();
        for panel in [(640, 480), (720, 720), (750, 560), (1024, 768), (1280, 720), (1920, 1080)] {
            let logical = crate::scaled_layout::logical_size_for(panel, false);
            crate::scaled_layout::set_step(logical, panel);
            for (style, letters) in [(FontStyle::Barlow, RetroLetters::Departure), (FontStyle::Retro, RetroLetters::Departure), (FontStyle::Retro, RetroLetters::Pixelify)] {
                let _style = font_style::for_this_thread(style, letters);
                let mut text = crate::text::Text::new();
                for size in [TextSize::Normal, TextSize::Large] {
                    type_scale::set(size);
                    for lang in crate::i18n::Lang::ALL {
                        let _lang = crate::i18n::for_this_thread(lang);
                        for hints in [&free, &marked] {
                            let shown = crate::kit::shown_hints(&mut text, (logical.0 as i32, logical.1 as i32), hints);
                            if !["A", "X", "B"].iter().all(|k| shown.iter().any(|h| h.0 == *k)) {
                                missing.push(format!("{panel:?} {style:?} {letters:?} {size:?} {lang:?}: {shown:?}"));
                            }
                        }
                    }
                }
            }
        }
        type_scale::set(TextSize::Normal);
        assert!(missing.is_empty(), "{}", missing.join("\n"));
    }

    #[test]
    fn the_cursor_stays_on_its_facet_when_picks_and_clears_move_it() {
        use Facet::*;
        // A pick in Status leaves the puzzle game: Length and Story above it go down (and Played: a completed game was played).
        let ix = dead_ends(true);
        let mut p = on(&ix, &[], Status);
        let before = p.view(&ix).facet;
        p.press(Button::Right, &ix);
        p.press(Button::Down, &ix);
        p.press(CONFIRM, &ix);
        assert_eq!((p.lens.clone(), p.column()), (lens(&[(Status, "completed")]), Col::Values));
        assert_eq!(facets(&p, &ix), [System, Family, Status, Rating, Length, Story, Played, Mood]);
        assert_eq!((p.selected_facet(&ix), value(&p, &ix).as_deref()), (Some(Status), Some("completed")));
        assert!(p.view(&ix).facet < before);
        // A off, Y and a held Y put them back, with the cursor in either column.
        for left in [false, true] {
            for undo in [CONFIRM, Button::West, Button::Mode] {
                let mut p = p.clone();
                if left && undo != CONFIRM {
                    p.press(Button::Left, &ix);
                }
                match undo {
                    Button::Mode => p.clear_all(&ix),
                    b => assert_eq!(p.press(b, &ix), LensOut::None),
                }
                assert!(p.lens.is_empty());
                assert_eq!((facets(&p, &ix), p.view(&ix).facet, p.selected_facet(&ix)), (ix.shown_facets(), before, Some(Status)), "{undo:?}, left: {left}");
                assert_eq!(value(&p, &ix).as_deref(), Some("completed"), "{undo:?}, left: {left}");
            }
        }
        // Y on a facet that has nothing without its pick: it goes to the end and the cursor with it.
        let mut p = on(&ix, &[(System, "snes"), (Story, "story-driven")], Story);
        assert_eq!(p.view(&ix).facet, 1);
        p.press(Button::West, &ix);
        assert_eq!((p.view(&ix).facet, p.selected_facet(&ix)), (6, Some(Story)));
        // Held on a facet at the end: back in its place, the cursor on it.
        p.clear_all(&ix);
        assert_eq!((p.view(&ix).facet, p.selected_facet(&ix)), (3, Some(Story)));
    }

    #[test]
    fn a_held_y_puts_every_value_back_with_the_cursor_on_its_own() {
        let ix = dead_ends(false);
        let mut p = on(&ix, &[(Facet::System, "snes")], Facet::Family);
        p.press(Button::Right, &ix);
        assert_eq!((p.view(&ix).value, value(&p, &ix).as_deref()), (0, Some("racing")));
        p.clear_all(&ix);
        assert_eq!((values(&p, &ix).join(" ").as_str(), value(&p, &ix).as_deref()), ("rpg racing puzzle", Some("racing")));
        // From the facets the list on the right just shows its top.
        let mut p = on(&ix, &[(Facet::System, "snes")], Facet::Family);
        p.clear_all(&ix);
        assert_eq!(value(&p, &ix).as_deref(), Some("rpg"));
    }

    #[test]
    fn an_index_made_anew_moves_the_rows_and_not_the_cursor() {
        use Facet::*;
        let (old, new) = (dead_ends(true), dead_ends(false));
        // Completed is gone from Status with the new index: its picks match nothing, the cursor stays on Status.
        let mut p = on(&old, &[(Status, "completed")], Status);
        p.press(Button::Right, &old);
        p.press(Button::Down, &old);
        p.clamp(&new);
        assert_eq!((p.selected_facet(&new), value(&p, &new).as_deref()), (Some(Status), Some("not_started")));
        assert_eq!(facets(&p, &new)[0], Status, "the only one with a pick");
        // The facet itself is gone: the one in its row, at its first value.
        let mut p = on(&old, &[], Mood);
        p.press(Button::Right, &old);
        p.clamp(&index());
        assert_eq!(p.view(&index()).facet, index().shown_facets().len() - 1);
        assert_eq!(p.view(&index()).value, 0);
    }

    /// A finger on any row selects what is listed there: the rows as `app_curator::paint_lens` registers them, the tap as
    /// `app_touch` presses it.
    #[test]
    fn a_tap_selects_the_facet_or_value_listed_in_its_row() {
        use crate::touch::{Area, HitMap, TapAction};
        let ix = dead_ends(false);
        let tap = |p: &mut LensPage, row: usize| {
            let v = p.view(&ix);
            let (at, len) = if p.column() == Col::Facets { (v.facet, v.facets.len()) } else { (v.value, v.values.len()) };
            let mut hits = HitMap::default();
            (0..len).for_each(|k| hits.row(Area::new(0, k as i32 * 10, 100, 10), k));
            hits.list(at, len, 0.0, 10.0);
            match hits.tap(50.0, row as f32 * 10.0 + 5.0) {
                TapAction::Activate => drop(p.press(CONFIRM, &ix)),
                TapAction::Steps(n) => (0..n.abs()).for_each(|_| drop(p.press(if n < 0 { Button::Up } else { Button::Down }, &ix))),
                other => panic!("{other:?}"),
            }
        };
        let p = on(&ix, &[(Facet::System, "snes"), (Facet::Family, "puzzle")], Facet::Status);
        for (row, want) in facets(&p, &ix).into_iter().enumerate() {
            let mut p = p.clone();
            if want != Facet::Status {
                tap(&mut p, row);
            }
            assert_eq!(p.selected_facet(&ix), Some(want), "row {row}");
        }
        let mut p = on(&ix, &[(Facet::System, "snes")], Facet::Family);
        p.press(Button::Right, &ix);
        for (row, want) in ["racing", "rpg", "puzzle"].into_iter().enumerate().rev() {
            let mut p = p.clone();
            if row > 0 {
                tap(&mut p, row);
            }
            tap(&mut p, row);
            assert!(p.lens.picked(Facet::Family, want), "the second tap ticks what row {row} says: {:?}", p.lens);
        }
    }

    /// Any walk over the Lens: the lists hold each entry once, those with games or marks first; the cursor leaves its facet
    /// and value only when it is moved; A picks and X excludes the value it is on.
    #[test]
    fn any_walk_keeps_the_lists_whole_and_the_cursor_where_it_was() {
        let ix = dead_ends(true);
        let mut p = LensPage::new(Lens::default(), None);
        p.clamp(&ix);
        let keys = [Button::Down, Button::Right, CONFIRM, Button::Up, CONFIRM, Button::Left, Button::Down, Button::R1, Button::West, CONFIRM, Button::L1, Button::Mode, Button::North];
        let (mut seed, mut dead_facets, mut dead_values) = (7u32, 0, 0);
        for n in 0..12_000 {
            seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12_345);
            let b = keys[(seed >> 16) as usize % keys.len()];
            let (was, col, facet, val) = (p.lens.clone(), p.column(), p.selected_facet(&ix).unwrap(), value(&p, &ix));
            if b == Button::Mode { p.clear_all(&ix) } else { drop(p.press(b, &ix)) }
            let v = p.view(&ix);
            let mut all: Vec<Facet> = v.facets.iter().map(|f| f.0).collect();
            for (f, live) in &v.facets {
                assert_eq!(*live, v.marks.count(*f) != (0, 0) || ix.counts(&p.lens, *f, false).iter().any(|c| *c > 0), "{n}: {f:?}");
            }
            assert!(v.facets.windows(2).all(|w| w[0].1 >= w[1].1), "{n}: {:?}", v.facets);
            dead_facets += usize::from(v.facets.iter().any(|f| !f.1));
            all.sort_by_key(|f| f.index());
            assert_eq!(all, ix.shown_facets());
            let f = v.selected_facet().unwrap();
            let mut rows = v.values.clone();
            rows.sort_unstable();
            assert_eq!(rows, (0..ix.facet(f).values.len()).collect::<Vec<_>>());
            if p.column() == Col::Facets {
                let counts = ix.counts(&p.lens, f, false);
                let first: Vec<bool> = v.values.iter().map(|&i| counts[i] > 0 || v.marks.mark(f, i) != Mark::Off).collect();
                assert!(first.windows(2).all(|w| w[0] >= w[1]), "{n}: {f:?} {first:?}");
                dead_values += usize::from(first.contains(&false));
            }
            let moves = matches!(b, Button::Up | Button::Down | Button::L1 | Button::R1);
            if !moves || col == Col::Values {
                assert_eq!(f, facet, "{n}: {b:?}");
            }
            if !moves && col == Col::Values && p.column() == Col::Values {
                assert_eq!(value(&p, &ix), val, "{n}: {b:?}");
            }
            if (b == CONFIRM || b == Button::North) && col == Col::Values {
                let (fv, key, mut want) = (ix.facet(facet), val.unwrap(), was);
                let before = Marks::of(&want, &ix).mark(facet, fv.position(&key).unwrap());
                let mark = if b == CONFIRM { Mark::Included } else { Mark::Excluded };
                want.set(fv, &key, if before == mark { Mark::Off } else { mark });
                assert_eq!(p.lens, want, "{n}");
            }
        }
        assert!(dead_facets > 100 && dead_values > 100, "the walk met both: {dead_facets}, {dead_values}");
    }

    #[test]
    fn the_lens_keeps_its_selection_inside_a_smaller_index() {
        let ix = index();
        let mut p = LensPage::new(Lens::default(), None);
        (p.facet_at, p.value_at) = (40, 40);
        p.clamp(&ix);
        assert!(p.facet_at < ix.shown_facets().len());
        let f = p.selected_facet(&ix).unwrap();
        assert!(p.value_at < ix.facet(f).values.len());
        for _ in 0..30 {
            p.press(Button::R1, &ix);
        }
        assert_eq!(p.view(&ix).facet, ix.shown_facets().len() - 1, "L1/R1 stop at the ends");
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
            Some(Clear::All) => p.clear_all(ix),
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
        (moved.facet, moved.facet_at) = (None, 40);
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
