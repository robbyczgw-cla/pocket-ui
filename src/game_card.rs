//! The game card: one calm page about a game of the library (X on a game). Box art and the facts from
//! `gamedb` (Wikidata), the player's own status, time and note, a short description, and what else the
//! player owns by the same developer or in the same series. A plays, B goes back, Y sets the status and the
//! player's rating (a row of the same picker), X edits the note, up/down (L1/R1 a page) scroll.
//!
//! Opened by X on Home's Just Play, the card says why it picked the game in one line over the facts, and Right picks
//! another (`Out::Another`).
//!
//! Curator's rows (Echoes, Versions, Stickers; docs/CURATOR.md) sit under "Your game". Down moves onto them once the
//! first is in view, as onto spines; A on a row asks the app to open it (`Out::Row`), Up from the first goes back to
//! scrolling and A to Play.
//!
//! Drawn like the shelf: the game is a pulled-out paper label with its system's stripe; everything else
//! is Chalk and Dust on black; related games are spines.

use std::time::{Duration, Instant};

use crate::gfx::{mix, Canvas};
use crate::image::Image;
use crate::keyboard::{Keyboard, Outcome};
use crate::library_meta::{Status, NOTE_MAX, RATING_MAX};
use crate::pad::Button;
use crate::palette::*;
use crate::text::{Face, Text};
use crate::type_scale;

const LABEL_TOP: i32 = 112;
const LABEL_H: i32 = 300;
/// The Echoes row's words before its games (`paint_row`).
pub const ECHOES_SUBTITLE: &str = "More like this:";
/// The scrolling part starts under the label and ends above the hints.
const BODY_TOP: i32 = LABEL_TOP + LABEL_H + 28;
const BODY_BOTTOM_GAP: i32 = 130;

/// The label's height on a screen `h` lines high: `LABEL_H`, in 960's share of the height under 960 lines (`kit::chrome`,
/// the Brick's 1024x768 painted natively). A label 300 lines high there took 39 % of the screen against the Plus's 31 %
/// and left the body four lines, its last one cut over the hints; the title, the facts line and the
/// player's line keep their sizes, only the paper's empty band between them gives the lines back.
fn label_h(h: i32) -> i32 {
    // `kit::chrome`'s rule, written out so the label does not wait for it.
    if (740..960).contains(&h) { (LABEL_H * h + 480) / 960 } else { LABEL_H }
}

/// Where the scrolling body starts on a screen `h` lines high: 28 under the label (`BODY_TOP` from 960 lines on).
fn body_top(h: i32) -> i32 {
    LABEL_TOP + label_h(h) + 28
}

/// Vertical bands inside the card's top paper label: `(title_top, title_room, meta_y, foot)`.
/// On compact labels (`label < LABEL_H`, the Brick's 1024x768) the player foot sits a little lower
/// and the metadata line stays clamped above it so a two-line or Large title never pushes the
/// metadata line into the status/playtime line; full 300-line labels stay unchanged.
fn label_bands(y: i32, label: i32, size: u32, base: i32, old_lines: usize) -> (i32, i32, i32, i32) {
    let compact = label < LABEL_H;
    let foot = y + label - if compact { 24 } else { 40 };
    let meta_gap = type_scale::line(28, 12);
    let raw_meta_y = base + type_scale::line(50, 6) * (old_lines as i32 - 1) + 50 + type_scale::grow(28);
    let meta_y = raw_meta_y.min(foot - meta_gap);
    let mut title_top = base - type_scale::px(size) as i32;
    if compact {
        title_top = title_top.min(y + 18);
    }
    let title_gap = if compact { type_scale::px(14) as i32 } else { 12 };
    let room = (meta_y - type_scale::px(28) as i32 - title_gap - title_top).max(type_scale::px(21) as i32);
    (title_top, room, meta_y, foot)
}

/// Where the body ends over the hints: 130 lines over the bottom down to 960 lines; under them (the Brick's 1024x768,
/// painted natively, the label as tall as on 1080) it reaches the hints' own content bottom, the room the Plus's
/// body has for its rows (tests/brick_look_proportions.rs).
thread_local! {
    /// The scrolling body's top and bottom in the last card painted (snapshots print it, tests/brick_look_proportions.rs).
    pub static BODY_SEEN: std::cell::Cell<(i32, i32)> = const { std::cell::Cell::new((0, 0)) };
}

/// The size a fact's value is painted at in `room` px: Body 28, or 24 or 21 where one of its words is wider than the
/// column at 28 (a wrap breaks such a word in the middle). The words are measured plain: the value is painted whole,
/// and a word measured with `width` would count as a string of its own on the page (the translation checks).
fn value_px(text: &mut Text, value: &str, room: i32) -> u32 {
    // A word, or one hanzi or kana: where `wrap` may break (`text::line_units`), measured in the active language.
    [28, 24, 21].into_iter().find(|&px| text.words_fit(Face::Body, px, value, room)).unwrap_or(21)
}

fn body_bottom_gap(h: i32) -> i32 {
    if h < 960 { (h - crate::kit::content_bottom(h)).min(BODY_BOTTOM_GAP) } else { BODY_BOTTOM_GAP }
}
const LINE: i32 = 40;
/// The status picker's row after the five statuses: the player's rating, set with left and right.
const RATING_ROW: usize = Status::ALL.len();
/// The room a picker keeps above its first row for the heading (a 60 px title in Large text, baseline 36 px above the row).
const HEADING_ROOM: i32 = 100;
/// The picker's row "Wrong game? Choose another".
const CHOOSE_ROW: usize = RATING_ROW + 1;
/// Its last row, for games whose pictures come from the collection: "Wrong pictures? Look up again" (`rom_id`).
const LOOK_UP_ROW: usize = CHOOSE_ROW + 1;
/// One press of up/down scrolls this far.
pub(crate) const STEP: i32 = 2 * LINE;

/// A row the card paints by hand (not with `kit::shelf_row`/`kit::selection`), for the navigation explorer
/// (`nav_probe`, docs/dev/tests.md): operable there, and the focus on it when `focused`. Nothing without the probe.
fn probe_row(c: &Canvas, rect: (i32, i32, i32, i32), focused: bool) {
    crate::nav_probe::row(c, rect);
    if focused {
        crate::nav_probe::focus(c, rect);
    }
}

pub(crate) use crate::game_card_model::paint_problem;

/// The step from one fact to the next: 44 px at Body 28, more with Settings → Text size (`type_scale`).
fn row() -> i32 {
    type_scale::row(44, 28)
}

/// The step from one line of a text in Body 28 to the next (`LINE` in Normal).
fn line_step() -> i32 {
    type_scale::line(28, 12)
}

/// The step from one line to the next inside a fact or the note (36 px in Normal).
fn tight() -> i32 {
    type_scale::line(28, 8)
}

/// The room Just Play's line takes above the columns (a row and a little air).
fn surprise_h() -> i32 {
    row() + 14
}

/// A spine of Curator's rows and of "More by …".
fn spine_h() -> i32 {
    type_scale::row(72, 37)
}

pub use crate::game_card_model::{CardLink, CardSaves, Summary, RelatedGame, CardData, RowKind, CuratorRow, CardPicture, paint_mark, paint_stars};


pub enum Mode {
    View,
    /// The status picker with the highlighted row, and the stars on its rating row (0: none).
    Status {
        sel: usize,
        stars: u8,
    },
    Note(Box<Keyboard>),
    /// "Wrong game? Choose another": the entries offered and the highlighted one.
    Choose {
        sel: usize,
        rows: Vec<ChoiceRow>,
    },
    /// "Delete from the card?": what it frees, whether saves and states go too, the second A.
    Delete(DeleteSheet),
    /// X on the game's case: a short list of what else there is to do with the game, Delete among them
    /// ("Delete game" was only at the end of the full page).
    More { sel: usize, rows: Vec<MoreRow> },
    /// Soft-patch picker: choose between the unmodified original and any discovered patch (`softpatch`).
    Patch { sel: usize, rows: Vec<PatchRow> },
}

/// One row of the soft-patch picker (`Mode::Patch`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PatchRow {
    /// Choice id written to `softpatches.json` (`"none"` for original, or `PatchEntry::id`).
    pub id: String,
    pub title: String,
    pub meta: String,
    pub current: bool,
    /// True for the "Original (unpatched)" row so its title is translated; patch file names stay literal.
    pub translate_title: bool,
}

/// A row of the case's More sheet (X), top to bottom.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MoreRow {
    /// The full page, as SELECT.
    Details,
    /// The note's keyboard, as X on the page.
    Note,
    /// Soft-patch picker (when patches exist for this ROM).
    Patch,
    /// Download this RomM game without starting it.
    RommDownload,
    /// Sync this RomM game's save and Continue state now.
    RommSyncSaves,
    /// "Older saves": automatic older versions of the game's in-game save, where hosted.
    OlderSaves,
    /// "Hide from the shelf", where the page has it.
    Hide,
    /// "Delete from the card": the page's delete sheet, which asks twice.
    Delete,
    /// The game's console page, where START chooses the emulator (`console_page`): the way to it from the Cabinet.
    Console,
    /// "This game", as START (`CardData::this_game_in_more`): its Runs on.
    ThisGame,
}

impl MoreRow {
    pub fn label(self) -> &'static str {
        match self {
            MoreRow::Details => "Details",
            MoreRow::Note => "Note",
            MoreRow::Patch => "Patch",
            MoreRow::RommDownload => "Download",
            MoreRow::RommSyncSaves => "Sync saves",
            MoreRow::OlderSaves => "Older saves",
            MoreRow::Hide => "Hide from the shelf",
            MoreRow::Delete => "Delete from the card",
            MoreRow::Console => "Console page",
            MoreRow::ThisGame => "This game",
        }
    }
}


/// What "Delete from the card" would take, as the sheet says it (`game_files::Plan`, worked out on a thread).
#[derive(Clone, Debug, PartialEq)]
pub struct DeleteInfo {
    pub game_bytes: u64,
    /// The game's files (a folder counts as one).
    pub files: usize,
    /// The first few file names.
    pub names: Vec<String>,
    /// Saves and states found: how many, how big.
    pub kept_files: usize,
    pub kept_bytes: u64,
}

impl DeleteInfo {
    fn freed_summary(&self, with_saves: bool) -> String {
        let freed = self.game_bytes + if with_saves { self.kept_bytes } else { 0 };
        let files = self.files + if with_saves { self.kept_files } else { 0 };
        let size = crate::storage::size(freed);
        if files == 1 { format!("Frees {size}: 1 file.") } else { format!("Frees {size}: {files} files.") }
    }
}

/// Bounce guard on the delete sheet: ignore A for half a second after opening the sheet and after arming Delete,
/// so a bouncing button or injected double-press cannot open, arm and confirm a deletion in one burst.
pub const DELETE_A_GUARD: Duration = Duration::from_millis(500);

/// The delete sheet's state.
#[derive(Clone, Debug, PartialEq)]
pub struct DeleteSheet {
    /// None while it is worked out; Err when the game can't be deleted (gone, not a game).
    pub info: Option<Result<DeleteInfo, String>>,
    /// Saves and states go too (off unless the player turns it on).
    pub with_saves: bool,
    /// 0: Saves and states, 1: Delete.
    pub sel: usize,
    /// A was pressed on Delete once: the next A deletes.
    pub armed: bool,
    /// Sync shares saves or states: deleting them reaches the other devices.
    pub synced: bool,
    /// The delete runs.
    pub busy: bool,
    /// Ignore A until this instant: bounce guard after opening the sheet and after arming Delete.
    pub a_ready_at: Option<Instant>,
    /// Opened from the case's More sheet (X), on this row of it: B goes back there, one step (docs/UI-SCHEME.md).
    pub from_more: Option<usize>,
}

impl DeleteSheet {
    /// Opens the delete sheet with `Delete` selected and a short bounce guard on A.
    pub fn open_at(now: Instant) -> Self {
        Self {
            info: None,
            with_saves: false,
            sel: 1,
            armed: false,
            synced: false,
            busy: false,
            a_ready_at: Some(now + DELETE_A_GUARD),
            from_more: None,
        }
    }
}

/// One entry offered by "Wrong game? Choose another".
#[derive(Clone, Debug, PartialEq)]
pub struct ChoiceRow {
    pub title: String,
    /// "Game Boy · 1992 · Nintendo R&D1".
    pub meta: String,
    pub choice: crate::gamedb::Choice,
    /// The entry the card shows now.
    pub current: bool,
}

/// What a button press on the card asks the app to do.
#[derive(Debug, PartialEq)]
pub enum Out {
    None,
    Play,
    Back,
    SetStatus(Status),
    /// The rating row of the picker: 0 takes the rating away.
    SetRating(u8),
    SetNote(String),
    /// The status picker's "Wrong game? Choose another": the app finds the entries to offer ([`Card::open_chooser`]).
    ChooseGame,
    /// Its "Wrong pictures? Look up again": the game's pictures and checksum are dropped and looked up afresh
    /// (`rom_id::forget`, `app_identify`).
    LookUpAgain,
    SetChoice(crate::gamedb::Choice),
    /// Selected a soft patch edition (`"none"` for original, or `PatchEntry::id`).
    SetPatch(String),
    /// A on a Curator row.
    Row(RowKind),
    /// START: the "This game" page (`this_game_page`), with "Runs on" (`emu_choice_page`) in it.
    Emulator,
    /// Right on a card opened by Just Play (X on its row): pick another game.
    Another,
    /// A on "Hide from the shelf" (`app_storage`).
    Hide,
    /// A on More's "Console": the game's console page over the card; its last B comes back to the card (`app_console`).
    Console,
    /// A on "Delete from the card": the sheet is open, the app works out what it takes ([`Card::delete_info`]).
    PlanDelete,
    /// The second A on Delete.
    Delete { with_saves: bool },
    /// SELECT switched between the box and the page: kept for the next card (`App::game_box`).
    Details { boxed: bool },
    /// A on a fact that leads to the player's other games: the list of `CardData::links[i]` (`app_connections`).
    Connection(usize),
    /// The second A of a photo's delete in the open case (`album`): the app takes it out of the album.
    DeletePhoto(std::path::PathBuf),
    /// Down opened the case: what is in it is seen (`album::mark_seen`; its "New" marks stay for this look).
    AlbumOpened,
}

pub struct Card {
    pub data: CardData,
    /// The game's screenshot and title screen under its facts (`app_pictures.rs`); empty when it has none or the
    /// player chose box art only.
    pub pictures: Vec<CardPicture>,
    pub scroll: i32,
    /// How far the body can scroll, known after it was painted once.
    max_scroll: i32,
    pub mode: Mode,
    /// The Curator row the selection is on (None: the card scrolls, A plays).
    pub focus: Option<usize>,
    /// Where each Curator row is in the scrolling body (top, height), and how tall the body's view is; from the
    /// last paint.
    row_at: std::cell::RefCell<Vec<(i32, i32)>>,
    /// Where the pictures' row is in the scrolling body (top, height, its gap to the rows included), as last painted.
    pictures_at: std::cell::Cell<Option<(i32, i32)>>,
    view_h: i32,
    /// The body's top on screen in the last paint (`body_top`).
    view_top: i32,
    /// Shown as the game's box (`game_box`, SELECT switches); None: the page.
    pub boxed: Option<crate::game_box::BoxView>,
    /// Shown as the one-screen info page (`game_info`; the Minimal, Cards and Split looks); None: the page or the box.
    pub info: Option<crate::game_info::InfoView>,
    /// Opened as the info page: SELECT goes between it and the full page, and the box is never shown.
    pub info_look: bool,
    /// The page was turned to from the box (SELECT): stickers put on or taken off on it go back to the box, where the case
    /// shows them land (`App::card_back_to_box`).
    pub from_box: bool,
}

/// The baseline of the body's first headings ("About the game", "Your game") below `top`: lower by what Large adds to
/// their type, or the marks over a capital ("Über das Spiel") go past the top of the body and are cut off there.
fn heading_baseline(top: i32) -> i32 {
    top + 34 + type_scale::grow(37)
}

/// The room for one of the card's pictures on a screen `screen_w` wide: two side by side with a gap.
pub fn picture_box(screen_w: i32) -> (i32, i32) {
    ((screen_w - 2 * MARGIN - 24) / 2, 220)
}

impl Card {
    pub fn new(data: CardData) -> Self {
        Card {
            data,
            pictures: Vec::new(),
            scroll: 0,
            max_scroll: 0,
            mode: Mode::View,
            focus: None,
            row_at: Default::default(),
            pictures_at: Default::default(),
            view_h: 0,
            view_top: BODY_TOP,
            boxed: None,
            info: None,
            info_look: false,
            from_box: false,
        }
    }

    /// Where Curator's rows are on screen as last painted, (top, height), cut to the card's scrolling body; None
    /// for a row out of view. For taps (`app_curator`).
    pub fn row_areas(&self) -> Vec<Option<(i32, i32)>> {
        let body = self.view_top;
        let view = (body, body + self.view_h);
        self.row_at
            .borrow()
            .iter()
            .map(|&(top, h)| {
                let (a, b) = ((body + top - self.scroll).max(view.0), (body + top + h - self.scroll).min(view.1));
                (self.view_h > 0 && b > a).then_some((a, b - a))
            })
            .collect()
    }

    /// Puts the selection on Curator row `i` (a tap), scrolled into view.
    pub fn focus_row(&mut self, i: usize) {
        if i < self.data.rows.len() && matches!(self.mode, Mode::View) {
            self.focus = Some(i);
            self.reveal(i);
        }
    }

    /// Whether row `i` is wholly in view at the current scroll.
    fn row_visible(&self, i: usize) -> bool {
        self.row_at.borrow().get(i).is_some_and(|&(top, h)| self.view_h > 0 && top >= self.scroll && top + h <= self.scroll + self.view_h)
    }

    /// Scrolls just enough to show row `i` whole. Going down, the view's top edge then stands on the top of a row, never
    /// half way through one (0.8 check video on the Brick: "Versions" half under the card's head, faded); `paint`
    /// leaves the fade off there, as nothing is cut.
    fn reveal(&mut self, i: usize) {
        let Some((top, h)) = self.row_at.borrow().get(i).copied() else { return };
        if top < self.scroll {
            self.scroll = top.max(0);
        } else if top + h > self.scroll + self.view_h {
            // Clear of the fade at the bottom edge where the card goes on (`paint`'s FADE), else to its end.
            let want = top + h - self.view_h + 36;
            let limit = self.max_scroll.max(top + h - self.view_h);
            // The first row from there on (row `i` at the latest) starts the view, while that leaves the card's end;
            // near the end (a short card) the last row top that still shows row `i` whole.
            let tops: Vec<i32> = self.row_at.borrow().iter().map(|&(t, _)| t).filter(|&t| t <= top && t <= limit).collect();
            let edge = tops.iter().copied().filter(|&t| t >= want).min()
                .or_else(|| tops.iter().copied().filter(|&t| t >= top + h - self.view_h).max());
            self.scroll = edge.unwrap_or(want.min(limit));
        }
    }

    /// Scrolls the focused row into view after a paint has measured the rows.
    pub fn reveal_focused(&mut self) {
        if let Some(i) = self.focus {
            self.reveal(i);
        }
    }

    /// The view's top edge stands exactly on a row's top (or the pictures' top): nothing is cut there, so it doesn't fade.
    fn top_on_a_row(&self) -> bool {
        self.row_at.borrow().iter().any(|&(t, _)| t == self.scroll) || self.pictures_at.get().is_some_and(|(t, _)| t == self.scroll)
    }

    /// Whether row `j` follows row `i` with nothing to read between them (the card's rows do).
    fn next_to(&self, i: usize, j: usize) -> bool {
        let at = self.row_at.borrow();
        match (at.get(i), at.get(j)) {
            (Some(&(ti, hi)), Some(&(tj, hj))) => (tj - (ti + hi)).abs() <= 40 || (ti - (tj + hj)).abs() <= 40,
            _ => true,
        }
    }

    /// Down on the card: onto the next row when it follows on or is in view (or the next one after the focused row),
    /// else a scroll; past the last row in view the focus goes.
    fn down(&mut self) -> Out {
        let n = self.data.rows.len();
        match self.focus {
            Some(i) if i + 1 < n && (self.next_to(i, i + 1) || self.row_visible(i + 1)) => {
                self.focus = Some(i + 1);
                self.reveal(i + 1);
                Out::None
            }
            Some(i) => {
                self.scroll_by(STEP);
                if !self.row_visible(i) {
                    self.focus = None;
                }
                Out::None
            }
            None => match (0..n).find(|&j| self.row_visible(j)) {
                Some(j) => {
                    self.focus = Some(j);
                    Out::None
                }
                None => self.scroll_by(STEP),
            },
        }
    }

    fn up(&mut self) -> Out {
        match self.focus {
            Some(0) => {
                self.focus = None;
                Out::None
            }
            Some(i) if self.next_to(i - 1, i) || self.row_visible(i - 1) => {
                self.focus = Some(i - 1);
                self.reveal(i - 1);
                Out::None
            }
            // From the last row up into the text above it.
            Some(_) => {
                self.focus = None;
                self.scroll_by(-STEP)
            }
            None => self.scroll_by(-STEP),
        }
    }

    /// Where in the card the player is (for the UI sounds): the mode, the picker row, the typed text.
    pub fn mode_mark(&self) -> (u8, usize, usize, usize) {
        match &self.mode {
            Mode::View => (0, 0, 0, 0),
            Mode::Status { sel, stars } => (1, *sel, *stars as usize, 0),
            Mode::Note(kb) => (2, kb.row * 16 + kb.col, kb.text.len(), kb.shift as usize * 2 + kb.symbols as usize),
            Mode::Choose { sel, rows } => (3, *sel, rows.len(), 0),
            Mode::Delete(d) => (5, d.sel, d.with_saves as usize * 2 + d.armed as usize, d.info.is_some() as usize),
            Mode::More { sel, rows } => (6, *sel, rows.len(), 0),
            Mode::Patch { sel, rows } => (7, *sel, rows.len(), 0),
        }
    }

    /// What deleting would take arrived (or why it can't be done); `synced`: Sync shares saves or states.
    pub fn delete_info(&mut self, info: Result<DeleteInfo, String>, synced: bool) {
        if let Mode::Delete(d) = &mut self.mode {
            d.info = Some(info);
            d.synced = synced;
        }
    }

    /// The delete failed: the sheet stays, saying why.
    pub fn delete_failed(&mut self, why: String) {
        if let Mode::Delete(d) = &mut self.mode {
            d.busy = false;
            d.armed = false;
            d.info = Some(Err(why));
        }
    }

    /// Shows the entries for "Wrong game? Choose another", the current one highlighted.
    pub fn open_chooser(&mut self, rows: Vec<ChoiceRow>) {
        let sel = rows.iter().position(|r| r.current).unwrap_or(0);
        self.mode = Mode::Choose { sel, rows };
    }

    /// Shows the soft-patch picker (Original + every discovered patch), highlighting the active choice.
    pub fn open_patch_picker(&mut self, rows: Vec<PatchRow>) {
        let sel = rows.iter().position(|r| r.current).unwrap_or(0);
        self.mode = Mode::Patch { sel, rows };
    }

    pub fn scrollable(&self) -> bool {
        self.max_scroll > 0
    }

    /// Opens the card as the info page (`game_info`) instead of the page or the box.
    pub fn show_info(&mut self) {
        self.boxed = None;
        self.info = Some(crate::game_info::InfoView::default());
        self.info_look = true;
    }

    pub fn press(&mut self, b: Button) -> Out {
        self.press_at(b, Instant::now())
    }

    pub fn press_at(&mut self, b: Button, now: Instant) -> Out {
        if self.data.plain && matches!(b, Button::West | Button::North | Button::Select | Button::Start) {
            return Out::None;
        }
        // The info page: up and down scroll its description, SELECT shows the full page; the rest as on the page.
        // The short card goes nowhere from its facts.
        let links = if self.data.plain { 0 } else { self.data.links.len() };
        if let (Mode::View, Some(info)) = (&self.mode, self.info.as_mut()) {
            match b {
                // Onto the facts that lead to the player's other games first (Connections), then the description.
                Button::Up | Button::Down if info.link_step(b == Button::Down, links) => return Out::None,
                Button::East if info.link.is_some_and(|l| l < links) => return Out::Connection(info.link.unwrap_or(0)),
                Button::Up | Button::Down | Button::L1 | Button::R1 => {
                    let step = if matches!(b, Button::L1 | Button::R1) { 4 * STEP } else { STEP };
                    info.scroll_by(if matches!(b, Button::Up | Button::L1) { -step } else { step });
                    return Out::None;
                }
                Button::Select => {
                    self.info = None;
                    self.scroll = 0;
                    return Out::None;
                }
                Button::Left => return Out::None,
                Button::Right if self.data.surprise.is_none() => return Out::None,
                _ => {}
            }
        }
        // The open case with its photos (`album`): every key is its own while it is open.
        if let (Mode::View, Some(bx)) = (&self.mode, self.boxed.as_mut()) {
            if let Some(view) = bx.album.as_mut() {
                let photos = self.data.album.as_ref().map_or(&[][..], |a| &a.photos[..]);
                return match view.press(b, photos) {
                    crate::album::AlbumOut::None => Out::None,
                    crate::album::AlbumOut::Shut => {
                        bx.album = None;
                        Out::None
                    }
                    crate::album::AlbumOut::Delete(file) => Out::DeletePhoto(file),
                };
            }
            // Down on the front: the case lies down and opens, its photos in it.
            if b == Button::Down && !bx.back && bx.flip_at_rest() && self.data.album.is_some() && self.data.surprise.is_none() {
                let n = self.data.album.as_ref().map_or(0, |a| a.photos.len());
                bx.album = Some(crate::album::AlbumView::new(n));
                return Out::AlbumOpened;
            }
        }
        // The box: LEFT/RIGHT turn it over, up and down scroll its back, SELECT shows the page; the rest as on the page.
        if let (Mode::View, Some(bx)) = (&self.mode, self.boxed.as_mut()) {
            // The real back zoomed (R2): the D-pad moves it, B or R2 leaves the zoom first; nothing else meanwhile.
            if bx.zoomed() {
                match b {
                    Button::Left => bx.zoom_pan(-1, 0),
                    Button::Right => bx.zoom_pan(1, 0),
                    Button::Up => bx.zoom_pan(0, -1),
                    Button::Down => bx.zoom_pan(0, 1),
                    Button::South | Button::R2 => bx.zoom_toggle(),
                    _ => {}
                }
                return Out::None;
            }
            if b == Button::R2 && bx.zoomable() {
                bx.zoom_toggle();
                return Out::None;
            }
            match b {
                Button::Right if self.data.surprise.is_some() => return Out::Another,
                Button::Left | Button::Right => {
                    bx.flip();
                    return Out::None;
                }
                // On the back, the facts that lead to the player's other games are picked as the card's rows are.
                Button::Up | Button::Down if bx.back && links > 0 => {
                    bx.link_step(b == Button::Down, links, STEP);
                    return Out::None;
                }
                Button::East if bx.back && bx.link.is_some_and(|l| l < links) => return Out::Connection(bx.link.unwrap_or(0)),
                Button::Up | Button::Down | Button::L1 | Button::R1 => {
                    let step = if matches!(b, Button::L1 | Button::R1) { 4 * STEP } else { STEP };
                    if matches!(b, Button::L1 | Button::R1) {
                        // Page past the facts: paint_back must not reveal the old selection again.
                        bx.link = None;
                    }
                    bx.scroll_by(if matches!(b, Button::Up | Button::L1) { -step } else { step });
                    return Out::None;
                }
                Button::Select => {
                    self.boxed = None;
                    self.from_box = true;
                    return Out::Details { boxed: false };
                }
                // X: the More sheet over the case (Details, Note, Hide, Delete); Y still picks the status.
                Button::North => {
                    self.mode = Mode::More { sel: 0, rows: self.more_rows() };
                    return Out::None;
                }
                _ => {}
            }
        }
        match &mut self.mode {
            Mode::View => match b {
                Button::East => match self.focus.and_then(|i| self.data.rows.get(i)).map(|r| r.kind) {
                    // "Delete from the card": the sheet at once, Delete selected; the app works out what it takes.
                    Some(RowKind::Delete) => {
                        self.mode = Mode::Delete(DeleteSheet::open_at(now));
                        Out::PlanDelete
                    }
                    Some(RowKind::Hide) => Out::Hide,
                    Some(kind) => Out::Row(kind),
                    None => Out::Play,
                },
                // B goes back one step (docs/UI-SCHEME.md): from the page turned to from the box (SELECT, More › Details)
                // to the box, from the page of the info looks to their info page; the box, the info page and a page the
                // card opened on go back to the shelf (RG Rotate 05.12.2026: B on the page went past the box).
                Button::South if self.from_box && self.boxed.is_none() && self.info.is_none() => {
                    self.boxed = Some(crate::game_box::BoxView::new());
                    self.from_box = false;
                    self.focus = None;
                    Out::Details { boxed: true }
                }
                Button::South if self.info_look && self.info.is_none() => {
                    self.focus = None;
                    self.info = Some(crate::game_info::InfoView::default());
                    Out::None
                }
                Button::South => Out::Back,
                Button::Start if self.data.app_game => Out::None,
                Button::Start => Out::Emulator,
                // SELECT: back to the info page in the looks that open it, the game's box again in the others.
                Button::Select if self.info_look => {
                    self.focus = None;
                    self.info = Some(crate::game_info::InfoView::default());
                    Out::None
                }
                Button::Select => {
                    self.boxed = Some(crate::game_box::BoxView::new());
                    self.from_box = false;
                    Out::Details { boxed: true }
                }
                Button::Up => self.up(),
                Button::Down => self.down(),
                Button::Right if self.data.surprise.is_some() => Out::Another,
                Button::L1 => {
                    self.focus = None;
                    self.scroll_by(-(4 * STEP))
                }
                Button::R1 => {
                    self.focus = None;
                    self.scroll_by(4 * STEP)
                }
                // Y (the left face button): the status; the suggestion is picked in advance.
                Button::West => {
                    let current = self.data.suggestion.unwrap_or(self.data.status);
                    self.mode = Mode::Status {
                        sel: Status::ALL.iter().position(|s| *s == current).unwrap_or(0),
                        stars: self.data.rating,
                    };
                    Out::None
                }
                // X (the top face button): the note.
                Button::North => {
                    self.mode = Mode::Note(Box::new(Keyboard {
                        text: self.data.note.clone(),
                        ..Default::default()
                    }));
                    Out::None
                }
                _ => Out::None,
            },
            Mode::Status { sel, stars } => match b {
                // On the rating row left and right give fewer or more stars; elsewhere they move like up and down.
                Button::Left if *sel == RATING_ROW => {
                    *stars = stars.saturating_sub(1);
                    Out::None
                }
                Button::Right if *sel == RATING_ROW => {
                    *stars = (*stars + 1).min(RATING_MAX);
                    Out::None
                }
                Button::East if *sel == RATING_ROW => {
                    let rating = *stars;
                    self.mode = Mode::View;
                    self.data.rating = rating;
                    Out::SetRating(rating)
                }
                Button::Up | Button::Left => {
                    *sel = sel.saturating_sub(1);
                    Out::None
                }
                Button::Down | Button::Right => {
                    *sel = (*sel + 1).min(if self.data.look_up { LOOK_UP_ROW } else { CHOOSE_ROW });
                    Out::None
                }
                Button::East if *sel == CHOOSE_ROW => {
                    self.mode = Mode::View;
                    Out::ChooseGame
                }
                Button::East if *sel == LOOK_UP_ROW => {
                    self.mode = Mode::View;
                    Out::LookUpAgain
                }
                Button::East => {
                    let status = Status::ALL[*sel];
                    self.mode = Mode::View;
                    self.data.status = status;
                    self.data.suggestion = None;
                    Out::SetStatus(status)
                }
                Button::South => {
                    self.mode = Mode::View;
                    Out::None
                }
                _ => Out::None,
            },
            Mode::Choose { sel, rows } => match b {
                Button::Up | Button::Left => {
                    *sel = sel.saturating_sub(1);
                    Out::None
                }
                Button::Down | Button::Right => {
                    *sel = (*sel + 1).min(rows.len().saturating_sub(1));
                    Out::None
                }
                Button::East => {
                    let pick = rows.get(*sel).map(|r| r.choice.clone());
                    self.mode = Mode::View;
                    pick.map_or(Out::None, Out::SetChoice)
                }
                // B goes back one step (docs/UI-SCHEME.md): to the status picker it was opened from, on its row, not past
                // it to the card (05.12.2026, the navigation explorer in Android's handheld view).
                Button::South => {
                    self.mode = Mode::Status { sel: CHOOSE_ROW, stars: self.data.rating };
                    Out::None
                }
                _ => Out::None,
            },
            Mode::Delete(d) => {
                if d.busy {
                    return Out::None;
                }
                let ready = matches!(d.info, Some(Ok(_)));
                let has_saves = matches!(&d.info, Some(Ok(i)) if i.kept_files > 0);
                let a_guarded = d.a_ready_at.is_some_and(|until| now < until);
                match b {
                    Button::South if d.armed => d.armed = false,
                    // One step back: to the More sheet it came from, on Delete (05.12.2026: B went past it to the box).
                    Button::South => {
                        let back = d.from_more;
                        self.mode = match back {
                            Some(sel) => Mode::More { sel, rows: self.more_rows() },
                            None => Mode::View,
                        }
                    }
                    Button::Up if has_saves => {
                        d.sel = 0;
                        d.armed = false;
                    }
                    Button::Down => {
                        d.sel = 1;
                        d.armed = false;
                    }
                    Button::Left | Button::Right if d.sel == 0 && has_saves => {
                        d.with_saves = !d.with_saves;
                        d.armed = false;
                    }
                    Button::East if a_guarded => {}
                    Button::East if d.sel == 0 && has_saves => {
                        d.with_saves = !d.with_saves;
                        d.armed = false;
                    }
                    Button::East if d.sel == 1 && ready && !d.armed => {
                        d.armed = true;
                        d.a_ready_at = Some(now + DELETE_A_GUARD);
                    }
                    Button::East if d.sel == 1 && ready => {
                        d.busy = true;
                        return Out::Delete { with_saves: d.with_saves };
                    }
                    _ => {}
                }
                Out::None
            }
            Mode::More { sel, rows } => {
                match b {
                    Button::Up => *sel = (*sel + rows.len() - 1) % rows.len(),
                    Button::Down => *sel = (*sel + 1) % rows.len(),
                    Button::South => self.mode = Mode::View,
                    Button::East => {
                        let row = rows[(*sel).min(rows.len() - 1)];
                        self.mode = Mode::View;
                        return self.more_pick_at(row, now);
                    }
                    _ => {}
                }
                Out::None
            }
            Mode::Patch { sel, rows } => match b {
                Button::Up | Button::Left => {
                    *sel = sel.saturating_sub(1);
                    Out::None
                }
                Button::Down | Button::Right => {
                    *sel = (*sel + 1).min(rows.len().saturating_sub(1));
                    Out::None
                }
                Button::East => {
                    let pick = rows.get(*sel).map(|r| r.id.clone());
                    self.mode = Mode::View;
                    pick.map_or(Out::None, Out::SetPatch)
                }
                Button::South => {
                    self.mode = Mode::View;
                    Out::None
                }
                _ => Out::None,
            },
            Mode::Note(kb) => {
                let outcome = kb.press(b);
                if kb.text.chars().count() > NOTE_MAX {
                    kb.text = kb.text.chars().take(NOTE_MAX).collect();
                }
                match outcome {
                    Outcome::Editing => Out::None,
                    Outcome::Cancelled => {
                        self.mode = Mode::View;
                        Out::None
                    }
                    Outcome::Done(text) => {
                        self.mode = Mode::View;
                        let note = text.split_whitespace().collect::<Vec<_>>().join(" ");
                        self.data.note = note.clone();
                        Out::SetNote(note)
                    }
                }
            }
        }
    }

    fn scroll_by(&mut self, d: i32) -> Out {
        let mut to = (self.scroll + d).clamp(0, self.max_scroll);
        // The pictures under the facts are seen whole or not at all at the view's top: a step that would stop inside them
        // goes to their top (up) or past them to the first row (down). Up from Echoes on the RG Rotate (720x720, 04.12.)
        // left their faded bottom edges under the card's head: "a grey blurred bar and a tiny Konami copyright screen".
        if let Some((top, h)) = self.pictures_at.get().filter(|&(_, h)| h <= self.view_h) {
            if to > top && to < top + h {
                // Near the card's end (nothing after them to stand on) a step down still reaches the end.
                if d < 0 {
                    to = top;
                } else if top + h <= self.max_scroll {
                    to = top + h;
                }
            }
        }
        self.scroll = to;
        Out::None
    }

    /// Whether START gives way to the view's own keys in the bar (`kit::start_yields`): on the 3D case SELECT (the card's
    /// page: stickers, versions, hide or delete) and turning it over come before START's This game.
    pub fn start_yields(&self) -> bool {
        matches!(self.mode, Mode::View) && self.boxed.is_some()
    }

    /// The hints every screen's bar shows (the `kit::MAX_HINTS` most needed, in this view's order of need; a wider bar adds more).
    pub fn shown_hints(&self) -> Vec<(&'static str, &'static str)> {
        let _order = crate::kit::start_yields(self.start_yields());
        crate::kit::top_hints(&self.hints(), crate::kit::MAX_HINTS)
    }

    fn paint_hints(&self, c: &mut Canvas, text: &mut Text) {
        let _order = crate::kit::start_yields(self.start_yields());
        crate::setup::hints(c, text, &self.hints());
    }

    /// The case's More sheet: Details and Note always, Hide and Delete where the page offers them (a card that can be
    /// written, not in Kids Mode: `app_storage::card_manage_rows`).
    pub fn more_rows(&self) -> Vec<MoreRow> {
        let mut rows = vec![MoreRow::Details, MoreRow::Note];
        if self.data.this_game_in_more && !self.data.app_game {
            rows.push(MoreRow::ThisGame);
        }
        if self.data.console_page {
            rows.push(MoreRow::Console);
        }
        for (kind, row) in [
            (RowKind::Patch, MoreRow::Patch),
            (RowKind::RommDownload, MoreRow::RommDownload),
            (RowKind::RommSyncSaves, MoreRow::RommSyncSaves),
            (RowKind::OlderSaves, MoreRow::OlderSaves),
            (RowKind::Hide, MoreRow::Hide),
            (RowKind::Delete, MoreRow::Delete),
        ] {
            if self.data.rows.iter().any(|r| r.kind == kind) {
                rows.push(row);
            }
        }
        rows
    }

    /// A on a row of the More sheet: what the same row does on the page.
    fn more_pick_at(&mut self, row: MoreRow, now: Instant) -> Out {
        match row {
            MoreRow::Details => {
                self.boxed = None;
                self.from_box = true;
                Out::Details { boxed: false }
            }
            MoreRow::Note => {
                self.mode = Mode::Note(Box::new(Keyboard { text: self.data.note.clone(), ..Default::default() }));
                Out::None
            }
            MoreRow::Patch => Out::Row(RowKind::Patch),
            MoreRow::RommDownload => Out::Row(RowKind::RommDownload),
            MoreRow::RommSyncSaves => Out::Row(RowKind::RommSyncSaves),
            MoreRow::OlderSaves => Out::Row(RowKind::OlderSaves),
            MoreRow::Console => Out::Console,
            MoreRow::ThisGame => Out::Emulator,
            MoreRow::Hide => Out::Hide,
            // The page's sheet, over the case: two A presses, B keeps the game, saves stay unless chosen.
            MoreRow::Delete => {
                let from_more = self.more_rows().iter().position(|r| *r == MoreRow::Delete);
                self.mode = Mode::Delete(DeleteSheet { from_more, ..DeleteSheet::open_at(now) });
                Out::PlanDelete
            }
        }
    }

    /// The button hints for the current mode.
    pub fn hints(&self) -> Vec<(&'static str, &'static str)> {
        match self.mode {
            Mode::View if self.boxed.as_ref().is_some_and(|b| b.album.is_some()) => {
                let n = self.data.album.as_ref().map_or(0, |a| a.photos.len());
                self.boxed.as_ref().and_then(|b| b.album.as_ref()).map_or_else(Vec::new, |v| v.hints(n))
            }
            Mode::View if self.boxed.as_ref().is_some_and(|b| b.zoomed()) => vec![("B", "Back"), ("D-PAD", "Move"), ("R2", "Zoom out")],
            Mode::View if self.boxed.is_some() => {
                // Y (the status) and X (the note) work as on the page; their hints make room for the box's own, so the
                // bar fits a 640 px screen.
                let a = if self.boxed.as_ref().is_some_and(|b| b.back && b.link.is_some()) { "Open" } else { "Play" };
                // X More (Details, Note, Hide, Delete) before SELECT, which the bar's four places then leave out
                // (it still works, and Details in More does the same).
                let mut h = vec![("A", a), ("B", "Back"), ("< >", "Turn over"), ("X", "More"), ("SELECT", "Details")];
                // START as on the page: the game's settings, a port's performance and fan (an Android app game has none).
                if self.data.surprise.is_none() && !self.data.app_game {
                    h.push(("START", if self.data.port.is_some() { "Performance" } else { "This game" }));
                }
                if self.data.surprise.is_some() {
                    h[2] = ("LEFT", "Turn over");
                    h.insert(2, ("RIGHT", "Another"));
                }
                if self.boxed.as_ref().is_some_and(|b| b.scrollable()) {
                    h.push(("L1 R1", "Scroll"));
                }
                // A real back (ScreenScraper's) at rest: R2 zooms it. A bar with four places shows it instead of X, SELECT
                // and START (all still work, and come after it: a wider bar and a TV remote's sheet still offer them; before 0.9,
                // a remote could not reach This game on such a box).
                let mut later = Vec::new();
                if self.boxed.as_ref().is_some_and(|b| b.zoomable()) {
                    later.extend(h.iter().copied().filter(|(k, _)| matches!(*k, "X" | "START" | "SELECT")));
                    h.retain(|(k, _)| !matches!(*k, "SELECT" | "START" | "X"));
                    let at = h.iter().position(|(_, v)| *v == "Turn over").map_or(h.len(), |i| i + 1);
                    h.insert(at, ("R2", "Zoom"));
                }
                // Down on the front opens the case (`album`). With photos in it, a bar with four places names it instead
                // of START (which still works, as on the page, and comes after it): the photos are what the box has new to show.
                let photos = self.data.album.as_ref().is_some_and(|a| !a.photos.is_empty());
                if photos && self.data.surprise.is_none() && self.boxed.as_ref().is_some_and(|b| !b.back) {
                    later.extend(h.iter().copied().filter(|(k, _)| *k == "START"));
                    h.retain(|(k, _)| *k != "START");
                    let at = h.iter().position(|(_, v)| *v == "Turn over").map_or(h.len(), |i| i + 1);
                    h.insert(at, ("DOWN", "Photos"));
                }
                // START This game, the way to the game's emulator, among the four (choosing the emulator was
                // "extremely hidden", the case's bar left START out in Shelf and Cabinet): right after X More, and Turn over gives
                // way where only four fit (Left/Right still turn the case, which shows it can); a wider bar shows it next.
                if let Some(s) = h.iter().position(|(k, _)| *k == "START") {
                    let start = h.remove(s);
                    let at = h.iter().position(|(k, _)| *k == "X").map_or(h.len(), |i| i + 1);
                    h.insert(at, start);
                    if let Some(t) = h.iter().position(|(_, v)| *v == "Turn over") {
                        let turn = h.remove(t);
                        let after = h.iter().position(|(k, _)| *k == "START").map_or(h.len(), |i| i + 1);
                        h.insert(after, turn);
                    }
                }
                // On a back that scrolls, L1 R1 Scroll among the four, right after START This game, and X More after it
                // (it still works, as SELECT Details does): the player who turned the case knows Left and Right already,
                // and reading the back is what it is turned for (Turn over had pushed Scroll off the
                // Brick's bar; UX audit 05.12.2026: X More pushed it off the Plus's bar and German's on the Brick).
                if self.boxed.as_ref().is_some_and(|b| b.back && b.scrollable()) {
                    if let Some(sc) = h.iter().position(|(k, _)| *k == "L1 R1") {
                        let scroll = h.remove(sc);
                        let at = h.iter().position(|(k, _)| *k == "START").or_else(|| h.iter().position(|(k, _)| *k == "B")).map_or(h.len(), |i| i + 1);
                        h.insert(at, scroll);
                        if let Some(x) = h.iter().position(|(k, _)| *k == "X").filter(|x| *x < at) {
                            let more = h.remove(x);
                            h.insert(at, more);
                        }
                    }
                }
                h.extend(later);
                h
            }
            Mode::View if self.data.plain => {
                let mut h = vec![("A", "Play"), ("B", "Back")];
                if self.info.as_ref().is_some_and(|i| i.scrollable()) {
                    h.push(("L1 R1", "Scroll"));
                }
                h
            }
            Mode::View if self.info.is_some() => {
                let start = if self.data.port.is_some() { crate::perf_fan_page::title() } else { "This game" };
                let a = if self.info.as_ref().is_some_and(|i| i.link.is_some()) { "Open" } else { "Play" };
                // SELECT Details among the four: the info page has no More, so it is the one way to stickers, versions,
                // screenshots, the manual, Hide and Delete (since 0.9); X Note and Y Status where the bar has room (and in a TV
                // remote's sheet).
                let mut h = vec![("A", a), ("B", "Back"), ("SELECT", "Details"), ("Y", "Status"), ("X", "Note"), ("START", start)];
                if self.data.app_game {
                    h.retain(|(k, _)| *k != "START");
                }
                if self.data.surprise.is_some() {
                    h.retain(|(k, _)| *k != "START");
                    h.insert(2, ("RIGHT", "Another"));
                }
                if self.info.as_ref().is_some_and(|i| i.scrollable()) {
                    h.push(("L1 R1", "Scroll"));
                }
                h
            }
            Mode::View => {
                let a = if self.focus.is_some() { "Open" } else { "Play" };
                // START: "This game" (picture, performance, controls, "Runs on"); a port has one emulator, so its performance and fan instead.
                let start = if self.data.port.is_some() { "Performance & fan" } else { "This game" };
                // SELECT: the way back to the box (Shelf, Cabinet) or the info page (Split, Easy), among the four. The page
                // is kept for every card once chosen (`App::game_box`), so it says how to go back (before 0.9, on the RG Rotate:
                // the bar never named SELECT here and the box seemed gone for good).
                let back = if self.info_look { "Info" } else { "Box" };
                let mut h = vec![("A", a), ("B", "Back"), ("SELECT", back), ("Y", "Status"), ("X", "Note"), ("START", start)];
                if self.data.app_game {
                    h.retain(|(k, _)| *k != "START");
                }
                if self.data.surprise.is_some() {
                    // A card of Just Play: another pick is the first thing after Play and Back; the emulator waits.
                    h.retain(|(k, _)| *k != "START");
                    h.insert(2, ("RIGHT", "Another"));
                }
                if self.scrollable() {
                    h.push(("L1 R1", "Scroll"));
                }
                h
            }
            Mode::Status { sel: RATING_ROW, .. } => vec![("< >", "Stars"), ("A", "Set"), ("B", "Cancel")],
            Mode::Status { .. } => vec![("A", "Set"), ("B", "Cancel")],
            Mode::Note(_) => vec![("A", "Type"), ("B", "Delete"), ("X", "Shift"), ("Y", "Symbols"), ("START", "Save")],
            Mode::Choose { .. } => vec![("A", "This one"), ("B", "Cancel")],
            Mode::Delete(DeleteSheet { busy: true, .. }) => Vec::new(),
            Mode::Delete(DeleteSheet { armed: true, .. }) => vec![("A", "Delete now"), ("B", "Keep it")],
            Mode::Delete(DeleteSheet { sel: 0, .. }) => vec![("A", "Change"), ("B", "Cancel")],
            Mode::Delete(DeleteSheet { info: Some(Ok(_)), .. }) => vec![("A", "Delete"), ("B", "Cancel")],
            Mode::Delete(_) => vec![("B", "Cancel")],
            Mode::More { .. } => vec![("A", "Choose"), ("B", "Back")],
            Mode::Patch { .. } => vec![("A", "Use"), ("B", "Cancel")],
        }
    }

    /// Paints the card; `cover` is the box art fitted into [`cover_box`], `corner` the status corner at the top right.
    pub fn paint(&mut self, c: &mut Canvas, text: &mut Text, cover: Option<&std::rc::Rc<Image>>, corner: Option<&crate::status_corner::Corner>) {
        if let Mode::Note(kb) = &self.mode {
            c.clear(pal().void);
            let title = text.fit(Face::Title, 50, &format!("Note for {}", self.data.title), c.w - 2 * MARGIN);
            text.draw(c, Face::Title, 50, MARGIN, 110, pal().chalk, &title);
            crate::setup::paint_keyboard_with(c, text, kb, "Save");
            let left = NOTE_MAX.saturating_sub(kb.text.chars().count());
            text.draw_right(c, Face::Body, 28, c.w - MARGIN, 272, pal().dust, &format!("{left} left"));
            self.paint_hints(c, text);
            return;
        }
        if self.info.is_some() {
            return self.paint_info(c, text, cover, None, corner);
        }
        c.clear(pal().void);
        let left = corner.map_or(c.w - MARGIN, |k| k.paint(c, text, c.w - MARGIN, 72, pal().dust));
        let system = text.fit(Face::Body, 28, &self.data.system, crate::status_corner::room_left_of(left, c.w - MARGIN) - MARGIN);
        text.draw(c, Face::Body, 28, MARGIN, 72, pal().dust, &system);
        self.paint_label(c, text, cover.map(std::rc::Rc::as_ref));
        // The body scrolls inside its own strip of the screen; whatever falls outside is cut off there. On a screen
        // too short for the label and the hints (640x480: 440 px top, 380 px bottom) the strip is empty rather than
        // upside down; the card's top still paints, the body simply has no room.
        let top = body_top(c.h).clamp(0, c.h);
        let bottom = (c.h - body_bottom_gap(c.h)).clamp(top, c.h);
        BODY_SEEN.set((top, bottom));
        self.view_top = top;
        let view_h = bottom - top;
        let w = c.w;
        {
            let mut body = c.rows(top, bottom);
            let painted_at = self.scroll;
            let mut height = self.paint_body(&mut body, text, -self.scroll);
            // A card whose end would stop the view inside the pictures' row (`scroll_by`) ends past them instead: the
            // view's top can then always stand on the first row under them.
            if let Some((top, h)) = self.pictures_at.get().filter(|&(_, h)| h <= view_h) {
                if (top + 1..top + h).contains(&(height - view_h)) {
                    height = top + h + view_h;
                }
            }
            self.view_h = view_h;
            self.max_scroll = (height - view_h).max(0);
            self.scroll = self.scroll.min(self.max_scroll);
            // A new size (text size, a rotated screen) may leave the view's top inside the pictures: up to their top.
            if let Some((top, h)) = self.pictures_at.get().filter(|&(_, h)| h <= view_h) {
                if self.scroll > top && self.scroll < top + h {
                    self.scroll = top;
                }
            }
            // Moved by the new size: this frame already shows where the view stands (rare: a size change).
            if self.scroll != painted_at {
                body.clear(pal().void);
                self.paint_body(&mut body, text, -self.scroll);
            }
            // Text running under an edge fades out there instead of being cut off mid-line.
            const FADE: usize = 36;
            let mut down = [0u8; FADE];
            for (k, d) in down.iter_mut().enumerate() {
                *d = (255 - k * 255 / FADE) as u8;
            }
            if self.scroll > 0 && !self.top_on_a_row() {
                body.shade_rows(0, 0, w, pal().void, &down);
            }
            if self.scroll < self.max_scroll {
                let mut up = down;
                up.reverse();
                body.shade_rows(0, view_h - FADE as i32, w, pal().void, &up);
            }
        }
        if self.max_scroll > 0 && view_h > 0 {
            // A thin bar on the right: where in the page the view is.
            let total = view_h + self.max_scroll;
            let bar_h = (view_h * view_h / total).max(40);
            let bar_y = top + (view_h - bar_h) * self.scroll / self.max_scroll.max(1);
            c.rect(c.w - 28, top, 4, view_h, pal().spine);
            c.rect(c.w - 28, bar_y, 4, bar_h, pal().dust);
        }
        self.paint_hints(c, text);
        match &self.mode {
            Mode::Status { sel, stars } => self.paint_picker(c, text, *sel, *stars),
            Mode::Choose { sel, rows } => self.paint_chooser(c, text, *sel, rows),
            Mode::Delete(d) => self.paint_delete(c, text, d),
            Mode::More { sel, rows } => self.paint_more(c, text, *sel, rows),
            Mode::Patch { sel, rows } => self.paint_patch_picker(c, text, *sel, rows),
            _ => {}
        }
    }

    /// Paints the card as the info page (`game_info`): the status corner on the top line, the page, the hints and
    /// whatever is open over it.
    pub fn paint_info(&mut self, c: &mut Canvas, text: &mut Text, cover: Option<&std::rc::Rc<Image>>, console: Option<&crate::system_art::Sprite>, corner: Option<&crate::status_corner::Corner>) {
        if matches!(self.mode, Mode::Note(_)) {
            return self.paint(c, text, cover, corner);
        }
        c.clear(pal().void);
        if let Some(k) = corner {
            k.paint(c, text, c.w - MARGIN, crate::game_box::top_line(c.h), pal().dust);
        }
        // No Curator rows on this page: none to tap.
        self.row_at.borrow_mut().clear();
        if let Some(info) = self.info.as_mut() {
            info.paint(c, text, &self.data, cover, console);
        }
        self.paint_hints(c, text);
        match &self.mode {
            Mode::Status { sel, stars } => self.paint_picker(c, text, *sel, *stars),
            Mode::Choose { sel, rows } => self.paint_chooser(c, text, *sel, rows),
            Mode::Delete(d) => self.paint_delete(c, text, d),
            Mode::More { sel, rows } => self.paint_more(c, text, *sel, rows),
            Mode::Patch { sel, rows } => self.paint_patch_picker(c, text, *sel, rows),
            _ => {}
        }
    }

    /// Paints the card as the game's box (`game_box`): the top line, the box, the hints and whatever is open over it.
    pub fn paint_box(&mut self, c: &mut Canvas, text: &mut Text, inputs: &crate::game_box::Inputs, corner: Option<&crate::status_corner::Corner>) {
        if matches!(self.mode, Mode::Note(_)) || self.boxed.is_none() {
            return self.paint(c, text, None, corner);
        }
        c.clear(pal().void);
        let top_y = crate::game_box::top_line(c.h);
        let left = corner.map_or(c.w - MARGIN, |k| k.paint(c, text, c.w - MARGIN, top_y, pal().dust));
        let system = if text.translating() { crate::i18n::tr_system(&self.data.system) } else { self.data.system.clone() };
        let line = format!("{system} · {}", self.data.title);
        text.literal(|text| {
            let line = text.fit(Face::Body, 28, &line, crate::status_corner::room_left_of(left, c.w - MARGIN) - MARGIN);
            text.draw(c, Face::Body, 28, MARGIN, top_y, pal().dust, &line);
        });
        if let Some(bx) = self.boxed.as_mut() {
            bx.paint(c, text, &self.data, &self.pictures, inputs);
            if !bx.back {
                if let Some(why) = &self.data.broken {
                    // The unopened front has no text body: put the problem on a label over its upper edge. The
                    // back carries the same explanation in its scrollable body (`game_box::paint_back_body`).
                    let (top, _, side) = crate::game_box::room(c.w, c.h);
                    let (x, y, w) = (side, top + 12, c.w - 2 * side);
                    let step = type_scale::line(28, 8);
                    let h = 40 + (1 + text.wrap(Face::Body, 28, why, w - 48).len() as i32) * step;
                    crate::text::boxes::painted_over(c, (x, y, w, h));
                    crate::retro::pill(c, x, y, w, h, 12, pal().void);
                    c.rect(x, y + 12, 4, h - 24, pal().alert);
                    paint_problem(c, text, why, (x + 24, y + 20 + type_scale::px(28) as i32, w - 48));
                }
            }
        }
        self.paint_hints(c, text);
        match &self.mode {
            Mode::Status { sel, stars } => self.paint_picker(c, text, *sel, *stars),
            Mode::Choose { sel, rows } => self.paint_chooser(c, text, *sel, rows),
            Mode::Delete(d) => self.paint_delete(c, text, d),
            Mode::More { sel, rows } => self.paint_more(c, text, *sel, rows),
            Mode::Patch { sel, rows } => self.paint_patch_picker(c, text, *sel, rows),
            _ => {}
        }
    }

    fn paint_label(&self, c: &mut Canvas, text: &mut Text, cover: Option<&Image>) {
        let d = &self.data;
        let (x, y, w, label) = (MARGIN, LABEL_TOP, c.w - 2 * MARGIN, label_h(c.h));
        c.rect(x, y, w, label, pal().label);
        lift_shadow(c, x, y + label, w, pal().t);
        c.rect(x, y, STRIPE, label, d.stripe);
        let mut text_w = w - STRIPE - 2 * 36;
        if let Some(img) = cover {
            // Fitted for the 300 lines of `cover_box`; on a lower label it shrinks to the label's room, in proportion.
            let (iw, ih) = (img.w as i32, img.h as i32);
            let room = label - 24;
            let (cw, ch) = if ih > room && ih > 0 { (iw * room / ih, room) } else { (iw, ih) };
            let (cx, cy) = (x + w - 12 - cw, y + (label - ch) / 2);
            c.blit_scaled(img, cx, cy, cw, ch);
            if d.fan_edition {
                crate::fan_edition::on_card_cover(c, text, (cx, cy, cw, ch));
            }
            text_w -= cw + 12;
        } else if d.fan_edition {
            let (pw, _) = crate::fan_edition::badge_pill_size(text, text_w / 2);
            crate::fan_edition::paint_badge_pill(c, text, x + w - 24 - pw, y + 20, pw);
            text_w -= pw + 24;
        }
        let tx = x + STRIPE + 36;
        // Keep the paper label's cover, metadata and foot fixed while the same main/subtitle
        // rule used on the shelf fits up to three lines into the existing heading band.
        let (size, base, old_lines) = text.literal(|text| if text.width(Face::Title, 67, &d.title) <= text_w {
            (67, y + 104, 1)
        } else {
            (50, y + 80, text.wrap(Face::Title, 50, &d.title, text_w).len().clamp(1, 2))
        });
        let (title_top, room, meta_y, foot) = label_bands(y, label, size, base, old_lines);
        let lines = crate::title_block::name_layout_in(text, Face::Title, size, &d.title, text_w, room);
        let first = title_top + type_scale::px(lines.first().map_or(size, |l| l.px)) as i32;
        crate::title_block::paint(text, c, Face::Title, &lines, tx, first, pal().ink, pal().label_dust, false);
        let system = if text.translating() { crate::i18n::tr_system(&d.system) } else { d.system.clone() };
        let mut meta = vec![system];
        meta.extend(d.year.map(|y| y.to_string()));
        // Console name and year are data, except pocket-ui's own wording ("(experimental)",
        // player counts). Translate those parts before fitting the caption as literal text.
        meta.extend(d.players.as_ref().map(|players| if text.translating() { crate::i18n::tr(players) } else { players.clone() }));
        text.literal(|text| {
            let meta = text.fit(Face::Body, 28, &meta.join(" · "), text_w);
            text.draw(c, Face::Body, 28, tx, meta_y, pal().label_dust, &meta);
        });
        // The player's own line at the foot of the label: status mark, status, time.
        let mut fx = tx;
        if d.status != Status::NotStarted {
            paint_mark(c, fx + 10, foot - 10, d.status, pal().ink);
            fx += 32;
        }
        fx += text.draw(c, Face::Body, 28, fx, foot, pal().ink, d.status.label());
        let time = match d.played {
            Some((last, secs)) => format!("{} played, last {}", crate::recents::duration(secs), crate::recents::ago(last)),
            None => if d.was_played() { d.not_played() } else { "Not played yet" }.to_string(),
        };
        let time = text.fit(Face::Body, 28, &time, tx + text_w - fx - 40);
        text.draw(c, Face::Body, 28, fx + 40, foot, pal().label_dust, &time);
    }

    /// The scrolling part, drawn at `y0` (negative when scrolled); returns its full height.
    fn paint_body(&self, c: &mut Canvas, text: &mut Text, y0: i32) -> i32 {
        let d = &self.data;
        let full_w = c.w - 2 * MARGIN;
        // The player's column starts 610 px in; on a screen as narrow as the Brick's 1024 the facts keep 450 and "Played" and
        // the five stars get the room (they were cut at the edge, "3 h 00…").
        let (lx, rx) = (MARGIN, MARGIN + if c.w < 1100 { 450 } else { 610 });
        let (lw, rw) = (rx - lx - 50, c.w - MARGIN - rx);
        // Label columns as wide as their labels need at the text size in use.
        let key_w = type_scale::wide(170, 28);
        // Just Play's card: why this game, one line across both columns above them.
        let mut top = y0;
        if let Some(why) = &d.surprise {
            let lead = "Just Play";
            let lw0 = text.draw(c, Face::Body, 28, MARGIN, y0 + 34, pal().dust, lead);
            // Two lines at most: German and Large text don't fit the reason on one.
            let lines = text.wrap(Face::Body, 28, why, full_w - lw0 - 24);
            for (i, line) in lines.iter().take(2).enumerate() {
                let line = if i == 1 && lines.len() > 2 { text.fit(Face::Body, 28, &format!("{line} {}", lines[2..].join(" ")), full_w - lw0 - 24) } else { line.clone() };
                text.draw(c, Face::Body, 28, MARGIN + lw0 + 24, y0 + 34 + i as i32 * tight(), pal().amber, &line);
            }
            top += surprise_h() + (lines.len().min(2) as i32 - 1).max(0) * tight();
        }
        // Left column: the facts.
        let mut ly = heading_baseline(top);
        text.draw(c, Face::Title, 37, lx, ly, pal().dust, "About the game");
        ly += row();
        // Facts the offline list gave, or only the starter pack's author and licence (`app_card`).
        if d.matched || !d.facts.is_empty() {
            let mut rows = d.facts.clone();
            if let Some(s) = &d.scores {
                rows.push(("Reviews", s.clone()));
            }
            if let Some(l) = &d.listed_as {
                rows.push(("Listed as", l.clone()));
            }
            // A face wider than Barlow (Settings → Look → Style) or a longer German label: the column holds the widest one.
            let key_w = rows.iter().map(|(k, _)| text.width(Face::Body, 28, k)).max().map_or(key_w, |w| key_w.max(w + text.width(Face::Body, 28, "  ")));
            for (k, v) in rows {
                text.draw(c, Face::Body, 28, lx, ly, pal().dust, k);
                let name = ["Listed as", "Developer", "Publisher", "Series"].contains(&k);
                // A word wider than the column (Large text on the Brick's 450-px column: "Metroidvania") goes a size
                // smaller rather than breaking in the middle.
                let px = value_px(text, &v, lw - key_w);
                let lines = if name { text.wrap_name(Face::Body, px, &v, lw - key_w) } else { text.wrap(Face::Body, px, &v, lw - key_w) };
                for (i, line) in lines.iter().take(2).enumerate() {
                    if name { text.draw_name(c, Face::Body, px, lx + key_w, ly + i as i32 * tight(), pal().chalk, line); }
                    else { text.draw(c, Face::Body, px, lx + key_w, ly + i as i32 * tight(), pal().chalk, line); }
                    if i == 1 {
                        ly += tight();
                    }
                }
                ly += row();
            }
        } else {
            for line in text.wrap(Face::Body, 28, "Not in the offline game list, so there are no facts to show.", lw) {
                text.draw(c, Face::Body, 28, lx, ly, pal().dust, &line);
                ly += tight();
            }
        }
        // Right column: the player's game.
        let mut ry = heading_baseline(top);
        text.draw(c, Face::Title, 37, rx, ry, pal().dust, "Your game");
        ry += row();
        // Where the player is, from the game's own save (`case_knows`), as on the box's back.
        if let Some(progress) = &d.progress {
            let lines = crate::case_knows_read::lines(text, Face::Body, 28, progress, rw);
            for l in &lines {
                text.draw_name(c, Face::Body, 28, rx, ry, pal().chalk, l);
                ry += tight();
            }
            let k = crate::case_knows_art::scale();
            let top = ry - tight() + type_scale::base(10, 28) + 6 * k;
            let h = crate::case_knows_art::paint_strip(c, d.case_art.as_deref(), d.case_meter, (rx, top, rw), k, (pal().chalk, pal().dust, pal().void));
            if h > 0 {
                ry = top + h + tight() + 2 * k;
            }
            ry += row() - tight();
        }
        // The labels' column holds the widest label in use (a face wider than Barlow, a German label), as the left one.
        let rkey = ["Status", "Rating", "Controls", "Played", "Last", "Battery", "Save slots", "Continue", "Note"]
            .iter()
            .map(|k| text.width(Face::Body, 28, k) + 24)
            .fold(type_scale::wide(150, 28), i32::max)
            .min(rw * 3 / 5);
        text.draw(c, Face::Body, 28, rx, ry, pal().dust, "Status");
        let (spx, status) = text.fit_sizes(Face::Body, &[28, 24], d.status.label(), rw - rkey);
        text.draw(c, Face::Body, spx, rx + rkey, ry, pal().chalk, &status);
        ry += row();
        if let Some(s) = d.suggestion {
            let hint = text.fit(Face::Body, 28, &format!("{}? Press Y", s.label()), rw - rkey);
            text.draw(c, Face::Body, 28, rx + rkey, ry - 6, pal().amber, &hint);
            ry += row();
        }
        // A phone game: which buttons are its keys, seen before it starts (they are no console's).
        if let Some(keys) = d.keys {
            text.draw(c, Face::Body, 28, rx, ry, pal().dust, "Controls");
            let lines = text.wrap(Face::Body, 28, keys, rw - rkey);
            for (i, line) in lines.iter().enumerate() {
                text.draw(c, Face::Body, 28, rx + rkey, ry + i as i32 * tight(), pal().chalk, line);
            }
            ry += row() + (lines.len() as i32 - 1).max(0) * tight();
        }
        // The player's rating: five small stars, the given ones in the text colour; none yet says how to give one.
        text.draw(c, Face::Body, 28, rx, ry, pal().dust, "Rating");
        if d.rating == 0 {
            let (rpx, none) = text.fit_sizes(Face::Body, &[28, 24], crate::game_card_model::no_rating(), rw - rkey);
            text.draw(c, Face::Body, rpx, rx + rkey, ry, pal().dust, &none);
        } else {
            // As large as the text beside them: 13 px stars at Body 28, more with Settings → Text size.
            let r = type_scale::wide(13, 28);
            paint_stars(c, rx + rkey + r, ry - type_scale::mid(28), r, d.rating, pal().chalk, mix(pal().dust, pal().void, 150));
        }
        ry += row();
        let sessions = match d.sessions {
            0 => String::new(),
            1 => ", 1 session".to_string(),
            n => format!(", {n} sessions"),
        };
        let played = d
            .played
            .map_or(d.not_played().to_string(), |(_, secs)| format!("{}{sessions}", crate::recents::duration(secs)));
        text.draw(c, Face::Body, 28, rx, ry, pal().dust, "Played");
        let played = text.fit(Face::Body, 28, &played, rw - rkey);
        text.draw(c, Face::Body, 28, rx + rkey, ry, pal().chalk, &played);
        ry += row();
        if let Some((last, _)) = d.played {
            text.draw(c, Face::Body, 28, rx, ry, pal().dust, "Last");
            let (lpx, ago) = text.fit_sizes(Face::Body, &[28, 24], &crate::recents::ago(last), rw - rkey);
            text.draw(c, Face::Body, lpx, rx + rkey, ry, pal().chalk, &ago);
            ry += row();
        }
        if let Some(b) = &d.battery {
            text.draw(c, Face::Body, 28, rx, ry, pal().dust, "Battery");
            // Too long for one line: whose measurement it is ("(PS2 games)") goes on a second, quieter line under the rate.
            let (first, second) = match battery_split(b) {
                Some((time, rest)) if text.width(Face::Body, 28, b) > rw - rkey => (time, Some(rest)),
                _ => (b.as_str(), None),
            };
            let first = text.fit(Face::Body, 28, first, rw - rkey);
            text.draw(c, Face::Body, 28, rx + rkey, ry, pal().chalk, &first);
            ry += row();
            if let Some(rest) = second {
                let rest = text.fit(Face::Body, 28, rest, rw - rkey);
                text.draw(c, Face::Body, 28, rx + rkey, ry - 6, pal().dust, &rest);
                ry += row();
            }
        }
        // Pocket Sync: when a save of it last came from or went to another Pocket, and which, as one quiet line under the
        // times (no label of its own: its translations would widen every card's labels' column).
        if let Some(line) = &d.synced {
            let line = text.fit(Face::Body, 28, &format!("Pocket Sync · {line}"), rw - rkey);
            text.draw(c, Face::Body, 28, rx + rkey, ry - 6, pal().dust, &line);
            ry += row();
        }
        // Its save slots, as on the info page and the box's back (`game_info`, `game_box`): this full page is where X leads
        // from a system's list, and it showed no save row there (pocket, 2026-10-31).
        if let Some(saves) = &d.saves {
            let (value, filled) = saves.summary();
            text.draw(c, Face::Body, 28, rx, ry, pal().dust, "Save slots");
            let value = text.fit(Face::Body, 28, &value, rw - rkey);
            text.draw(c, Face::Body, 28, rx + rkey, ry, if filled { pal().chalk } else { pal().dust }, &value);
            ry += row();
        }
        // A waiting moment, as the shelf's open case and the pause menu's "Where I quit" know it: one quiet line under the
        // slots; a game without slots (RetroArch, a standalone emulator) gets it as a row of its own, in the same place.
        // Hardcore: no moment is continued; the card says what a start does instead, in the same place.
        if d.hardcore && d.continue_at.is_none() && d.saves.is_some() {
            let line = text.fit(Face::Body, 28, crate::achievements::hardcore::CARD_LINE, rw - rkey);
            text.draw(c, Face::Body, 28, rx + rkey, ry - 6, pal().dust, &line);
            ry += row();
        }
        if let Some(at) = d.continue_at {
            let ago = crate::recents::ago(at);
            if d.saves.is_some() {
                let line = text.fit(Face::Body, 28, &format!("Continue: {ago}"), rw - rkey);
                text.draw(c, Face::Body, 28, rx + rkey, ry - 6, pal().dust, &line);
            } else {
                text.draw(c, Face::Body, 28, rx, ry, pal().dust, "Continue");
                let line = text.fit(Face::Body, 28, &ago, rw - rkey);
                text.draw(c, Face::Body, 28, rx + rkey, ry, pal().chalk, &line);
            }
            ry += row();
        }
        if let Some((speed, hint)) = &d.port {
            text.draw(c, Face::Body, 28, rx, ry, pal().dust, "Speed");
            let speed = text.fit(Face::Body, 28, speed, rw - rkey);
            text.draw(c, Face::Body, 28, rx + rkey, ry, pal().chalk, &speed);
            ry += row();
            if *hint {
                // As the status suggestion: one calm line in amber, until the page has shown the offer once.
                let hint = text.fit(Face::Body, 28, "Busy core? Press START", rw - rkey);
                text.draw(c, Face::Body, 28, rx + rkey, ry - 6, pal().amber, &hint);
                ry += row();
            }
            if d.port_update {
                // Quiet: no colour of its own, and where to act on it.
                let note = text.fit(Face::Body, 28, "Update available, in Extras", rw - rkey);
                text.draw(c, Face::Body, 28, rx + rkey, ry - 6, pal().dust, &note);
                ry += row();
            }
        }
        // A file that can't be played: the reason, in the alert colour, before anything else about the game.
        if let Some(why) = &d.broken {
            text.draw(c, Face::Body, 28, rx, ry, pal().alert, "Problem");
            let lines = text.wrap(Face::Body, 28, why, rw - rkey);
            // The title can take the first three lines by itself at Large. This body scrolls: keep the cause and
            // the remedy, and include every line in its measured height so they can actually be reached.
            for (i, line) in lines.iter().enumerate() {
                text.draw(c, Face::Body, 28, rx + rkey, ry + i as i32 * tight(), pal().alert, line);
            }
            ry += row() + (lines.len() as i32 - 1).max(0) * tight();
        }
        // A translation or hack applied at the start: the player's copy is not the plain game (`softpatch`).
        if let Some(p) = &d.patch {
            text.draw(c, Face::Body, 28, rx, ry, pal().dust, "Patch");
            // A file name can be long: two lines, as the facts beside it, the second cut short if it has to be.
            let lines = text.wrap(Face::Body, 28, p, rw - rkey);
            for (i, line) in lines.iter().take(2).enumerate() {
                let line = if i == 1 { text.fit(Face::Body, 28, &lines[1..].join(" "), rw - rkey) } else { text.fit(Face::Body, 28, line, rw - rkey) };
                text.draw(c, Face::Body, 28, rx + rkey, ry + i as i32 * tight(), pal().chalk, &line);
            }
            ry += row() + (lines.len().min(2) as i32 - 1).max(0) * tight();
        }
        if let Some(a) = d.achievements.as_ref().filter(|_| !d.progress_achievements) {
            text.draw(c, Face::Body, 28, rx, ry, pal().dust, "Unlocked");
            let a = text.fit(Face::Body, 28, a, rw - rkey);
            text.draw(c, Face::Body, 28, rx + rkey, ry, pal().chalk, &a);
            ry += row();
        }
        text.draw(c, Face::Body, 28, rx, ry, pal().dust, "Note");
        if d.note.is_empty() {
            let (npx, none) = text.fit_sizes(Face::Body, &[28, 24], "None. Press X", rw - rkey);
            text.draw(c, Face::Body, npx, rx + rkey, ry, pal().dust, &none);
            ry += row();
        } else {
            for line in text.wrap(Face::Body, 28, &format!("“{}”", d.note), rw - rkey).iter().take(3) {
                text.draw(c, Face::Body, 28, rx + rkey, ry, pal().chalk, line);
                ry += tight();
            }
            ry += row() - tight();
        }
        let mut y = ly.max(ry) + 30;

        // The game running and its title screen, when the collection has them (Settings > Games > Box art & downloads).
        self.pictures_at.set(None);
        if !self.pictures.is_empty() {
            // From the facts' end: the gap and the labels' letters above `y` belong to the pictures' row.
            let start = y - 30;
            let bw = picture_box(c.w).0;
            let mut tallest = 0;
            for (i, p) in self.pictures.iter().enumerate() {
                let x = MARGIN + i as i32 * (bw + 24);
                text.draw(c, Face::Body, 28, x, y, pal().dust, p.label);
                match &p.image {
                    Some(img) => c.blit_scaled(img, x, y + 18, img.w as i32, img.h as i32),
                    None => c.rect(x, y + 18, p.size.0, p.size.1, pal().spine),
                }
                tallest = tallest.max(p.image.as_ref().map_or(p.size.1, |i| i.h as i32));
            }
            y += 18 + tallest + 30;
            self.pictures_at.set(Some((start - y0, y - start)));
        }

        // The card's rows: Echoes, Versions, Stickers, Screenshots …, and last "Delete from the card" and "Hide from the
        // shelf", each a spine with its one line; the focused one is the label. All above the description, so Down
        // finds Delete in a few presses (21.11.: under the description nobody found it).
        let mut at = vec![(0, 0); d.rows.len()];
        let mut curator_rows = false;
        for (i, row) in d.rows.iter().enumerate() {
            at[i] = (y - y0, spine_h());
            self.paint_row(c, text, y, row, self.focus == Some(i));
            y += spine_h() + 10;
            curator_rows = true;
        }
        if curator_rows {
            y += 30;
        }

        // About: the Wikipedia lead when there is one, else a sentence made of the facts.
        let about: Option<(String, Option<String>, u32)> = match &d.summary {
            Summary::Wikipedia { text: t, .. } | Summary::Gamelist(t) | Summary::Romm(t) | Summary::ScreenScraper(t) => Some((t.clone(), d.summary.note(), pal().chalk)),
            // This card is the second view (SELECT); a game with no article and no sentence has nothing to say here, the
            // info page and the box back say "No Wikipedia article for this game" (`Summary::note`).
            Summary::None => d.sentence.clone().map(|s| (s, None, pal().chalk)),
            _ => Some((d.sentence.clone().unwrap_or_default(), d.summary.note(), pal().chalk)),
        };
        if let Some((body, credit, color)) = about {
            // A heading in Title 37 like the console page's; the room for its taller capitals is taken from under it,
            // so the card is as long as with the small headings before.
            y += 8;
            text.draw(c, Face::Title, 37, MARGIN, y, pal().dust, "Description");
            y += row() - 8;
            for line in text.wrap(Face::Body, 28, &body, full_w - 20) {
                text.draw(c, Face::Body, 28, MARGIN, y, color, &line);
                y += line_step();
            }
            if let Some(credit) = credit {
                let credit = text.fit(Face::Body, 21, &credit, full_w);
                text.draw(c, Face::Body, 21, MARGIN, y + 4, pal().dust, &credit);
                y += line_step();
            }
            y += 30;
        }

        // The rest of the player's library by the same developer, and in the same series.
        for (heading, games) in [
            d.more_by.as_ref().map(|(dev, g)| (format!("More by {dev}"), g)),
            d.series.as_ref().map(|(s, g)| (format!("Other games in {s}"), g)),
        ]
        .into_iter()
        .flatten()
        {
            let (heading_px, heading) = text.fit_sizes(Face::Title, &[37, 28], &format!("{heading}, in your library"), full_w);
            y += 12;
            text.draw(c, Face::Title, heading_px, MARGIN, y, pal().dust, &heading);
            y += 22;
            for g in games {
                c.rect(MARGIN, y, full_w, spine_h(), pal().spine);
                c.rect(MARGIN, y, STRIPE, spine_h(), g.stripe);
                let side = match g.year {
                    Some(year) => format!("{} · {year}", g.system),
                    None => g.system.clone(),
                };
                let side_w = text.literal(|text| {
                    let width = text.width(Face::Body, 28, &side);
                    text.draw_right(c, Face::Body, 28, MARGIN + full_w - 28, y + spine_h() / 2 + type_scale::base(10, 28), pal().dust, &side);
                    width
                });
                let name = text.fit_name(Face::Title, 37, &g.name, full_w - STRIPE - 56 - side_w - 32);
                text.draw_name(c, Face::Title, 37, MARGIN + STRIPE + 28, y + spine_h() / 2 + type_scale::base(13, 37), pal().chalk, &name);
                y += spine_h() + 10;
            }
            y += 22;
        }
        let credit = match (d.matched, d.from_gamelist) {
            (true, true) => Some("Facts: Wikidata, CC0, and your EmulationStation gamelist"),
            (true, false) => Some("Facts: Wikidata, CC0"),
            (false, true) => Some("Facts: your EmulationStation gamelist"),
            (false, false) => None,
        };
        // ScreenScraper's facts name their source and licence in a line of their own (`screenscraper_facts`).
        for credit in credit.into_iter().chain(d.from_screenscraper.then_some(crate::game_card_model::SCREENSCRAPER_CREDIT)) {
            let credit = text.fit(Face::Body, 21, credit, full_w);
            text.draw(c, Face::Body, 21, MARGIN, y, pal().dust, &credit);
            y += line_step();
        }
        *self.row_at.borrow_mut() = at;
        y - y0
    }

    /// A row of the card (Curator's, "Delete from the card"): a spine with its title and one line; the focused one is the label.
    fn paint_row(&self, c: &mut Canvas, text: &mut Text, y: i32, row: &CuratorRow, focused: bool) {
        let d = &self.data;
        let (full_w, h) = (c.w - 2 * MARGIN, spine_h());
        c.rect(MARGIN, y, full_w, h, if focused { pal().label } else { pal().spine });
        if focused {
            lift_shadow(c, MARGIN, y + h, full_w, pal().t);
        }
        probe_row(c, (MARGIN, y, full_w, h), focused);
        c.rect(MARGIN, y, STRIPE, h, if focused { d.stripe } else { mix(d.stripe, pal().spine, 150) });
        let (fg, dim) = if focused { (pal().ink, pal().label_dust) } else { (pal().chalk, pal().dust) };
        let title_w = text.draw(c, Face::Title, 37, MARGIN + STRIPE + 28, y + h / 2 + type_scale::base(13, 37), fg, &row.title);
        let lx = MARGIN + STRIPE + 28 + title_w.max(170) + 28;
        let (mut lx, end, base) = (lx, MARGIN + full_w - 28, y + h / 2 + type_scale::base(10, 28));
        // "Echoes" alone said nothing to a first-time player (RG Rotate 04.12.): its line says what the games are
        // first, translated on its own; the games' names follow as the line has them.
        if matches!(row.kind, RowKind::Echoes) {
            let more = text.fit(Face::Body, 28, ECHOES_SUBTITLE, end - lx);
            lx += text.draw(c, Face::Body, 28, lx, base, dim, &more) + text.width(Face::Body, 28, " ");
        }
        let line = text.fit(Face::Body, 28, &row.line, end - lx);
        text.draw(c, Face::Body, 28, lx, base, dim, &line);
    }

    /// "Delete from the card?": what goes and what it frees, saves and states kept or not, then Delete (twice).
    fn paint_delete(&self, c: &mut Canvas, text: &mut Text, d: &DeleteSheet) {
        c.shade_rect(0, 0, c.w, c.h, pal().void, 225);
        let (w, row, gap) = (type_scale::wide(900, 28).min(c.w - 2 * MARGIN - 96), type_scale::row(80, 37), 10);
        let step = type_scale::line(28, 12);
        let x = (c.w - w) / 2;
        let mut say: Vec<(String, u32)> = Vec::new();
        match &d.info {
            None => say.push(("Working out what it takes…".into(), pal().chalk)),
            Some(Err(why)) => say.push((why.clone(), pal().alert)),
            Some(Ok(i)) => {
                say.push((i.freed_summary(d.with_saves), pal().chalk));
                let more = i.files.saturating_sub(i.names.len());
                let names = if more > 0 { format!("{} and {more} more", i.names.join(", ")) } else { i.names.join(", ") };
                say.push((names, pal().dust));
                if d.with_saves && d.synced {
                    say.push(("Sync shares saves and states: they are deleted from your other devices too.".into(), pal().alert));
                }
            }
        }
        // A line too long for the sheet (German, Large text) goes on over a second one, never cut.
        let say: Vec<(String, u32)> = say.into_iter().flat_map(|(line, color)| text.wrap(Face::Body, 28, &line, w).into_iter().take(2).map(move |l| (l, color))).collect();
        // The two rows only once there is something to delete; until then (or when it can't be) only the words.
        let ready = matches!(d.info, Some(Ok(_)));
        let (lines, rows) = (say.len() as i32, if ready { 2 } else { 0 });
        let total = lines * step + if ready { 24 + rows * (row + gap) - gap } else { 0 };
        let top = (crate::kit::content_bottom(c.h) - total) / 2 + 50;
        sheet(c, x - 48, top - 110, w + 96, total + 158);
        let head = text.fit(Face::Title, 50, &format!("Delete {}?", self.data.title), w);
        text.draw(c, Face::Title, 50, x, top - 32, pal().chalk, &head);
        for (k, (line, color)) in say.iter().enumerate() {
            let line = text.fit(Face::Body, 28, line, w);
            text.draw(c, Face::Body, 28, x, top + 20 + type_scale::grow(28) + k as i32 * step, *color, &line);
        }
        if !ready {
            c.rect(0, crate::kit::content_bottom(c.h), c.w, c.h - crate::kit::content_bottom(c.h), pal().void);
            self.paint_hints(c, text);
            return;
        }
        let y0 = top + lines * step + 24;
        let saves = match &d.info {
            Some(Ok(i)) if i.kept_files == 0 => "None found".to_string(),
            Some(Ok(i)) if d.with_saves => format!("‹ Delete too, {} ›", crate::storage::size(i.kept_bytes)),
            Some(Ok(i)) => format!("‹ Keep, {} ›", crate::storage::size(i.kept_bytes)),
            _ => String::new(),
        };
        let delete = match &d.info {
            Some(Ok(i)) => format!("Delete {}", crate::storage::size(i.game_bytes + if d.with_saves { i.kept_bytes } else { 0 })),
            _ => "Delete".to_string(),
        };
        for (k, (name, value)) in [("Saves and states", saves), (delete.as_str(), String::new())].iter().enumerate() {
            let y = y0 + k as i32 * (row + gap);
            let selected = d.sel == k;
            let armed = selected && d.armed && k == 1;
            let (bg, fg, dim) = if armed {
                (pal().alert, pal().on_alert, pal().on_alert)
            } else if selected {
                (pal().label, pal().ink, pal().label_dust)
            } else {
                (pal().spine, pal().chalk, pal().dust)
            };
            c.rect(x, y, w, row, bg);
            // The navigation explorer's marks: "Saves and states" is a row to move to only while there are saves to keep
            // (Up and Left/Right do nothing on "None found"); Delete always is.
            if k == 1 || matches!(&d.info, Some(Ok(i)) if i.kept_files > 0) {
                probe_row(c, (x, y, w, row), selected);
            }
            if !armed {
                c.rect(x, y, STRIPE, row, if selected { self.data.stripe } else { mix(self.data.stripe, pal().spine, 150) });
            }
            let name = if armed { "Press A again to delete. B keeps it." } else if d.busy && k == 1 { "Deleting…" } else { name };
            let (face, size, below) = if armed { (Face::Body, 28, type_scale::base(10, 28)) } else { (Face::Title, 37, type_scale::base(13, 37)) };
            let value_w = if value.is_empty() { 0 } else { text.width(Face::Body, 28, value) + 32 };
            let name = text.fit(face, size, name, w - STRIPE - 56 - value_w);
            text.draw(c, face, size, x + STRIPE + 28, y + row / 2 + below, fg, &name);
            if !value.is_empty() {
                text.draw_right(c, Face::Body, 28, x + w - 28, y + row / 2 + type_scale::base(10, 28), dim, value);
            }
        }
        c.rect(0, crate::kit::content_bottom(c.h), c.w, c.h - crate::kit::content_bottom(c.h), pal().void);
        self.paint_hints(c, text);
    }

    /// The status choices over the dimmed card, as a short shelf.
    fn paint_picker(&self, c: &mut Canvas, text: &mut Text, sel: usize, stars: u8) {
        c.shade_rect(0, 0, c.w, c.h, pal().void, 225);
        let (w, mut row, mut gap) = (type_scale::wide(620, 37), type_scale::row(72, 37), 8);
        let x = (c.w - w) / 2;
        // The five statuses, the rating a little apart, then quieter, "Wrong game? Choose another" and "Wrong pictures?
        // Look up again".
        let (mut extra_gap, mut extra_h) = (18, type_scale::row(60, 28));
        let quiet = if self.data.look_up { 2 } else { 1 };
        let rows_h = |row: i32, extra_h: i32, gap: i32, extra_gap: i32| (Status::ALL.len() as i32 + 1) * (row + gap) - gap + 2 * extra_gap + quiet * extra_h;
        let mut total = rows_h(row, extra_h, gap, extra_gap);
        // On a short screen (1024x768 in Large text) the rows give up height, down to what their type needs,
        // so the heading stays on the picture: room above the first row for it, and the hint bar below.
        let room = crate::kit::content_bottom(c.h) - HEADING_ROOM;
        if total > room {
            let fixed = rows_h(0, 0, gap, extra_gap);
            let (min_row, min_extra) = (type_scale::px(37) as i32 + 14, type_scale::px(28) as i32 + 14);
            let k = (room - fixed) as f32 / (total - fixed) as f32;
            (row, extra_h) = (((row as f32 * k) as i32).max(min_row), ((extra_h as f32 * k) as i32).max(min_extra));
            total = rows_h(row, extra_h, gap, extra_gap);
        }
        // Still too tall (1280x720 in Large text: "Wrong pictures? Look up again" ran under the hint bar, in every
        // language): closer rows and gaps, down to what their type needs.
        if total > room {
            (gap, extra_gap) = (3, 8);
            let fixed = rows_h(0, 0, gap, extra_gap);
            let (min_row, min_extra) = (type_scale::px(37) as i32 + 8, type_scale::px(28) as i32 + 8);
            let k = ((room - fixed) as f32 / (rows_h(row, extra_h, gap, extra_gap) - fixed) as f32).min(1.0);
            (row, extra_h) = (((row as f32 * k) as i32).max(min_row), ((extra_h as f32 * k) as i32).max(min_extra));
            total = rows_h(row, extra_h, gap, extra_gap);
        }
        let top = ((crate::kit::content_bottom(c.h) - total) / 2 + 60).max(HEADING_ROOM);
        // A black sheet under the heading and the rows, so nothing of the card runs through them.
        sheet(c, x - 48, top - 120, w + 96, total + 168);
        text.draw(c, Face::Title, 50, x, top - 36, pal().chalk, "Status and rating");
        for (i, s) in Status::ALL.iter().enumerate() {
            let y = top + i as i32 * (row + gap);
            let selected = i == sel;
            crate::kit::shelf_row(c, x, y, w, row, selected);
            c.rect(x, y, STRIPE, row, if selected { self.data.stripe } else { mix(self.data.stripe, pal().spine, 150) });
            let fg = if selected { pal().ink } else { pal().chalk };
            paint_mark(c, x + STRIPE + 40, y + row / 2, *s, fg);
            text.draw(c, Face::Title, 37, x + STRIPE + 76, y + row / 2 + type_scale::base(13, 37), fg, s.label());
            let note = if self.data.suggestion == Some(*s) {
                "suggested"
            } else if self.data.status == *s {
                "now"
            } else {
                ""
            };
            if !note.is_empty() {
                text.draw_right(c, Face::Body, 28, x + w - 28, y + row / 2 + type_scale::base(10, 28), if selected { pal().label_dust } else { pal().dust }, note);
            }
        }
        // The rating: a spine like the statuses, its stars at the right end; left and right change them.
        let y = top + Status::ALL.len() as i32 * (row + gap) - gap + extra_gap;
        let selected = sel == RATING_ROW;
        crate::kit::shelf_row(c, x, y, w, row, selected);
        c.rect(x, y, STRIPE, row, if selected { self.data.stripe } else { mix(self.data.stripe, pal().spine, 150) });
        let (fg, dim, back) = if selected { (pal().ink, pal().label_dust, pal().label) } else { (pal().chalk, pal().dust, pal().spine) };
        // A star where the statuses have their marks.
        crate::switcher::star(c, x + STRIPE + 40, y + row / 2, type_scale::wide(12, 37), fg);
        let label_end = x + STRIPE + 76 + text.draw(c, Face::Title, 37, x + STRIPE + 76, y + row / 2 + type_scale::base(13, 37), fg, "My rating");
        let star_r = type_scale::wide(14, 37);
        let stars_x = x + w - 28 - (RATING_MAX as i32 * 2 * star_r + (RATING_MAX as i32 - 1) * 8) + star_r;
        paint_stars(c, stars_x, y + row / 2, star_r, stars, fg, mix(dim, back, 110));
        // No stars yet: said in words before them, where the words fit beside the name (in German they don't; the dim
        // stars and the hint bar's "Stars" say it there).
        let none_end = stars_x - star_r - 20;
        if stars == 0 && none_end - text.width(Face::Body, 28, "Not rated") > label_end + 24 {
            text.draw_right(c, Face::Body, 28, none_end, y + row / 2 + type_scale::base(10, 28), dim, "Not rated");
        }
        let y = y + row + extra_gap;
        let selected = sel == CHOOSE_ROW;
        if selected {
            c.rect(x, y, w, extra_h, pal().label);
        }
        // Painted by hand: the navigation explorer's marks (`nav_probe`), as `kit::shelf_row` sets them for the rows above.
        probe_row(c, (x, y, w, extra_h), selected);
        let fg = if selected { pal().ink } else { pal().dust };
        text.draw(c, Face::Body, 28, x + STRIPE + 64, y + extra_h / 2 + type_scale::base(10, 28), fg, "Wrong game? Choose another");
        if self.data.look_up {
            let y = y + extra_h;
            let selected = sel == LOOK_UP_ROW;
            if selected {
                c.rect(x, y, w, extra_h, pal().label);
            }
            probe_row(c, (x, y, w, extra_h), selected);
            let fg = if selected { pal().ink } else { pal().dust };
            text.draw(c, Face::Body, 28, x + STRIPE + 64, y + extra_h / 2 + type_scale::base(10, 28), fg, "Wrong pictures? Look up again");
        }
        c.rect(0, crate::kit::content_bottom(c.h), c.w, c.h - crate::kit::content_bottom(c.h), pal().void);
        self.paint_hints(c, text);
    }

    /// "Which game is this?": the closest entries of the system as a short shelf, then "None of these".
    /// The case's More sheet (X): the game's name over its rows, as the chooser, Delete in the alert colour.
    fn paint_more(&self, c: &mut Canvas, text: &mut Text, sel: usize, rows: &[MoreRow]) {
        c.shade_rect(0, 0, c.w, c.h, pal().void, 225);
        let (w, row, gap) = (type_scale::wide(640, 37).min(c.w - 2 * MARGIN - 96), type_scale::row(76, 37), 8);
        // Seven rows in Large text on a 768-line screen ran under the hint bar: the rows get lower until the sheet, its
        // title and its margin fit above it (never below the text's own height).
        let n = rows.len().max(1) as i32;
        let room = crate::kit::content_bottom(c.h) - 170;
        let row = if n * (row + gap) - gap > room { ((room + gap) / n - gap).max(type_scale::row(52, 37)) } else { row };
        let x = (c.w - w) / 2;
        let total = rows.len() as i32 * (row + gap) - gap;
        let top = ((crate::kit::content_bottom(c.h) - total) / 2 + 50).max(120);
        sheet(c, x - 48, top - 110, w + 96, total + 158);
        let title = text.fit_name(Face::Title, 50, &self.data.title, w);
        text.draw_name(c, Face::Title, 50, x, top - 32, pal().chalk, &title);
        for (i, r) in rows.iter().enumerate() {
            let y = top + i as i32 * (row + gap);
            let selected = i == sel;
            crate::kit::shelf_row(c, x, y, w, row, selected);
            let stripe = if *r == MoreRow::Delete { pal().alert } else { self.data.stripe };
            c.rect(x, y, STRIPE, row, if selected { stripe } else { mix(stripe, pal().spine, 150) });
            let fg = match (selected, *r == MoreRow::Delete) {
                (true, _) => pal().ink,
                (false, true) => pal().alert,
                (false, false) => pal().chalk,
            };
            let label = text.fit(Face::Title, 37, r.label(), w - STRIPE - 56);
            text.draw(c, Face::Title, 37, x + STRIPE + 28, y + row / 2 + type_scale::base(13, 37), fg, &label);
        }
        c.rect(0, crate::kit::content_bottom(c.h), c.w, c.h - crate::kit::content_bottom(c.h), pal().void);
        self.paint_hints(c, text);
    }

    fn paint_chooser(&self, c: &mut Canvas, text: &mut Text, sel: usize, rows: &[ChoiceRow]) {
        c.shade_rect(0, 0, c.w, c.h, pal().void, 225);
        let (w, row, gap) = (900, type_scale::row(84, 37), 8);
        let x = (c.w - w) / 2;
        let total = rows.len() as i32 * (row + gap) - gap;
        let top = (crate::kit::content_bottom(c.h) - total) / 2 + 50;
        sheet(c, x - 48, top - 110, w + 96, total + 158);
        text.draw(c, Face::Title, 50, x, top - 32, pal().chalk, "Which game is this?");
        for (i, r) in rows.iter().enumerate() {
            let y = top + i as i32 * (row + gap);
            let selected = i == sel;
            crate::kit::shelf_row(c, x, y, w, row, selected);
            c.rect(x, y, STRIPE, row, if selected { self.data.stripe } else { mix(self.data.stripe, pal().spine, 150) });
            let (fg, dim) = if selected { (pal().ink, pal().label_dust) } else { (pal().chalk, pal().dust) };
            let side = if r.current { "now" } else { "" };
            let side_w = if side.is_empty() { 0 } else { text.width(Face::Body, 28, side) + 32 };
            let tw = w - STRIPE - 56 - side_w;
            let name = matches!(&r.choice, crate::gamedb::Choice::Entry(_));
            let row_title = crate::media::printed_title(&r.title, name);
            let row_meta = crate::media::printed_title(&r.meta, name);
            if r.meta.is_empty() {
                let title = text.fit_name(Face::Title, 37, &row_title, tw);
                text.draw_name(c, Face::Title, 37, x + STRIPE + 28, y + row / 2 + type_scale::base(13, 37), fg, &title);
            } else {
                let title = text.fit_name(Face::Title, 37, &row_title, tw);
                text.draw_name(c, Face::Title, 37, x + STRIPE + 28, y + 38 + type_scale::grow(37), fg, &title);
                let meta = text.fit_name(Face::Body, 26, &row_meta, tw);
                text.draw_name(c, Face::Body, 26, x + STRIPE + 28, y + 71 + type_scale::grow(37) + type_scale::grow(26), dim, &meta);
            }
            if !side.is_empty() {
                text.draw_right(c, Face::Body, 28, x + w - 28, y + row / 2 + type_scale::base(10, 28), dim, side);
            }
        }
        c.rect(0, crate::kit::content_bottom(c.h), c.w, c.h - crate::kit::content_bottom(c.h), pal().void);
        self.paint_hints(c, text);
    }

    /// Soft-patch picker modal: Original + every discovered patch for this ROM, keeping the selection in view.
    fn paint_patch_picker(&self, c: &mut Canvas, text: &mut Text, sel: usize, rows: &[PatchRow]) {
        c.shade_rect(0, 0, c.w, c.h, pal().void, 225);
        let (w, mut row, gap) = (type_scale::wide(760, 37).min(c.w - 2 * MARGIN - 96), type_scale::row(90, 37), 8);
        let room = crate::kit::content_bottom(c.h) - 170;
        let max_vis = ((room + gap) / (row + gap)).max(1) as usize;
        let visible = rows.len().min(max_vis).max(1);
        if visible as i32 * (row + gap) - gap > room {
            row = ((room + gap) / visible as i32 - gap).max(type_scale::row(60, 37));
        }
        let start = if rows.len() <= visible {
            0
        } else {
            sel.saturating_sub(visible / 2).min(rows.len() - visible)
        };
        let shown = &rows[start..start + visible.min(rows.len())];
        let x = (c.w - w) / 2;
        let total = shown.len() as i32 * (row + gap) - gap;
        let top = ((crate::kit::content_bottom(c.h) - total) / 2 + 50).max(120);
        sheet(c, x - 48, top - 110, w + 96, total + 158);
        text.draw(c, Face::Title, 50, x, top - 32, pal().chalk, "Patch");
        for (i, r) in shown.iter().enumerate() {
            let y = top + i as i32 * (row + gap);
            let selected = start + i == sel;
            crate::kit::shelf_row(c, x, y, w, row, selected);
            c.rect(x, y, STRIPE, row, if selected { self.data.stripe } else { mix(self.data.stripe, pal().spine, 150) });
            let (fg, dim) = if selected { (pal().ink, pal().label_dust) } else { (pal().chalk, pal().dust) };
            let side = if r.current { "now" } else { "" };
            let side_w = if side.is_empty() { 0 } else { text.width(Face::Body, 28, side) + 32 };
            let tw = w - STRIPE - 56 - side_w;
            if r.meta.is_empty() {
                if r.translate_title {
                    let title = text.fit(Face::Title, 37, &r.title, tw);
                    text.draw(c, Face::Title, 37, x + STRIPE + 28, y + row / 2 + type_scale::base(13, 37), fg, &title);
                } else {
                    let title = text.fit_name(Face::Title, 37, &r.title, tw);
                    text.draw_name(c, Face::Title, 37, x + STRIPE + 28, y + row / 2 + type_scale::base(13, 37), fg, &title);
                }
            } else {
                let ty = y + (row / 2 - type_scale::px(26) as i32 / 2).max(34);
                if r.translate_title {
                    let title = text.fit(Face::Title, 37, &r.title, tw);
                    text.draw(c, Face::Title, 37, x + STRIPE + 28, ty, fg, &title);
                } else {
                    let title = text.fit_name(Face::Title, 37, &r.title, tw);
                    text.draw_name(c, Face::Title, 37, x + STRIPE + 28, ty, fg, &title);
                }
                let my = (ty + type_scale::line(26, 8)).min(y + row - 10);
                let meta = text.fit(Face::Body, 26, &r.meta, tw);
                text.draw(c, Face::Body, 26, x + STRIPE + 28, my, dim, &meta);
            }
            if !side.is_empty() {
                text.draw_right(c, Face::Body, 28, x + w - 28, y + row / 2 + type_scale::base(10, 28), dim, side);
            }
        }
        c.rect(0, crate::kit::content_bottom(c.h), c.w, c.h - crate::kit::content_bottom(c.h), pal().void);
        self.paint_hints(c, text);
    }
}

/// Where the card puts the box art: fit the cover into this.
pub fn cover_box() -> (i32, i32) {
    (300, LABEL_H - 24)
}

/// A small sign for a status, centred on (cx, cy), about 20 px: a dot for Playing, two bars for
/// Paused, a tick for Completed, a dash for Dropped, a thin ring for Not started.
/// The sheet under a picker: the page colour; on the light page with a hairline edge and a shadow, since the
/// washed-out card behind it is nearly the same colour.
fn sheet(c: &mut Canvas, x: i32, y: i32, w: i32, h: i32) {
    crate::kit::sheet(c, x, y, w, h);
}

/// On the light page, a paper label lifts off the shelf: a soft shadow 6 px deep under its bottom edge (x, y, w).
/// `strength` 0 draws nothing (the dark page, where the label stands out on its own), 255 the full shadow.
pub use crate::game_card_model::lift_shadow;

/// The sentence the card shows when no description could be loaded: "A 1992 platform game by Nintendo R&D1."
pub fn sentence(info: &crate::gamedb::GameInfo) -> Option<String> {
    let genre = info.genres.first()?;
    let genre = genre.strip_suffix(" video game").unwrap_or(genre);
    let genre = if genre.ends_with("game") {
        genre.to_string()
    } else {
        format!("{genre} game")
    };
    let article = if info.year.is_none() && genre.starts_with(['a', 'e', 'i', 'o', 'u']) {
        "An"
    } else {
        "A"
    };
    let mut s = match info.year {
        Some(y) => format!("{article} {y} {genre}"),
        None => format!("{article} {genre}"),
    };
    if let Some(dev) = info.developers.first() {
        s.push_str(&format!(" by {dev}"));
    }
    if let Some(series) = info.series.first() {
        s.push_str(&format!(", part of the {series} series"));
    }
    s.push('.');
    Some(s)
}

/// The card's Battery line in two: the rate, and whose measurement it is ("About 14% an hour (PS2 games)" → "About 14%
/// an hour" + "(PS2 games)"). None when it is one piece.
fn battery_split(line: &str) -> Option<(&str, &str)> {
    if let Some((time, rate)) = line.split_once(", ") {
        return Some((time, rate));
    }
    line.find(" (").map(|i| (&line[..i], &line[i + 1..]))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The card's "Other games in Burnout, in your library" was half English in German and Spanish: the outer line's
    /// placeholder kept what it held as it was ({s}), so the inner "Other games in …" was never looked up.
    /// An Android game's card (Android's handheld view): its app starts it, so START opens no "This game" page and no hint
    /// names it; A still plays.
    #[test]
    fn an_android_game_s_card_has_no_this_game() {
        let mut d = data();
        d.app_game = true;
        let mut card = Card::new(d);
        assert_eq!(card.press(Button::Start), Out::None);
        assert!(!card.hints().iter().any(|(k, _)| *k == "START"), "{:?}", card.hints());
        assert_eq!(card.press(Button::East), Out::Play);
    }

    /// On the 3D case the bar kept START's This game and dropped SELECT, the one way to the card's page
    /// (stickers, versions, hide or delete). Every key the case answers is in the bar, or listed here with why not.
    #[test]
    fn the_3d_case_bar_shows_its_own_keys_first() {
        // (key, why it may stay out of a bar of four)
        const OUT: &[(&str, &str)] = &[
            ("START", "This game: the card's page (SELECT) shows it in its bar"),
            ("< >", "Turn over: START This game comes first (Alex 02.12.2026); Left/Right turn the case, which shows it can"),
            ("L1 R1", "scrolling a long back: the text shows it goes on"),
            ("SELECT", "the page: X More's first row, Details, opens it too (28.11.: More took its place for Delete)"),
            ("X", "Just Play's case: Another and Turn over come first there; the pick is not the player's game yet. A back that scrolls: L1 R1 Scroll comes first (UX audit 05.12.2026)"),
        ];
        for surprise in [false, true] {
            let mut d = data();
            if surprise { d.surprise = Some("Just Play picked it".into()); }
            let mut card = Card::new(d);
            card.boxed = Some(crate::game_box::BoxView::new());
            assert!(card.start_yields());
            let shown = card.shown_hints();
            assert!(shown.len() <= crate::kit::MAX_HINTS);
            if !surprise {
                assert!(shown.contains(&("X", "More")), "{shown:?}");
                assert!(shown.contains(&("START", "This game")), "the way to the game's emulator: {shown:?}");
            }
            for (key, label) in card.hints() {
                assert!(shown.iter().any(|h| h.0 == key) || OUT.iter().any(|(k, _)| *k == key), "surprise {surprise}: {key} {label} is in no bar: {shown:?}");
            }
        }
        // A wider bar shows Turn over next, before SELECT Page (since 0.9).
        let mut card = Card::new(data());
        card.boxed = Some(crate::game_box::BoxView::new());
        assert_eq!(card.hints()[4], ("< >", "Turn over"), "{:?}", card.hints());
        // Since 0.9: written "< >" (not "LEFT RIGHT", German "LINKS/RECHTS"), Turn over fits the Brick's English bar.
        {
            let _en = crate::i18n::for_this_thread(crate::i18n::Lang::En);
            let _order = crate::kit::start_yields(card.start_yields());
            let shown = crate::kit::shown_hints(&mut Text::new(), (1024, 768), &card.hints());
            assert!(shown.contains(&("< >", "Turn over")), "{shown:?}");
        }
        // A back that scrolls names L1 R1 Scroll before Turn over.
        let mut card = Card::new(data());
        card.boxed = Some(crate::game_box::BoxView::scrolling_back());
        let h = card.hints();
        let at = |k: &str| h.iter().position(|(key, _)| *key == k);
        assert!(at("L1 R1").is_some() && at("L1 R1") < at("< >"), "{h:?}");
        // UX audit 05.12.2026: on the turned back that scrolls, L1 R1 Scroll stays in the bar on every panel and in the
        // long languages (German's X More had pushed it off on 4 of 5 screens), START This game too.
        for lang in [crate::i18n::Lang::En, crate::i18n::Lang::De, crate::i18n::Lang::Es, crate::i18n::Lang::Fr] {
            let _l = crate::i18n::for_this_thread(lang);
            let _order = crate::kit::start_yields(card.start_yields());
            for panel in [(640, 480), (720, 720), (1024, 768), (1240, 1080), (1280, 720)] {
                // As painted: a small panel on its larger canvas (`scaled_layout`).
                let (w, h) = crate::scaled_layout::logical_size_for(panel, false);
                let screen = (w as i32, h as i32);
                let shown = crate::kit::shown_hints(&mut Text::new(), screen, &card.hints());
                assert!(shown.contains(&("L1 R1", "Scroll")) && shown.contains(&("START", "This game")), "{lang:?} {screen:?}: {shown:?}");
            }
        }
        // The card itself (not the case) keeps START next to A and B.
        let card = Card::new(data());
        assert!(!card.start_yields() && card.shown_hints().iter().any(|h| h.0 == "START"));
    }

    /// Before 0.9, on the RG Rotate, SELECT on the box opened the Details page and pocket-ui kept it for every card, but the
    /// page's bar never named SELECT, the way back. Every bar of four names it: Box from the page in Shelf and Cabinet,
    /// Info from it in Split and Easy, and Details from the info page (which has no More to reach the page otherwise).
    #[test]
    fn every_card_view_names_the_way_to_the_other_view() {
        for (info_look, surprise, app_game) in [(false, false, false), (true, false, false), (false, true, false), (false, false, true)] {
            let mut d = data();
            d.app_game = app_game;
            if surprise { d.surprise = Some("Just Play picked it".into()); }
            let mut card = Card::new(d);
            card.info_look = info_look;
            let page = card.shown_hints();
            let want = if info_look { ("SELECT", "Info") } else { ("SELECT", "Box") };
            assert!(page.contains(&want), "the page, info look {info_look}, surprise {surprise}, app {app_game}: {page:?}");
            assert_eq!(card.press(Button::Select), if info_look { Out::None } else { Out::Details { boxed: true } });
            if info_look {
                let info = card.shown_hints();
                assert!(info.contains(&("SELECT", "Details")), "the info page: {info:?}");
                assert!(card.hints().contains(&("X", "Note")), "the info page's note: {:?}", card.hints());
            }
        }
    }

    /// RG Rotate 05.12.2026: SELECT turned the box to its page, and B there went to the shelf, past the box. B goes back
    /// one step (docs/UI-SCHEME.md), as SELECT does: to the box from a page turned to from it (SELECT or More › Details),
    /// to the info page from the page of the info looks (Split, Easy); from the box, the info page and a page the card
    /// opened on (the page kept for every card) to the shelf. The bar says "B Back" on each.
    #[test]
    fn b_on_the_page_goes_back_one_step_to_the_view_it_came_from() {
        let back = |card: &Card| card.shown_hints().contains(&("B", "Back"));
        // The box, SELECT: the page; B: the box again, as SELECT Box would (the view kept); B: the shelf.
        let mut card = Card::new(data());
        card.boxed = Some(crate::game_box::BoxView::new());
        assert_eq!(card.press(Button::Select), Out::Details { boxed: false });
        assert!(card.boxed.is_none() && back(&card), "the page: {:?}", card.shown_hints());
        card.press(Button::Down);
        assert_eq!(card.press(Button::South), Out::Details { boxed: true }, "B on the page turned to from the box");
        assert!(card.boxed.is_some() && card.focus.is_none(), "the box again");
        assert!(back(&card), "the box: {:?}", card.shown_hints());
        assert_eq!(card.press(Button::South), Out::Back, "B on the box: the shelf");
        // The box, X More › Details: the page; B: the box.
        let mut card = Card::new(data());
        card.boxed = Some(crate::game_box::BoxView::new());
        card.press(Button::North);
        let Mode::More { rows, .. } = &card.mode else { panic!("More is open") };
        assert_eq!(rows.first(), Some(&MoreRow::Details));
        assert_eq!(card.press(Button::East), Out::Details { boxed: false });
        assert!(card.boxed.is_none());
        assert_eq!(card.press(Button::South), Out::Details { boxed: true }, "B on the page opened by More › Details");
        assert!(card.boxed.is_some());
        // The card opened on its page (SELECT chose it before): no box to go back to, B is the shelf.
        let mut card = Card::new(data());
        assert!(back(&card));
        assert_eq!(card.press(Button::South), Out::Back, "a card opened on its page");
        // Opened on the page, SELECT: the box; SELECT: the page again; B goes back to the box it was turned from.
        let mut card = Card::new(data());
        assert_eq!(card.press(Button::Select), Out::Details { boxed: true });
        assert_eq!(card.press(Button::Select), Out::Details { boxed: false });
        assert_eq!(card.press(Button::South), Out::Details { boxed: true });
        // The info looks: the info page, SELECT: the page; B: the info page; B: the shelf.
        let mut card = Card::new(data());
        card.show_info();
        assert_eq!(card.press(Button::Select), Out::None);
        assert!(card.info.is_none() && back(&card), "the page: {:?}", card.shown_hints());
        assert_eq!(card.press(Button::South), Out::None, "B on the info look's page");
        assert!(card.info.is_some() && card.boxed.is_none(), "the info page again, never the box");
        assert!(back(&card), "the info page: {:?}", card.shown_hints());
        assert_eq!(card.press(Button::South), Out::Back, "B on the info page: the shelf");
    }

    #[test]
    fn library_headings_are_translated_whole() {
        use crate::i18n::Lang;
        for (lang, series, maker) in [
            (Lang::De, "Andere Spiele aus Burnout, in deiner Bibliothek", "Mehr von Square Enix, in deiner Bibliothek"),
            (Lang::Es, "Otros juegos en Burnout, en tu biblioteca", "Más de Square Enix, en tu biblioteca"),
        ] {
            let table = lang.table().expect("a table");
            assert_eq!(table.translate("Other games in Burnout, in your library").as_deref(), Some(series));
            assert_eq!(table.translate("More by Square Enix, in your library").as_deref(), Some(maker));
        }
    }

    fn data() -> CardData {
        CardData {
            title: "Tetris".into(),
            system: "Game Boy".into(),
            stripe: 0x8a9a3b,
            matched: true,
            listed_as: None,
            year: Some(1989),
            players: Some("1–2 players".into()),
            facts: vec![("Developer", "Nintendo R&D1".into())],
            scores: None,
            sentence: None,
            summary: Summary::None,
            played: None,
            ever_played: true,
            sessions: 2,
            status: Status::NotStarted,
            suggestion: Some(Status::Playing),
            rating: 0,
            note: String::new(),
            more_by: None,
            series: None,
            rows: Vec::new(),
            achievements: None,
            battery: None,
            synced: None,
            port: None,
            port_update: false,
            app_game: false,
            this_game_in_more: false,
            console_page: false,
            keys: None,
            surprise: None,
            look_up: false,
            from_gamelist: false,
            from_screenscraper: false,
            patch: None,
            fan_edition: false,
            broken: None,
            favorite: false,
            saves: None,
            continue_at: None,
            hardcore: false,
            progress: None,
            progress_achievements: false,
            case_art: None,
            case_meter: None,
            links: Vec::new(),
            plain: false,
            album: None,
        }
    }

    /// New-user test 2026-10-30: an empty file's card looked like any healthy game's.
    #[test]
    fn the_card_of_a_game_that_cant_be_played_says_so_in_the_alert_colour() {
        let (w, h) = (1240, 1080);
        let alert = crate::palette::pal().alert;
        let count = |broken: Option<String>| {
            let mut px = vec![0u32; (w * h) as usize];
            let mut card = Card::new(CardData { broken, ..data() });
            card.paint(&mut Canvas::new(&mut px, w as u32, h as u32), &mut Text::new(), None, None);
            px.iter().filter(|&&p| p & 0xffffff == alert & 0xffffff).count()
        };
        let fine = count(None);
        let broken = count(Some("Tetris can't start: its file is empty (0 bytes).".into()));
        assert!(broken > fine + 200, "the problem line is painted in the alert colour ({fine} vs {broken} pixels)");
    }

    #[test]
    fn down_moves_onto_the_curator_rows_and_a_opens_them() {
        let (w, h) = (1240, 1080);
        let mut px = vec![0u32; (w * h) as usize];
        let mut text = Text::new();
        let mut d = data();
        d.rows = vec![
            CuratorRow { kind: RowKind::Echoes, title: "Echoes".into(), line: "Burnout 3 · Need for Speed · R4".into() },
            CuratorRow { kind: RowKind::Stickers, title: "Stickers & labels".into(), line: "Couch co-op".into() },
        ];
        let mut card = Card::new(d);
        assert_eq!(card.press(Button::Down), Out::None, "before a paint nothing is known to be in view: a scroll");
        card.paint(&mut Canvas::new(&mut px, w as u32, h as u32), &mut text, None, None);
        card.press(Button::Down);
        assert_eq!(card.focus, Some(0), "Echoes is in view under Your game");
        assert_eq!(card.hints()[0], ("A", "Open"));
        assert_eq!(card.press(Button::East), Out::Row(RowKind::Echoes));
        card.press(Button::Down);
        assert_eq!(card.press(Button::East), Out::Row(RowKind::Stickers));
        card.press(Button::Up);
        card.press(Button::Up);
        assert_eq!(card.focus, None);
        assert_eq!(card.press(Button::East), Out::Play, "back to Play");
        assert_eq!(card.hints()[0], ("A", "Play"));
        // L1/R1 page through the card and leave the rows.
        card.press(Button::Down);
        card.press(Button::R1);
        assert_eq!(card.focus, None);
    }

    /// 0.8 check video on the Brick (27.11.2026): Down through the card's rows left one half under the card's head,
    /// faded ("Versions" over Stickers). On every panel size, down through all rows and back up: the focused row is whole
    /// and no row stands half over the view's top edge.
    #[test]
    fn down_through_the_rows_never_leaves_one_half_under_the_head() {
        // 640x480 is painted on its 1280x960 layout canvas (`paint` leaves the body no room on the raw panel). A short
        // card too, whose rows end it: the view's end comes before a row's top there.
        for ((w, h), long) in [(1024, 768), (1280, 720), (1240, 1080), (1280, 960)].into_iter().flat_map(|s| [(s, true), (s, false)]) {
            let mut px = vec![0u32; (w * h) as usize];
            let mut text = Text::new();
            let mut d = data();
            d.summary = Summary::Wikipedia { text: if long { "A long description. ".repeat(40) } else { "Short.".into() }, title: "Tetris".into() };
            d.rows = vec![
                CuratorRow { kind: RowKind::Echoes, title: "Versions".into(), line: "1 on the card".into() },
                CuratorRow { kind: RowKind::Stickers, title: "Stickers".into(), line: "None yet. Press A to add one".into() },
                CuratorRow { kind: RowKind::Echoes, title: "Game manual".into(), line: "The original, page by page".into() },
                delete_row(),
                hide_row(),
            ];
            let mut card = Card::new(d);
            let mut paint = |card: &mut Card| card.paint(&mut Canvas::new(&mut px, w as u32, h as u32), &mut text, None, None);
            paint(&mut card);
            let check = |card: &Card, how: &str| {
                let rows = card.row_at.borrow().clone();
                for (j, &(t, rh)) in rows.iter().enumerate() {
                    assert!(!(t < card.scroll && t + rh > card.scroll), "{w}x{h} {how}: row {j} {:?} half over the top edge at {}", (t, rh), card.scroll);
                }
                if let Some(i) = card.focus {
                    assert!(card.row_visible(i), "{w}x{h} {how}: the focused row {i} is whole: {:?} at {} in {}", rows[i], card.scroll, card.view_h);
                }
            };
            // Down scrolls until the rows are in view, then goes row by row.
            for k in 0..40 {
                if card.focus == Some(4) { break; }
                card.press(Button::Down);
                paint(&mut card);
                if card.focus.is_some() { check(&card, &format!("down {k}")); }
            }
            assert_eq!(card.focus, Some(4), "{w}x{h}: Down reached the last row");
            for k in 0..4 {
                card.press(Button::Up);
                paint(&mut card);
                check(&card, &format!("up {k}"));
            }
            assert_eq!(card.focus, Some(0), "{w}x{h}: Up came back row by row");
        }
    }

    fn delete_row() -> CuratorRow {
        CuratorRow { kind: RowKind::Delete, title: "Delete from the card".into(), line: "Frees its space. Asks twice".into() }
    }

    fn hide_row() -> CuratorRow {
        CuratorRow { kind: RowKind::Hide, title: "Hide from the shelf".into(), line: "Stays on the card".into() }
    }

    /// 21.11. (a player found no way to delete one game): Delete sat under the description, behind a second
    /// sheet, and nobody found it. Now "Delete from the card" follows the other rows above the description: Down goes
    /// straight from Echoes onto it, however long the text, and A opens the delete sheet at once (no Hide-or-delete step).
    #[test]
    fn delete_from_the_card_is_a_row_right_after_the_others_and_a_opens_the_sheet() {
        let (w, h) = (1240, 1080);
        let mut px = vec![0u32; (w * h) as usize];
        let mut text = Text::new();
        let mut d = data();
        d.summary = Summary::Wikipedia { text: "A long description. ".repeat(80), title: "Tetris".into() };
        d.rows = vec![CuratorRow { kind: RowKind::Echoes, title: "Echoes".into(), line: "Dr. Mario".into() }, delete_row(), hide_row()];
        let mut card = Card::new(d);
        card.paint(&mut Canvas::new(&mut px, w as u32, h as u32), &mut text, None, None);
        assert!(card.max_scroll > 400, "a long card");
        card.press(Button::Down);
        assert_eq!(card.focus, Some(0), "Echoes first");
        card.press(Button::Down);
        assert_eq!(card.focus, Some(1), "Delete from the card next, not after the description");
        let (echoes, delete) = (card.row_at.borrow()[0], card.row_at.borrow()[1]);
        assert!(delete.0 > echoes.0 && delete.0 - (echoes.0 + echoes.1) <= 40, "right under Echoes: {echoes:?} {delete:?}");
        assert_eq!(card.press(Button::East), Out::PlanDelete);
        assert!(matches!(&card.mode, Mode::Delete(d) if d.sel == 1 && !d.armed && !d.with_saves), "the sheet, saves kept");
        card.press(Button::South);
        card.press(Button::Down);
        assert_eq!(card.focus, Some(2));
        assert_eq!(card.press(Button::East), Out::Hide, "Hide from the shelf is its own row");
    }

    /// A card whose Developer and Series lead to other games, and whose Genre doesn't.
    fn linked() -> CardData {
        let mut d = data();
        d.facts = vec![("Developer", "Criterion Games".into()), ("Genre", "Racing".into()), ("Series", "Burnout".into())];
        let link = |t: &str| CardLink { title: t.into(), games: vec![((0, 1), "/roms/ps2/Burnout.iso".into())] };
        d.links = vec![(0, link("More from Criterion Games")), (2, link("Burnout series, in release order"))];
        d.summary = Summary::Wikipedia { text: "A long description. ".repeat(80), title: "Burnout".into() };
        d
    }

    #[test]
    fn on_the_info_page_down_picks_the_facts_that_lead_somewhere_then_scrolls_and_a_opens_the_list() {
        let (w, h) = (1280, 960);
        let mut px = vec![0u32; (w * h) as usize];
        let mut text = Text::new();
        let mut card = Card::new(linked());
        card.show_info();
        card.paint_info(&mut Canvas::new(&mut px, w as u32, h as u32), &mut text, None, None, None);
        assert_eq!(card.hints()[0], ("A", "Play"), "nothing picked: A plays");
        assert_eq!(card.press(Button::Down), Out::None);
        assert_eq!(card.info.as_ref().and_then(|i| i.link), Some(0), "the developer first");
        assert_eq!(card.hints()[0], ("A", "Open"));
        assert_eq!(card.press(Button::Down), Out::None);
        assert_eq!(card.info.as_ref().and_then(|i| i.link), Some(1), "the genre leads nowhere: on to the series");
        assert_eq!(card.press(Button::East), Out::Connection(1));
        assert_eq!(card.press(Button::Down), Out::None);
        assert!(card.info.as_ref().is_some_and(|i| i.link == Some(1) && i.scroll > 0), "past the last fact the text scrolls");
        assert_eq!(card.press(Button::Up), Out::None);
        assert!(card.info.as_ref().is_some_and(|i| i.link == Some(1) && i.scroll == 0), "up scrolls back first");
        card.press(Button::Up);
        card.press(Button::Up);
        assert_eq!(card.info.as_ref().and_then(|i| i.link), None, "off the first fact: none, A plays again");
        assert_eq!(card.press(Button::East), Out::Play);
        // A card without links: down scrolls at once, as before.
        let mut plain = linked();
        plain.links.clear();
        let mut card = Card::new(plain);
        card.show_info();
        card.paint_info(&mut Canvas::new(&mut px, w as u32, h as u32), &mut text, None, None, None);
        card.press(Button::Down);
        assert!(card.info.as_ref().is_some_and(|i| i.link.is_none() && i.scroll > 0));
    }

    #[test]
    fn on_the_box_back_down_picks_a_fact_in_view_and_turning_over_lets_go() {
        let mut card = Card::new(linked());
        card.boxed = Some(crate::game_box::BoxView::new());
        assert_eq!(card.press(Button::Down), Out::None);
        assert_eq!(card.boxed.as_ref().and_then(|b| b.link), None, "the front has no facts");
        card.press(Button::Right);
        card.press(Button::Down);
        assert_eq!(card.boxed.as_ref().and_then(|b| b.link), Some(0), "picked before the back was painted: it scrolls there");
        assert_eq!(card.hints()[0], ("A", "Open"));
        assert_eq!(card.press(Button::East), Out::Connection(0));
        card.press(Button::Left);
        assert_eq!(card.boxed.as_ref().and_then(|b| b.link), None);
        assert_eq!(card.press(Button::East), Out::Play);
    }

    #[test]
    fn on_a_real_back_r2_zooms_the_d_pad_moves_it_and_b_leaves_the_zoom_first() {
        let mut card = Card::new(CardData { title: "A game".into(), ..Default::default() });
        card.boxed = Some(crate::game_box::BoxView::on_real_back());
        assert!(card.hints().contains(&("R2", "Zoom")), "{:?}", card.hints());
        let four = { let _order = crate::kit::start_yields(card.start_yields()); crate::kit::top_hints(&card.hints(), crate::kit::MAX_HINTS) };
        assert!(four.contains(&("R2", "Zoom")), "the bar's four places hold it: {four:?}");
        // X More, START This game and SELECT still in the list after it: a wider bar and a TV remote's sheet (since 0.9).
        for k in ["X", "START", "SELECT"] {
            assert!(card.hints().iter().any(|(key, _)| *key == k), "{k}: {:?}", card.hints());
        }
        assert_eq!(card.press(Button::R2), Out::None);
        assert!(card.boxed.as_ref().is_some_and(|b| b.zoomed()));
        assert_eq!(card.hints(), vec![("B", "Back"), ("D-PAD", "Move"), ("R2", "Zoom out")]);
        // The D-pad moves the zoomed back: it neither turns the box nor scrolls it.
        assert_eq!(card.press(Button::Left), Out::None);
        assert_eq!(card.press(Button::Down), Out::None);
        assert!(card.boxed.as_ref().is_some_and(|b| b.back && b.zoomed()), "still the back, still zoomed");
        // A plays nothing meanwhile; B leaves the zoom, not the card; B again leaves the card.
        assert_eq!(card.press(Button::East), Out::None);
        assert_eq!(card.press(Button::South), Out::None);
        assert!(card.boxed.as_ref().is_some_and(|b| !b.zoomed()));
        assert_eq!(card.press(Button::South), Out::Back);
        // pocket-ui's own back has no zoom: R2 does nothing there and the bar does not offer it.
        let mut own = Card::new(CardData { title: "A game".into(), ..Default::default() });
        let mut plain_back = crate::game_box::BoxView::default();
        plain_back.back = true;
        own.boxed = Some(plain_back);
        assert!(!own.hints().iter().any(|(k, _)| *k == "R2"));
        own.press(Button::R2);
        assert!(own.boxed.as_ref().is_some_and(|b| !b.zoomed()));
    }

    #[test]
    fn paging_the_box_back_leaves_its_link_and_the_painted_page_stays_put() {
        crate::motion::set_level(crate::settings::Motion::Off);
        let (w, h) = (1280, 960); // H700's logical canvas.
        let mut px = vec![0u32; (w * h) as usize];
        let mut text = Text::new();
        let inputs = crate::game_box::Inputs {
            medium: crate::media::Medium::Keep,
            kind: crate::media::Medium::Keep.game(),
            look: crate::cabinet_art::Look { color: 0x777777, band: 0x555555, plastic: 0x333333, tape: false },
            front: None, game: None, cover: None, console: None, back: None, back_zoom: None, moving: &[],
        };
        let paint = |card: &mut Card, px: &mut [u32], text: &mut Text| {
            card.paint_box(&mut Canvas::new(px, w as u32, h as u32), text, &inputs, None);
        };
        for button in [Button::L1, Button::R1] {
            let mut card = Card::new(linked());
            card.boxed = Some(crate::game_box::BoxView::new());
            card.press(Button::Right);
            // Measure the actual fact positions, then reach one by ordinary scrolling.
            paint(&mut card, &mut px, &mut text);
            for _ in 0..100 {
                card.press(Button::Down);
                paint(&mut card, &mut px, &mut text);
                if card.boxed.as_ref().is_some_and(|b| b.link.is_some()) { break; }
            }
            assert!(matches!(card.press(Button::East), Out::Connection(_)));
            let before = card.boxed.as_ref().unwrap().scroll;
            card.press(button);
            let paged = card.boxed.as_ref().unwrap().scroll;
            assert_ne!(paged, before, "there is room to page on either side of the first fact");
            paint(&mut card, &mut px, &mut text);
            assert_eq!(card.boxed.as_ref().unwrap().scroll, paged, "painting must not pull the page back to the fact");
            assert_eq!(card.press(Button::East), Out::Play, "paging releases the fact");
        }
    }

    #[test]
    fn the_info_page_scrolls_its_description_and_select_goes_to_the_full_page_and_back() {
        let (w, h) = (1280, 960);
        let mut px = vec![0u32; (w * h) as usize];
        let mut text = Text::new();
        let mut d = data();
        d.summary = Summary::Wikipedia { text: "A long description. ".repeat(80), title: "Tetris".into() };
        d.rows = vec![delete_row()];
        let mut card = Card::new(d);
        card.show_info();
        card.paint(&mut Canvas::new(&mut px, w as u32, h as u32), &mut text, None, None);
        assert!(card.info.as_ref().is_some_and(|i| i.scrollable()), "a long description scrolls");
        assert_eq!(card.press(Button::Down), Out::None);
        assert!(card.info.as_ref().is_some_and(|i| i.scroll > 0) && card.focus.is_none(), "down scrolls the text, no row");
        assert_eq!(card.press(Button::Right), Out::None, "nothing to turn over");
        assert_eq!(card.press(Button::Select), Out::None, "the full page, the box preference untouched");
        assert!(card.info.is_none() && card.boxed.is_none());
        assert_eq!(card.press(Button::Select), Out::None);
        assert!(card.info.is_some() && card.boxed.is_none(), "SELECT comes back to the info page, never the box");
        assert_eq!(card.press(Button::East), Out::Play);
        assert_eq!(card.press(Button::South), Out::Back);
        assert!(card.hints().iter().any(|(k, l)| *k == "SELECT" && *l == "Details"));
    }

    /// 05.12.2026 (the navigation explorer, Android's handheld view): B on the Delete sheet opened from the case's More went
    /// past More straight to the case. One step back (docs/UI-SCHEME.md): to More, on Delete; armed, B first only disarms.
    /// The page's own Delete row has no More before it: B goes to the card.
    #[test]
    fn b_on_delete_from_more_goes_back_to_more() {
        let mut d = data();
        d.rows = vec![delete_row(), hide_row()];
        let mut card = Card::new(d);
        card.boxed = Some(crate::game_box::BoxView::new());
        card.press(Button::North);
        card.press(Button::Up);
        let t0 = Instant::now();
        assert_eq!(card.press_at(Button::East, t0), Out::PlanDelete);
        card.delete_info(Ok(DeleteInfo { game_bytes: 4_000_000, files: 1, names: vec!["Tetris.gb".into()], kept_files: 0, kept_bytes: 0 }), false);
        let t1 = t0 + DELETE_A_GUARD;
        assert_eq!(card.press_at(Button::East, t1), Out::None, "armed");
        assert_eq!(card.press_at(Button::South, t1), Out::None);
        assert!(matches!(&card.mode, Mode::Delete(d) if !d.armed), "B first only disarms");
        assert_eq!(card.press_at(Button::South, t1), Out::None);
        assert!(matches!(&card.mode, Mode::More { sel: 3, rows } if rows[3] == MoreRow::Delete), "back on More's Delete: {:?}", card.mode_mark());
        assert!(card.boxed.is_some(), "the case stays under More");
        card.press(Button::South);
        assert!(matches!(card.mode, Mode::View) && card.boxed.is_some(), "B again: the case");
        // The page's Delete row (no More before it): B goes back to the card.
        let mut d = data();
        d.rows = vec![delete_row(), hide_row()];
        let mut card = Card::new(d);
        card.focus = Some(0);
        assert_eq!(card.press(Button::East), Out::PlanDelete);
        assert_eq!(card.press(Button::South), Out::None);
        assert!(matches!(card.mode, Mode::View), "from the page's row: the card");
    }

    /// (RG556): "Delete game" was only at the very end of the full page (SELECT, then down past everything).
    /// Missed because the page's delete was tested, never how far a player has to go for it. X on the case now opens More:
    /// Details, Note, Hide, Delete, the last still the page's sheet that asks twice; B takes the player back to the case.
    #[test]
    fn x_on_the_case_opens_more_with_delete_which_still_asks_twice() {
        let mut d = data();
        d.rows = vec![delete_row(), hide_row()];
        let mut card = Card::new(d);
        card.boxed = Some(crate::game_box::BoxView::new());
        assert!(card.shown_hints().contains(&("X", "More")), "{:?}", card.shown_hints());
        assert_eq!(card.press(Button::North), Out::None);
        assert!(matches!(&card.mode, Mode::More { sel: 0, rows } if rows == &[MoreRow::Details, MoreRow::Note, MoreRow::Hide, MoreRow::Delete]));
        assert_eq!(card.hints(), [("A", "Choose"), ("B", "Back")]);
        assert_eq!(card.press(Button::South), Out::None);
        assert!(matches!(card.mode, Mode::View) && card.boxed.is_some(), "B: the case again");
        card.press(Button::North);
        card.press(Button::Up);
        assert!(matches!(&card.mode, Mode::More { sel: 3, .. }), "Up from the top: Delete, at the end");
        let t0 = Instant::now();
        assert_eq!(card.press_at(Button::East, t0), Out::PlanDelete);
        assert!(matches!(&card.mode, Mode::Delete(d) if d.sel == 1 && !d.armed && !d.with_saves), "the page's sheet, saves kept");
        card.delete_info(Ok(DeleteInfo { game_bytes: 4_000_000, files: 1, names: vec!["Tetris.gb".into()], kept_files: 0, kept_bytes: 0 }), false);
        let t1 = t0 + DELETE_A_GUARD;
        assert_eq!(card.press_at(Button::East, t1), Out::None, "the first A only arms it");
        assert_eq!(card.press_at(Button::East, t1 + DELETE_A_GUARD), Out::Delete { with_saves: false }, "the second A deletes");
        // Details opens the page as SELECT does; Hide is the page's Hide.
        let mut d = data();
        d.rows = vec![delete_row(), hide_row()];
        let mut card = Card::new(d);
        card.boxed = Some(crate::game_box::BoxView::new());
        card.press(Button::North);
        assert_eq!(card.press(Button::East), Out::Details { boxed: false });
        assert!(card.boxed.is_none());
        card.boxed = Some(crate::game_box::BoxView::new());
        card.press(Button::North);
        card.press(Button::Down);
        card.press(Button::Down);
        assert_eq!(card.press(Button::East), Out::Hide);
        // A card that can't be written (or Kids Mode): no Hide, no Delete rows on the page, none in More either.
        let mut card = Card::new(data());
        card.boxed = Some(crate::game_box::BoxView::new());
        card.press(Button::North);
        assert!(matches!(&card.mode, Mode::More { rows, .. } if rows == &[MoreRow::Details, MoreRow::Note]));
        card.press(Button::Down);
        card.press(Button::East);
        assert!(matches!(card.mode, Mode::Note(_)), "Note: the keyboard, as X on the page");
    }

    /// Android walk 03.12.2026: on a full hint bar START (This game, where Runs on picks ARMSX2 or NetherSX2) was nowhere on
    /// screen. On Android's handheld view X More names it, and A there is START's.
    #[test]
    fn android_more_offers_this_game() {
        let mut d = data();
        d.this_game_in_more = true;
        d.rows = vec![delete_row(), hide_row()];
        let mut card = Card::new(d);
        card.boxed = Some(crate::game_box::BoxView::new());
        card.press(Button::North);
        assert!(matches!(&card.mode, Mode::More { rows, .. } if rows == &[MoreRow::Details, MoreRow::Note, MoreRow::ThisGame, MoreRow::Hide, MoreRow::Delete]), "{:?}", card.mode_mark());
        card.press(Button::Down);
        card.press(Button::Down);
        assert_eq!(card.press(Button::East), Out::Emulator, "This game: START's page");
        // An Android game (its own app starts it): no This game, as START does nothing there.
        let mut d = data();
        d.this_game_in_more = true;
        d.app_game = true;
        let mut card = Card::new(d);
        card.boxed = Some(crate::game_box::BoxView::new());
        card.press(Button::North);
        assert!(matches!(&card.mode, Mode::More { rows, .. } if !rows.contains(&MoreRow::ThisGame)));
    }

    #[test]
    fn more_includes_older_saves_when_card_has_row_and_opens_it() {
        let mut d = data();
        d.rows = vec![
            CuratorRow { kind: RowKind::OlderSaves, title: "Older saves".into(), line: "Restore an earlier in-game save".into() },
            delete_row(),
            hide_row(),
        ];
        let mut card = Card::new(d);
        card.boxed = Some(crate::game_box::BoxView::new());
        card.press(Button::North);
        assert!(matches!(
            &card.mode,
            Mode::More { sel: 0, rows } if rows == &[MoreRow::Details, MoreRow::Note, MoreRow::OlderSaves, MoreRow::Hide, MoreRow::Delete]
        ));
        card.press(Button::Down);
        card.press(Button::Down);
        assert_eq!(card.press(Button::East), Out::Row(RowKind::OlderSaves));
    }

    #[test]
    fn more_includes_romm_download_and_sync_saves_without_launching() {
        let mut d = data();
        d.rows = vec![
            CuratorRow { kind: RowKind::RommDownload, title: "Download".into(), line: "Download from RomM · 8 MB".into() },
            hide_row(),
        ];
        let mut card = Card::new(d);
        card.boxed = Some(crate::game_box::BoxView::new());
        card.press(Button::North);
        assert!(matches!(
            &card.mode,
            Mode::More { sel: 0, rows } if rows == &[MoreRow::Details, MoreRow::Note, MoreRow::RommDownload, MoreRow::Hide]
        ));
        card.press(Button::Down);
        card.press(Button::Down);
        let out = card.press(Button::East);
        assert_eq!(out, Out::Row(RowKind::RommDownload));
        assert_ne!(out, Out::Play, "Download must never launch the emulator");

        let mut d2 = data();
        d2.rows = vec![
            CuratorRow { kind: RowKind::RommSyncSaves, title: "Sync saves".into(), line: "Sync this game's save with RomM".into() },
            hide_row(),
        ];
        let mut card2 = Card::new(d2);
        card2.boxed = Some(crate::game_box::BoxView::new());
        card2.press(Button::North);
        assert!(matches!(
            &card2.mode,
            Mode::More { sel: 0, rows } if rows == &[MoreRow::Details, MoreRow::Note, MoreRow::RommSyncSaves, MoreRow::Hide]
        ));
        card2.press(Button::Down);
        card2.press(Button::Down);
        assert_eq!(card2.press(Button::East), Out::Row(RowKind::RommSyncSaves));
    }

    #[test]
    fn hide_is_one_choice_and_delete_asks_twice_keeping_saves_unless_changed() {
        let mut d = data();
        d.rows = vec![delete_row(), hide_row()];
        let mut card = Card::new(d);
        card.focus = Some(1);
        assert_eq!(card.press(Button::East), Out::Hide);
        assert!(matches!(card.mode, Mode::View));

        card.focus = Some(0);
        let t0 = Instant::now();
        assert_eq!(card.press_at(Button::East, t0), Out::PlanDelete);
        assert_eq!(card.press_at(Button::East, t0 + DELETE_A_GUARD), Out::None, "nothing to delete before it is known");
        card.delete_info(Ok(DeleteInfo { game_bytes: 4_000_000_000, files: 3, names: vec!["Racer.cue".into(), "Racer.bin".into()], kept_files: 2, kept_bytes: 9_000 }), true);
        assert_eq!(card.hints()[0], ("A", "Delete"));
        let t1 = t0 + DELETE_A_GUARD;
        assert_eq!(card.press_at(Button::East, t1), Out::None, "the first A arms it");
        assert_eq!(card.hints()[0], ("A", "Delete now"));
        assert_eq!(card.press_at(Button::South, t1), Out::None, "B takes it back");
        assert!(matches!(&card.mode, Mode::Delete(d) if !d.armed));
        let t2 = t1 + DELETE_A_GUARD;
        card.press_at(Button::Up, t2);
        card.press_at(Button::East, t2);
        assert!(matches!(&card.mode, Mode::Delete(d) if d.with_saves), "A on Saves and states changes it");
        card.press_at(Button::Left, t2);
        card.press_at(Button::Down, t2);
        card.press_at(Button::East, t2);
        assert_eq!(card.press_at(Button::East, t2 + DELETE_A_GUARD), Out::Delete { with_saves: false }, "saves kept: the default, and back to it");
        assert_eq!(card.press_at(Button::South, t2 + DELETE_A_GUARD), Out::None, "nothing while it deletes");
        card.delete_failed("Racer.bin could not be deleted (read-only).".into());
        assert!(matches!(&card.mode, Mode::Delete(d) if !d.busy && matches!(d.info, Some(Err(_)))));
        assert_eq!(card.press_at(Button::East, t2 + 2 * DELETE_A_GUARD), Out::None, "an error: no delete");
        card.press_at(Button::South, t2 + 2 * DELETE_A_GUARD);
        assert!(matches!(card.mode, Mode::View));
    }

    #[test]
    fn delete_sheet_counts_files_in_every_language() {
        use crate::i18n::{tr_in, Lang};
        let info = DeleteInfo { game_bytes: 4_000_000, files: 1, names: vec!["A.gba".into()], kept_files: 1, kept_bytes: 1_000_000 };
        for (lang, singular, plural) in [
            (Lang::En, "Frees 4 MB: 1 file.", "Frees 5 MB: 2 files."),
            (Lang::De, "Macht 4 MB frei: 1 Datei.", "Macht 5 MB frei: 2 Dateien."),
            (Lang::Es, "Libera 4 MB: 1 archivo.", "Libera 5 MB: 2 archivos."),
            (Lang::Pt, "Libera 4 MB: 1 arquivo.", "Libera 5 MB: 2 arquivos."),
            (Lang::Fr, "Libère 4 MB : 1 fichier.", "Libère 5 MB : 2 fichiers."),
            (Lang::It, "Libera 4 MB: 1 file.", "Libera 5 MB: 2 file."),
            (Lang::Ko, "4 MB 확보: 파일 1개.", "5 MB 확보: 파일 2개."),
        ] {
            assert_eq!(tr_in(lang, &info.freed_summary(false)), singular, "{lang:?}, game only");
            assert_eq!(tr_in(lang, &info.freed_summary(true)), plural, "{lang:?}, game and save");
        }
    }

    #[test]
    fn a_game_without_saves_or_states_has_no_choice_about_them() {
        let mut card = Card::new(data());
        let t0 = Instant::now();
        card.mode = Mode::Delete(DeleteSheet::open_at(t0));
        card.delete_info(Ok(DeleteInfo { game_bytes: 1, files: 1, names: vec!["A.gba".into()], kept_files: 0, kept_bytes: 0 }), false);
        card.press_at(Button::Up, t0 + DELETE_A_GUARD);
        assert!(matches!(&card.mode, Mode::Delete(d) if d.sel == 1), "stays on Delete");
        card.press_at(Button::East, t0 + DELETE_A_GUARD);
        assert_eq!(card.press_at(Button::East, t0 + 2 * DELETE_A_GUARD), Out::Delete { with_saves: false });
    }

    /// 29.11. RG556: a single injected A press bounced and opened, armed and confirmed the delete sheet at once.
    /// Rapid A presses within 500 ms of opening or arming must never delete; B always cancels immediately.
    #[test]
    fn delete_sheet_ignores_bounced_a_presses_but_b_cancels_at_once() {
        let info = || Ok(DeleteInfo { game_bytes: 4_000_000, files: 1, names: vec!["Game.iso".into()], kept_files: 1, kept_bytes: 4_096 });
        let t0 = Instant::now();
        let almost = DELETE_A_GUARD - Duration::from_millis(1);

        // Entry point 1: Delete from the card on the full page.
        let mut d = data();
        d.rows = vec![delete_row()];
        let mut card = Card::new(d);
        card.focus = Some(0);
        assert_eq!(card.press_at(Button::East, t0), Out::PlanDelete);
        card.delete_info(info(), false);
        for dt in [Duration::ZERO, Duration::from_millis(50), almost] {
            assert_eq!(card.press_at(Button::East, t0 + dt), Out::None, "bounced A at +{dt:?} after opening does not arm");
            assert!(matches!(&card.mode, Mode::Delete(s) if !s.armed && !s.busy));
        }
        // Even on the Saves row, A is ignored during the opening guard while navigation still works.
        card.press_at(Button::Up, t0 + Duration::from_millis(10));
        assert!(matches!(&card.mode, Mode::Delete(s) if s.sel == 0), "Up reaches Saves during the guard");
        assert_eq!(card.press_at(Button::East, t0 + almost), Out::None);
        assert!(matches!(&card.mode, Mode::Delete(s) if s.sel == 0 && !s.with_saves));
        // B cancels immediately during the opening guard.
        assert_eq!(card.press_at(Button::South, t0 + Duration::from_millis(10)), Out::None);
        assert!(matches!(card.mode, Mode::View), "B closes the sheet immediately");

        // Re-open, wait 500 ms to arm, then verify bounces within 500 ms of arming never delete and B disarms at once.
        assert_eq!(card.press_at(Button::East, t0), Out::PlanDelete);
        card.delete_info(info(), false);
        let t_arm = t0 + DELETE_A_GUARD;
        assert_eq!(card.press_at(Button::East, t_arm), Out::None, "deliberate A after 500 ms arms Delete");
        assert!(matches!(&card.mode, Mode::Delete(s) if s.armed && !s.busy));
        for dt in [Duration::ZERO, Duration::from_millis(100), almost] {
            assert_eq!(card.press_at(Button::East, t_arm + dt), Out::None, "bounced A at +{dt:?} after arming never deletes");
            assert!(matches!(&card.mode, Mode::Delete(s) if s.armed && !s.busy));
        }
        // B disarms and closes immediately during the arming guard.
        assert_eq!(card.press_at(Button::South, t_arm + Duration::from_millis(10)), Out::None);
        assert!(matches!(&card.mode, Mode::Delete(s) if !s.armed), "B disarms immediately");
        assert_eq!(card.press_at(Button::South, t_arm + Duration::from_millis(20)), Out::None);
        assert!(matches!(card.mode, Mode::View), "second B closes immediately");

        // Entry point 2: X -> More -> Delete on the 3D case.
        let mut d = data();
        d.rows = vec![delete_row()];
        let mut card = Card::new(d);
        card.boxed = Some(crate::game_box::BoxView::new());
        card.press_at(Button::North, t0);
        card.press_at(Button::Up, t0);
        assert_eq!(card.press_at(Button::East, t0), Out::PlanDelete);
        card.delete_info(info(), false);
        assert_eq!(card.press_at(Button::East, t0 + almost), Out::None, "bounced A after More -> Delete does not arm");
        assert!(matches!(&card.mode, Mode::Delete(s) if !s.armed && !s.busy));
        assert_eq!(card.press_at(Button::East, t_arm), Out::None, "deliberate A after 500 ms arms");
        assert!(matches!(&card.mode, Mode::Delete(s) if s.armed && !s.busy));
        assert_eq!(card.press_at(Button::East, t_arm + almost), Out::None, "double-press within 500 ms after arming never deletes");
        assert!(matches!(&card.mode, Mode::Delete(s) if s.armed && !s.busy));
        assert_eq!(card.press_at(Button::East, t_arm + DELETE_A_GUARD), Out::Delete { with_saves: false }, "deliberate confirm after 500 ms deletes");
    }

    /// VDEV-ROUND-2026-10-25: in Large, "Über das Spiel" at the top of the body lost the dots of its Ü. A capital with
    /// marks, painted where the first headings go, stays inside the body in both sizes.
    #[test]
    fn the_first_headings_keep_their_marks_in_large_text() {
        let mut text = Text::new();
        for size in [type_scale::TextSize::Normal, type_scale::TextSize::Large] {
            type_scale::set(size);
            // How far a capital with marks rises above its baseline, painted with room to spare.
            let (w, h) = (240usize, 160usize);
            let mut px = vec![0u32; w * h];
            text.draw(&mut Canvas::new(&mut px, w as u32, h as u32), Face::Title, 37, 10, 120, 0xffffff, "ÜÄÖ");
            let first = (0..h).find(|&y| px[y * w..(y + 1) * w].iter().any(|&p| p != 0)).expect("ink");
            let rise = 120 - first as i32;
            // The body starts at row 0; painting above it is lost.
            assert!(heading_baseline(0) >= rise, "{size:?}: the marks rise {rise} px over a baseline {} px below the body's top", heading_baseline(0));
        }
        type_scale::set(type_scale::TextSize::Normal);
    }

    /// The card's body is as long as its content: a picture adds its heading and room, no picture adds nothing.
    #[test]
    fn pictures_add_a_row_under_the_facts_and_none_adds_no_gap() {
        let (w, h) = (1240, 1080);
        let mut text = Text::new();
        let scroll_of = |pictures: Vec<CardPicture>, text: &mut Text| {
            let mut px = vec![0u32; (w * h) as usize];
            let mut card = Card::new(data());
            card.pictures = pictures;
            card.paint(&mut Canvas::new(&mut px, w as u32, h as u32), text, None, None);
            (card.max_scroll, px)
        };
        let (plain, plain_px) = scroll_of(Vec::new(), &mut text);
        let tile = |px: &[u32]| px.iter().filter(|p| **p == pal().spine).count();
        let (bw, bh) = picture_box(w);
        let shot = |label, image| CardPicture { label, size: crate::picture_loader::fitted(256, 224, bw, bh), image };
        let (placeholder, tile_px) = scroll_of(vec![shot("In the game", None)], &mut text);
        assert!(tile(&tile_px) > tile(&plain_px) + 20_000, "a plain tile of the picture's size stands in until it is decoded");
        // Decoded, the place is the one the header promised: nothing moves when it arrives.
        let (fw, fh) = crate::picture_loader::fitted(256, 224, bw, bh);
        let img = std::rc::Rc::new(Image { w: fw as u32, h: fh as u32, px: vec![0x336699; (fw * fh) as usize] });
        let (decoded, px) = scroll_of(vec![shot("In the game", Some(img.clone()))], &mut text);
        assert_eq!(decoded, placeholder, "the same height with the picture and without");
        // The picture is on the card (a card of this size shows its first body rows without scrolling).
        assert!(px.contains(&0x336699), "the screenshot is painted");
        let (none, px) = scroll_of(Vec::new(), &mut text);
        assert_eq!(none, plain, "no pictures, no gap");
        assert!(!px.contains(&0x336699));
    }

    /// RG Rotate, 04.12.2026: "Echoes" alone is unclear to a first-time player; the row's line says "More like this" first,
    /// in every language, with the games' names as they are.
    #[test]
    fn the_echoes_row_says_more_like_this_in_every_language() {
        use crate::i18n::Lang;
        for lang in Lang::ALL {
            let Some(table) = lang.table() else { continue };
            let shown = table.translate(ECHOES_SUBTITLE).unwrap_or_else(|| panic!("{lang:?}: no line for the Echoes row's subtitle"));
            assert!(shown != ECHOES_SUBTITLE && !shown.is_empty(), "{lang:?}: {shown}");
        }
    }

    /// RG Rotate, 04.12.2026 (720x720, Contra III): Up from the Echoes row stopped the view inside the pictures' row, and
    /// their faded bottom edges stood under the card's head as two odd strips ("a grey blurred bar and a tiny Konami
    /// copyright screen"). Walking the card down to its end and back up, at every screen size, the view's top edge never
    /// cuts the pictures: they are seen whole (from their labels down) or not at all.
    #[test]
    fn the_view_never_stops_inside_the_pictures_row() {
        const SHOT: u32 = 0x336699;
        let mut text = Text::new();
        let mut walked = Vec::new();
        for panel in [(720, 720), (640, 480), (1024, 768), (1280, 720), (1240, 1080), (1920, 1080)] {
            // The canvas the card is laid out on there (the RG Rotate's 720x720: 1440x1440).
            let (w, h) = crate::scaled_layout::logical_size_for(panel, false);
            let (w, h) = (w as i32, h as i32);
            let mut d = data();
            d.facts = ["Developer", "Publisher", "Genre", "Released", "Series", "Players", "Region", "Rating"].iter().map(|k| (*k, "Konami".to_string())).collect();
            d.rows = vec![
                CuratorRow { kind: RowKind::Echoes, title: "Echoes".into(), line: "Super Probotector · Gunstar Heroes".into() },
                CuratorRow { kind: RowKind::Versions, title: "Versions".into(), line: "2 on this Pocket".into() },
                delete_row(),
                hide_row(),
            ];
            // Enough after the rows that Echoes can stand at the view's top, on every screen.
            d.sentence = Some("Contra III is a run and gun game. ".repeat(40));
            let mut card = Card::new(d);
            let (bw, bh) = picture_box(w);
            let (fw, fh) = crate::picture_loader::fitted(256, 224, bw, bh);
            let img = std::rc::Rc::new(Image { w: fw as u32, h: fh as u32, px: vec![SHOT; (fw * fh) as usize] });
            card.pictures = ["In the game", "Title screen"].into_iter().map(|label| CardPicture { label, size: (fw, fh), image: Some(img.clone()) }).collect();
            let mut px = vec![0u32; (w * h) as usize];
            let mut paint = |card: &mut Card| {
                px.fill(0);
                card.paint(&mut Canvas::new(&mut px, w as u32, h as u32), &mut text, None, None);
                // The rows of the screen with the screenshot's own colour (a faded edge blends it away).
                (0..h).filter(|y| px[(y * w) as usize..((y + 1) * w) as usize].contains(&SHOT)).collect::<Vec<i32>>()
            };
            paint(&mut card);
            let Some((top, height)) = card.pictures_at.get() else { panic!("{w}x{h}: the pictures' row is placed") };
            // A view lower than the pictures (the Smart Pro's 1280x720) has to scroll through them.
            if height > card.view_h {
                continue;
            }
            assert!(card.max_scroll > 0, "{w}x{h}: the card scrolls");
            walked.push(panel);
            let presses = std::iter::repeat_n(Button::Down, 30).chain(std::iter::repeat_n(Button::Up, 30)).chain([Button::R1, Button::L1, Button::R1, Button::L1, Button::L1]);
            let mut moved = 0;
            for (n, b) in presses.enumerate() {
                let before = card.scroll;
                card.press(b);
                let seen = paint(&mut card);
                moved += (card.scroll != before) as i32;
                assert!(!(card.scroll > top && card.scroll < top + height), "{w}x{h}, press {n} ({b:?}): the view's top at {} inside the pictures {top}..{}", card.scroll, top + height);
                // On screen: a picture that shows starts below the view's top edge and its fade, whole down to where the
                // view may end.
                let view = (card.view_top, card.view_top + card.view_h);
                if let Some(&first) = seen.first() {
                    assert!(first > view.0 + 36 || seen.len() as i32 >= fh, "{w}x{h}, press {n} ({b:?}): a strip of the pictures at the top ({} of {fh} lines)", seen.len());
                    assert!(first < view.1, "{w}x{h}: painted inside the body only");
                }
            }
            assert!(moved > 4, "{w}x{h}: the walk scrolled the card");
            // The way it reads best: Echoes at the view's top, Up leaves the rows, Up again shows the pictures whole.
            card.scroll = top + height;
            card.focus_row(0);
            paint(&mut card);
            assert_eq!(card.scroll, top + height, "{w}x{h}: Echoes at the view's top");
            card.press(Button::Up);
            card.press(Button::Up);
            paint(&mut card);
            assert_eq!(card.scroll, top, "{w}x{h}: Up shows the pictures from their top");
        }
        assert!(walked.contains(&(720, 720)) && walked.contains(&(640, 480)) && walked.len() >= 4, "{walked:?}");
    }

    #[test]
    fn a_long_battery_line_parts_where_it_reads_well_and_a_port_offers_its_performance_beside_pocket_sync_s_line() {
        assert_eq!(battery_split("About 14% an hour (Game Boy Color games)"), Some(("About 14% an hour", "(Game Boy Color games)")));
        assert_eq!(battery_split("About 18% an hour"), None);
        assert_eq!(battery_split("Measuring this game\u{2026}"), None);
        // START: the emulator for a game, Performance & fan for a port.
        assert!(Card::new(data()).hints().contains(&("START", "This game")));
        let mut d = data();
        d.port = Some(("Auto, fan Auto".into(), true));
        d.battery = Some("About 14% an hour (Game Boy Color games)".into());
        d.synced = Some("With TrimUI Brick at 14:05".into());
        let mut card = Card::new(d);
        assert!(card.hints().contains(&("START", "Performance & fan")));
        // Both lines are painted (and measured) without a fuss.
        let (w, h) = (1240, 1080);
        let mut px = vec![0u32; (w * h) as usize];
        card.paint(&mut Canvas::new(&mut px, w as u32, h as u32), &mut Text::new(), None, None);
    }

    #[test]
    fn the_status_picker_starts_on_the_suggestion_and_reports_the_choice() {
        let mut card = Card::new(data());
        assert_eq!(card.press(Button::West), Out::None);
        assert!(matches!(card.mode, Mode::Status { sel: 1, .. }), "Playing, the suggestion, is highlighted");
        card.press(Button::Down);
        assert_eq!(card.press(Button::East), Out::SetStatus(Status::Paused));
        assert_eq!((card.data.status, card.data.suggestion), (Status::Paused, None));
        // B leaves the picker without a change.
        card.press(Button::West);
        card.press(Button::Up);
        assert_eq!(card.press(Button::South), Out::None);
        assert_eq!(card.data.status, Status::Paused);
        assert_eq!(card.press(Button::East), Out::Play);
        assert_eq!(card.press(Button::South), Out::Back);
    }

    #[test]
    fn the_status_picker_ends_with_wrong_game_and_asks_for_the_choices() {
        let mut card = Card::new(data());
        card.press(Button::West);
        for _ in 0..10 {
            card.press(Button::Down);
        }
        assert!(matches!(card.mode, Mode::Status { sel: 6, .. }), "the last row, after Dropped and the rating");
        assert_eq!(card.press(Button::East), Out::ChooseGame);
        assert_eq!(card.data.status, Status::NotStarted, "choosing a game sets no status");
    }

    #[test]
    fn look_up_again_is_the_last_row_for_games_with_pictures_from_the_collection() {
        let mut card = Card::new(CardData { look_up: true, ..data() });
        card.press(Button::West);
        for _ in 0..10 {
            card.press(Button::Down);
        }
        assert!(matches!(card.mode, Mode::Status { sel: LOOK_UP_ROW, .. }), "after Wrong game");
        assert_eq!(card.press(Button::East), Out::LookUpAgain);
        assert!(matches!(card.mode, Mode::View), "the picker closes; the app says how it went");
        assert_eq!(card.data.status, Status::NotStarted);
        card.press(Button::West);
        for _ in 0..10 {
            card.press(Button::Down);
        }
        card.press(Button::Up);
        assert!(matches!(card.mode, Mode::Status { sel: CHOOSE_ROW, .. }));
        // Both rows are painted, also with Large text.
        let (w, h) = (1240, 1080);
        let mut px = vec![0u32; (w * h) as usize];
        card.paint(&mut Canvas::new(&mut px, w as u32, h as u32), &mut Text::new(), None, None);
    }

    #[test]
    fn the_rating_is_a_row_of_the_status_picker_set_with_left_and_right() {
        let mut card = Card::new(data());
        card.press(Button::West);
        // Down from Playing (the suggestion) past Dropped onto the rating.
        for _ in 0..4 {
            card.press(Button::Down);
        }
        assert!(matches!(card.mode, Mode::Status { sel: RATING_ROW, stars: 0 }), "not rated yet");
        assert_eq!(card.hints()[0], ("< >", "Stars"));
        for _ in 0..7 {
            card.press(Button::Right);
        }
        card.press(Button::Left);
        assert!(matches!(card.mode, Mode::Status { stars: 4, .. }), "five at most, then one back");
        assert!(matches!(card.mode, Mode::Status { sel: RATING_ROW, .. }), "left and right don't leave the row");
        assert_eq!(card.press(Button::East), Out::SetRating(4));
        assert_eq!((card.data.rating, card.data.status), (4, Status::NotStarted), "the status is left as it was");
        // The picker opens on the rating as given; all stars away is "not rated" again.
        card.press(Button::West);
        assert!(matches!(card.mode, Mode::Status { stars: 4, .. }));
        for _ in 0..4 {
            card.press(Button::Down);
        }
        for _ in 0..5 {
            card.press(Button::Left);
        }
        assert_eq!(card.press(Button::East), Out::SetRating(0));
        // B leaves the stars as they were.
        card.press(Button::West);
        for _ in 0..4 {
            card.press(Button::Down);
        }
        card.press(Button::Right);
        assert_eq!(card.press(Button::South), Out::None);
        assert_eq!(card.data.rating, 0);
    }

    #[test]
    fn the_rating_shows_on_the_card_and_none_says_how_to_give_one() {
        let (w, h) = (1240, 1080);
        let mut text = Text::new();
        let paint = |rating: u8, text: &mut Text| {
            let mut d = data();
            d.rating = rating;
            let mut px = vec![0u32; (w * h) as usize];
            Card::new(d).paint(&mut Canvas::new(&mut px, w as u32, h as u32), text, None, None);
            px
        };
        let count = |px: &[u32], colour: u32| px.iter().filter(|p| **p == colour).count();
        let (none, three, five) = (paint(0, &mut text), paint(3, &mut text), paint(5, &mut text));
        let (n0, n3, n5) = (count(&none, pal().chalk), count(&three, pal().chalk), count(&five, pal().chalk));
        assert!(n3 > n0 + 3 * 100, "three stars in the text colour: {n0} {n3}");
        assert!(n5 > n3 + 2 * 100, "five fill more than three: {n3} {n5}");
        // A card without a rating says so in words ("None. Press Y" in dust), never a blank.
        assert!(count(&none, pal().dust) > count(&three, pal().dust) + 200, "the words where the stars would be");
    }

    #[test]
    fn a_surprise_card_says_why_and_right_picks_another() {
        let mut d = data();
        d.surprise = Some("Not played for 3 months · you like platformer games".into());
        let mut card = Card::new(d);
        let hints = card.hints();
        assert_eq!(&hints[..3], &[("A", "Play"), ("B", "Back"), ("RIGHT", "Another")]);
        assert!(!hints.iter().any(|(k, _)| *k == "START"), "the emulator is not offered here: {hints:?}");
        assert_eq!(card.press(Button::Right), Out::Another);
        assert_eq!(card.press(Button::East), Out::Play);
        // Without a surprise Right does nothing.
        assert_eq!(Card::new(data()).press(Button::Right), Out::None);
        // The line takes a row above the columns: the body is that much longer.
        let (w, h) = (1240, 1080);
        let mut text = Text::new();
        let mut long = data();
        long.summary = Summary::Wikipedia { text: "A long description. ".repeat(40), title: "Tetris".into() };
        let scroll = |surprise: Option<String>, text: &mut Text| {
            let mut d = long.clone();
            d.surprise = surprise;
            let mut c = Card::new(d);
            let mut px = vec![0u32; (w * h) as usize];
            c.paint(&mut Canvas::new(&mut px, w as u32, h as u32), text, None, None);
            (c.max_scroll, px.iter().filter(|p| **p == pal().amber).count())
        };
        let (plain, plain_amber) = scroll(None, &mut text);
        let (with, amber) = scroll(Some("Never played".into()), &mut text);
        assert_eq!(with, plain + surprise_h());
        assert!(amber > plain_amber + 100, "the reason is in amber, as the card's other suggestions");
    }

    #[test]
    fn the_chooser_starts_on_the_current_entry_and_reports_the_pick() {
        use crate::gamedb::Choice;
        let row = |t: &str, choice: Choice, current: bool| ChoiceRow {
            title: t.into(),
            meta: String::new(),
            choice,
            current,
        };
        let rows = vec![
            row("Bomberman PSP", Choice::Entry("Q1".into()), false),
            row("Bomberman Land", Choice::Entry("Q2".into()), true),
            row("None of these", Choice::NoEntry, false),
        ];
        let mut card = Card::new(data());
        card.open_chooser(rows.clone());
        assert!(matches!(card.mode, Mode::Choose { sel: 1, .. }), "on the entry shown now");
        card.press(Button::Down);
        card.press(Button::Down);
        assert_eq!(card.press(Button::East), Out::SetChoice(Choice::NoEntry), "the last row is None of these");
        assert!(matches!(card.mode, Mode::View));
        card.open_chooser(rows);
        card.press(Button::Up);
        assert_eq!(card.press(Button::South), Out::None, "B leaves without a change");
        // One step back (docs/UI-SCHEME.md): to the status picker it came from, on "Wrong game? Choose another", and B
        // again to the card (05.12.2026: B went past the picker straight to the card).
        assert!(matches!(card.mode, Mode::Status { sel: CHOOSE_ROW, .. }), "back on the picker's row: {:?}", card.mode_mark());
        assert_eq!(card.press(Button::South), Out::None);
        assert!(matches!(card.mode, Mode::View));
    }

    #[test]
    fn the_note_is_typed_on_the_keyboard_and_saved_with_start() {
        let mut card = Card::new(data());
        card.press(Button::North);
        // Row 1 starts at q: "qw".
        card.press(Button::East);
        card.press(Button::Right);
        card.press(Button::East);
        assert_eq!(card.press(Button::Start), Out::SetNote("qw".into()));
        assert_eq!(card.data.note, "qw");
        // Editing starts from the note; B on an empty field leaves without saving.
        card.press(Button::North);
        card.press(Button::South);
        card.press(Button::South);
        assert_eq!(card.press(Button::South), Out::None);
        assert!(matches!(card.mode, Mode::View));
        assert_eq!(card.data.note, "qw");
    }

    /// On the Brick's 1024x768 (painted natively) the 300-line label took 39 % of the height against
    /// the Plus's 31 % (640x480, laid out at 1280x960), the body kept 34 % against 41 % and its last line stood cut over
    /// the hints. Label and body keep the Plus's shares within five points; the label's lines stay inside the paper.
    #[test]
    fn the_label_and_body_keep_the_plus_shares_on_768_lines() {
        let shares = |w: i32, h: i32| {
            let mut px = vec![0u32; (w * h) as usize];
            let mut card = Card::new(data());
            BODY_SEEN.set((0, 0));
            card.paint(&mut Canvas::new(&mut px, w as u32, h as u32), &mut Text::new(), None, None);
            let (top, bottom) = BODY_SEEN.get();
            (label_h(h) as f32 / h as f32, (bottom - top) as f32 / h as f32, top, bottom)
        };
        let (plus_label, plus_body, _, _) = shares(1280, 960);
        let (label, body, top, bottom) = shares(1024, 768);
        assert!((label - plus_label).abs() <= 0.05, "the label: {label:.3} of the height, the Plus's {plus_label:.3}");
        assert!((body - plus_body).abs() <= 0.05, "the body ({top}..{bottom}): {body:.3} of the height, the Plus's {plus_body:.3}");
        assert!(bottom <= crate::kit::content_bottom(768), "the body reaches into the hints");
        // The player's line stays under the facts line and inside the paper, for both one- and two-line titles.
        let (_, _, meta_y, foot) = label_bands(LABEL_TOP, label_h(768), 67, LABEL_TOP + 104, 1);
        assert!(foot - meta_y >= type_scale::px(28) as i32, "the player's line runs into the facts line");
        assert!(foot < LABEL_TOP + label_h(768), "the player's line stays inside the paper");
        // 960 lines and more and the Smart Pro's 720 keep the design's label.
        for h in [720, 960, 1080] {
            assert_eq!(label_h(h), LABEL_H, "{h} lines");
        }
    }

    /// 0.8.1 plan #24 (Brick 1024x768): two-line and long titles pushed the console/year metadata line straight into
    /// the status/playtime foot line on the compact 240-line label (especially in Large text). Verify real painted
    /// glyph rows of title, metadata and foot stay strictly disjoint and inside the paper in Normal and Large text,
    /// Barlow and Retro, English and German.
    #[test]
    fn brick_details_header_meta_and_foot_never_overlap_for_long_titles() {
        use crate::font_style::{for_this_thread, FontStyle, RetroLetters};
        use crate::i18n::{tr_in, Lang};
        let w = 1024i32;
        let ink_span = |buf: &[u32], h: i32| -> (i32, i32) {
            let mut top = h;
            let mut bot = -1;
            for y in 0..h {
                if buf[(y * w) as usize..((y + 1) * w) as usize].iter().any(|&p| p != 0) {
                    top = top.min(y);
                    bot = bot.max(y);
                }
            }
            (top, bot)
        };
        let cases = [
            ("Tetris", "Game Boy", "1989", "1 player", Status::NotStarted),
            ("Virtua Tennis 2: Sega Professional Tennis", "Sega Dreamcast (experimental)", "2001", "1-4 players", Status::Playing),
            ("The Legend of Zelda: A Link to the Past & Four Swords", "Game Boy Advance", "2002", "1-4 players", Status::Completed),
            ("Super Street Fighter II Turbo Revival Anniversary Championship Edition", "Game Boy Advance", "2001", "1-2 players", Status::Paused),
        ];
        let mut seen_line_counts = std::collections::BTreeSet::new();
        for h in [740i32, 768i32] {
            let label = label_h(h);
            let paper_top = LABEL_TOP;
            let paper_bot = LABEL_TOP + label;
            let text_w = (w - 2 * MARGIN) - STRIPE - 2 * 36 - (label - 24) - 12;
            let tx = MARGIN + STRIPE + 36;
            for size_mode in type_scale::TextSize::ALL {
                type_scale::set(size_mode);
                for lang in [Lang::En, Lang::De] {
                    for (style, letters) in [
                        (FontStyle::Barlow, RetroLetters::Pixelify),
                        (FontStyle::Retro, RetroLetters::Pixelify),
                        (FontStyle::Retro, RetroLetters::Departure),
                    ] {
                        let _style = for_this_thread(style, letters);
                        let mut text = Text::new().pinned_to(style);
                        for (title, system, year, players, status_kind) in cases {
                            let (size, base, old_lines) = text.literal(|text| if text.width(Face::Title, 67, title) <= text_w {
                                (67, LABEL_TOP + 104, 1)
                            } else {
                                (50, LABEL_TOP + 80, text.wrap(Face::Title, 50, title, text_w).len().clamp(1, 2))
                            });
                            let (title_top, room, meta_y, foot) = label_bands(LABEL_TOP, label, size, base, old_lines);
                            let lines = crate::title_block::name_layout_in(&mut text, Face::Title, size, title, text_w, room);
                            seen_line_counts.insert(lines.len());
                            let first = title_top + type_scale::px(lines.first().map_or(size, |l| l.px)) as i32;

                            let mut b_title = vec![0u32; (w * h) as usize];
                            crate::title_block::paint(&mut text, &mut Canvas::new(&mut b_title, w as u32, h as u32), Face::Title, &lines, tx, first, 0xffffff, 0xcccccc, false);
                            let (t_top, t_bot) = ink_span(&b_title, h);

                            let mut b_meta = vec![0u32; (w * h) as usize];
                            let caption = format!("{} · {year} · {}", crate::i18n::tr_system_in(lang, system), tr_in(lang, players));
                            text.literal(|text| {
                                let m = text.fit(Face::Body, 28, &caption, text_w);
                                text.draw(&mut Canvas::new(&mut b_meta, w as u32, h as u32), Face::Body, 28, tx, meta_y, 0xffffff, &m);
                            });
                            let (m_top, m_bot) = ink_span(&b_meta, h);

                            let mut b_foot = vec![0u32; (w * h) as usize];
                            let status = tr_in(lang, status_kind.label());
                            let played = tr_in(lang, "Not played yet");
                            text.literal(|text| {
                                let mut c_foot = Canvas::new(&mut b_foot, w as u32, h as u32);
                                let mut fx = tx;
                                if status_kind != Status::NotStarted {
                                    paint_mark(&mut c_foot, fx + 10, foot - 10, status_kind, 0xffffff);
                                    fx += 32;
                                }
                                fx += text.draw(&mut c_foot, Face::Body, 28, fx, foot, 0xffffff, &status);
                                let p = text.fit(Face::Body, 28, &played, tx + text_w - fx - 40);
                                text.draw(&mut c_foot, Face::Body, 28, fx + 40, foot, 0xcccccc, &p);
                            });
                            let (f_top, f_bot) = ink_span(&b_foot, h);

                            let ctx = format!("h={h} {size_mode:?} {lang:?} {style:?}/{letters:?} '{title}'");
                            assert!(t_top >= paper_top, "{ctx}: title top {t_top} above paper {paper_top}");
                            assert!(t_bot < m_top, "{ctx}: title bottom {t_bot} overlaps meta top {m_top}");
                            assert!(m_bot < f_top, "{ctx}: meta bottom {m_bot} overlaps foot top {f_top}");
                            assert!(f_bot < paper_bot, "{ctx}: foot bottom {f_bot} past paper {paper_bot}");
                        }
                    }
                }
            }
        }
        assert!(seen_line_counts.contains(&1) && seen_line_counts.contains(&2) && seen_line_counts.contains(&3), "expected 1, 2 and 3 line titles, saw {seen_line_counts:?}");
        // Full 300-line labels (960/1080/720) keep their original band formula unchanged across device scales.
        type_scale::set(type_scale::TextSize::Normal);
        let base = LABEL_TOP + 80;
        let expected_meta = base + type_scale::line(50, 6) + 50 + type_scale::grow(28);
        let expected_top = base - type_scale::px(50) as i32;
        let expected_room = expected_meta - type_scale::px(28) as i32 - 12 - expected_top;
        assert_eq!(label_bands(LABEL_TOP, LABEL_H, 50, base, 2), (expected_top, expected_room, expected_meta, LABEL_TOP + LABEL_H - 40));
    }

    #[test]
    fn the_status_picker_darkens_the_whole_card_behind_it() {
        let (w, h) = (1240, 1080);
        let mut px = vec![0u32; (w * h) as usize];
        let mut text = Text::new();
        let mut d = data();
        d.summary = Summary::Wikipedia {
            text: "A long description. ".repeat(40),
            title: "Tetris".into(),
        };
        let mut card = Card::new(d);
        card.paint(&mut Canvas::new(&mut px, w as u32, h as u32), &mut text, None, None);
        card.press(Button::West);
        card.paint(&mut Canvas::new(&mut px, w as u32, h as u32), &mut text, None, None);
        // Outside the picker's sheet (x 262..978) nothing of the card may stay bright, the description included.
        let luma = |p: u32| ((p >> 16 & 0xff) * 3 + (p >> 8 & 0xff) * 6 + (p & 0xff)) / 10;
        let bright = (BODY_TOP..h - BODY_BOTTOM_GAP)
            .flat_map(|y| (0..250).chain(990..w).map(move |x| (x, y)))
            .filter(|&(x, y)| luma(px[(y * w + x) as usize]) > 0x40)
            .count();
        assert_eq!(bright, 0, "bright pixels of the card under the picker");
    }

    #[test]
    fn a_sentence_is_made_of_the_facts() {
        let info = crate::gamedb::GameInfo {
            year: Some(1992),
            genres: vec!["2D platform game".into()],
            developers: vec!["Nintendo R&D1".into()],
            series: vec!["Super Mario Land".into()],
            ..Default::default()
        };
        assert_eq!(
            sentence(&info).as_deref(),
            Some("A 1992 2D platform game by Nintendo R&D1, part of the Super Mario Land series.")
        );
        let info = crate::gamedb::GameInfo {
            genres: vec!["action role-playing video game".into()],
            ..Default::default()
        };
        assert_eq!(sentence(&info).as_deref(), Some("An action role-playing game."));
        assert_eq!(sentence(&Default::default()), None);
    }

    #[test]
    fn patch_picker_switches_between_original_and_patches_from_card_and_more_menu() {
        let mut d = data();
        d.patch = Some("Kaizo Mario (+1)".into());
        d.fan_edition = true;
        d.rows = vec![CuratorRow { kind: RowKind::Patch, title: "Patch".into(), line: "Kaizo Mario (+1)".into() }];
        let mut card = Card::new(d);
        // Boxed mode -> X opens More sheet containing Patch row.
        card.boxed = Some(crate::game_box::BoxView::new());
        assert_eq!(card.press(Button::North), Out::None);
        assert!(matches!(&card.mode, Mode::More { rows, .. } if rows.contains(&MoreRow::Patch)));
        // Navigate to Patch row in More sheet and press A -> requests RowKind::Patch.
        while !matches!(&card.mode, Mode::More { sel, rows } if rows[*sel] == MoreRow::Patch) {
            card.press(Button::Down);
        }
        assert_eq!(card.press(Button::East), Out::Row(RowKind::Patch));
        // App opens the picker with Original + 2 patches (Kaizo active).
        card.open_patch_picker(vec![
            PatchRow { id: "none".into(), title: "Original (unpatched)".into(), meta: "Separate saves".into(), current: false, translate_title: true },
            PatchRow { id: "patches/SMW/Kaizo.bps".into(), title: "Kaizo Mario".into(), meta: "BPS · Separate saves".into(), current: true, translate_title: false },
            PatchRow { id: "patches/SMW/German.ips".into(), title: "German Translation".into(), meta: "IPS · Separate saves".into(), current: false, translate_title: false },
        ]);
        assert!(matches!(card.mode, Mode::Patch { sel: 1, .. }), "highlights currently active patch");
        // Paint the patch picker in both Normal and Large text without panic.
        let mut text = Text::new();
        for sz in [crate::type_scale::TextSize::Normal, crate::type_scale::TextSize::Large] {
            crate::type_scale::set(sz);
            let mut px = vec![0u32; 1240 * 1080];
            card.paint(&mut Canvas::new(&mut px, 1240, 1080), &mut text, None, None);
        }
        crate::type_scale::set(crate::type_scale::TextSize::Normal);
        // Move down to German Translation and press A -> emits Out::SetPatch.
        assert_eq!(card.press(Button::Down), Out::None);
        assert_eq!(card.press(Button::East), Out::SetPatch("patches/SMW/German.ips".into()));
        assert!(matches!(card.mode, Mode::View));
    }

    /// Renders real PNG screenshots of the Game Box and Game Card with the "Fan Edition" collector's
    /// banderole across Dark/Light themes, Normal/Large text sizes, and Barlow/Retro styles when
    /// `POCKETUI_DUMP_FAN_EDITION_DIR` is set. Always verifies visual pixel output in-memory.
    #[test]
    fn fan_edition_box_and_card_render_cleanly_in_dark_light_normal_large() {
        use crate::cabinet_art::{Look, Pic};
        use crate::media::{self, Medium};
        let dump_dir = std::env::var_os("POCKETUI_DUMP_FAN_EDITION_DIR").map(std::path::PathBuf::from);
        if let Some(dir) = &dump_dir {
            let _ = std::fs::create_dir_all(dir);
        }
        // Synthetic colourful cover image (warm SNES-like gradient with a bold emblem).
        let (cw, ch) = (260u32, 185u32);
        let mut cov_px = vec![0u32; (cw * ch) as usize];
        for y in 0..ch {
            for x in 0..cw {
                let r = 36 + (x * 120 / cw);
                let g = 62 + (y * 90 / ch);
                let b = 148 - (y * 70 / ch);
                cov_px[(y * cw + x) as usize] = (r << 16) | (g << 8) | b;
            }
        }
        let cover = std::rc::Rc::new(crate::image::Image { w: cw, h: ch, px: cov_px });
        let mut text = Text::new();
        let save_png = |dir: &std::path::Path, name: &str, w: u32, h: u32, px: &[u32]| {
            let rgb: Vec<u8> = px.iter().flat_map(|p| [(p >> 16) as u8, (p >> 8) as u8, *p as u8]).collect();
            let mut f = std::fs::File::create(dir.join(name)).unwrap();
            let mut enc = png::Encoder::new(&mut f, w, h);
            enc.set_color(png::ColorType::Rgb);
            enc.set_depth(png::BitDepth::Eight);
            enc.write_header().unwrap().write_image_data(&rgb).unwrap();
        };

        for (tname, blend) in [("dark", 0u8), ("light", 255u8)] {
            crate::palette::set_blend(blend);
            for (sname, scale) in [("normal", crate::type_scale::TextSize::Normal), ("large", crate::type_scale::TextSize::Large)] {
                crate::type_scale::set(scale);
                let (w, h) = (1280u32, 720u32);
                // 1. Game Card (with cover + obi banderole + Patch row).
                let mut d = data();
                d.title = "Super Mario World".into();
                d.system = "Super Nintendo".into();
                d.stripe = 0x5c5aa8;
                d.patch = Some("Kaizo Mario (+1)".into());
                d.fan_edition = true;
                d.rows = vec![CuratorRow { kind: RowKind::Patch, title: "Patch".into(), line: "Kaizo Mario (+1)".into() }];
                let mut card_with = Card::new(d.clone());
                let mut buf = vec![0u32; (w * h) as usize];
                card_with.paint(&mut Canvas::new(&mut buf, w, h), &mut text, Some(&cover), None);
                // Verify gold trim pixel appears on the rendered card.
                assert!(buf.iter().any(|&p| {
                    let (r, g, b) = ((p >> 16) & 0xff, (p >> 8) & 0xff, p & 0xff);
                    r > 190 && g > 140 && b < 110
                }), "Fan Edition gold trim missing on card ({tname}/{sname})");
                if let Some(dir) = &dump_dir {
                    save_png(dir, &format!("card-{tname}-{sname}.png"), w, h, &buf);
                }

                // 2. Game Card without cover (collector's pill badge).
                let mut card_nocov = Card::new(d.clone());
                let mut buf2 = vec![0u32; (w * h) as usize];
                card_nocov.paint(&mut Canvas::new(&mut buf2, w, h), &mut text, None, None);
                if let Some(dir) = &dump_dir {
                    save_png(dir, &format!("card-nocover-{tname}-{sname}.png"), w, h, &buf2);
                }

                // 3. Game Box front with real media::front + Fan Edition obi banderole.
                let m = Medium::Snes;
                let look = Look { color: 0x3b3d6b, plastic: 0x22232c, band: 0x5c5aa8, tape: false };
                let case_h = crate::game_box::case_height(w as i32, h as i32, m);
                let k = case_h as f32 / m.size().front_h.max(1) as f32;
                let mut front: Pic = media::front(&mut text, m, k, look, "Super Mario World", Some(&cover), None, "SNES");
                crate::fan_edition::on_front(&mut text, &mut front, media::label_rect(m, k));
                let mut card_box = Card::new(d);
                let mut bx = crate::game_box::BoxView::new();
                bx.snapshot_settle();
                card_box.boxed = Some(bx);
                let mut buf3 = vec![0u32; (w * h) as usize];
                let inputs = crate::game_box::Inputs {
                    medium: m, kind: m.game(), look, front: Some(&front), game: None, cover: Some(&cover),
                    console: None, back: None, back_zoom: None, moving: &[],
                };
                card_box.paint_box(&mut Canvas::new(&mut buf3, w, h), &mut text, &inputs, None);
                if let Some(dir) = &dump_dir {
                    save_png(dir, &format!("box-{tname}-{sname}.png"), w, h, &buf3);
                }
            }
        }
        // Also render Retro style (Dark Normal + Light Large) to verify Retro typography readability.
        crate::font_style::set(crate::font_style::FontStyle::Retro);
        for (tag, blend, scale) in [("dark-normal-retro", 0u8, crate::type_scale::TextSize::Normal), ("light-large-retro", 255u8, crate::type_scale::TextSize::Large)] {
            crate::palette::set_blend(blend);
            crate::type_scale::set(scale);
            let (w, h) = (1280u32, 720u32);
            let mut d = data();
            d.title = "Super Mario World".into();
            d.system = "Super Nintendo".into();
            d.stripe = 0x5c5aa8;
            d.patch = Some("Kaizo Mario (+1)".into());
            d.fan_edition = true;
            d.rows = vec![CuratorRow { kind: RowKind::Patch, title: "Patch".into(), line: "Kaizo Mario (+1)".into() }];
            let m = Medium::Snes;
            let look = Look { color: 0x3b3d6b, plastic: 0x22232c, band: 0x5c5aa8, tape: false };
            let case_h = crate::game_box::case_height(w as i32, h as i32, m);
            let k = case_h as f32 / m.size().front_h.max(1) as f32;
            let mut front: Pic = media::front(&mut text, m, k, look, "Super Mario World", Some(&cover), None, "SNES");
            crate::fan_edition::on_front(&mut text, &mut front, media::label_rect(m, k));
            let mut card_box = Card::new(d.clone());
            let mut bx = crate::game_box::BoxView::new();
            bx.snapshot_settle();
            card_box.boxed = Some(bx);
            let mut buf_b = vec![0u32; (w * h) as usize];
            let inputs = crate::game_box::Inputs {
                medium: m, kind: m.game(), look, front: Some(&front), game: None, cover: Some(&cover),
                console: None, back: None, back_zoom: None, moving: &[],
            };
            card_box.paint_box(&mut Canvas::new(&mut buf_b, w, h), &mut text, &inputs, None);
            if let Some(dir) = &dump_dir {
                save_png(dir, &format!("box-{tag}.png"), w, h, &buf_b);
            }
            let mut card_c = Card::new(d);
            let mut buf_c = vec![0u32; (w * h) as usize];
            card_c.paint(&mut Canvas::new(&mut buf_c, w, h), &mut text, Some(&cover), None);
            if let Some(dir) = &dump_dir {
                save_png(dir, &format!("card-{tag}.png"), w, h, &buf_c);
            }
        }
        crate::font_style::set(crate::font_style::FontStyle::Barlow);
        crate::palette::set_blend(0);
        crate::type_scale::set(crate::type_scale::TextSize::Normal);
    }
}
