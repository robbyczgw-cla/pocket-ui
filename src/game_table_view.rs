//! In-game table reader ("Manual & notes"): manual pages, local text guides, personal game notes, and companion QR.
//!
//! Reuses [`crate::manual_view::ManualView`] for scanned manuals and PDF guides, [`crate::setup::paint_keyboard_with`]
//! for on-screen note editing, and [`crate::kit::qr`] for the web companion link.
//!
//! Text guides are loaded on a background thread and wrapped lazily per visible source line so large walkthroughs
//! never block the UI thread when opening, switching guides, or toggling Normal/Large text.

use std::cell::Cell;
use std::path::PathBuf;
use std::sync::Arc;

use crate::game_table::{
    normalize_note, read_guide_text, wrap_guide, wrap_single_line, GuideFile, SessionUpdate, Tab, TableBundle, TableState,
};
use crate::gfx::Canvas;
use crate::image::Image;
use crate::keyboard::{Keyboard, Outcome};
use crate::kit::{self, BTN_PAD, FONT, PAD, PANEL_PAD, PANEL_R, ROW_FONT, SMALL};
use crate::manual_view::{self, ManualView};
use crate::pad::Button;
use crate::screenscraper::manual::Kept;
use crate::text::{Face, Text};
use crate::touch::{Gesture, HitMap};
use crate::type_scale;

/// Outcome of a button press inside [`TableView`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Nothing,
    /// Visual state changed (tab switch, scroll, page turn, zoom, typing); repaint.
    Changed,
    /// Active text guide changed and needs asynchronous loading on a background thread.
    LoadGuide(usize),
    /// The game note was changed and saved via the on-screen keyboard; persist state now and repaint.
    NoteSaved,
    /// Player closed the reader; persist bookmarks and return to the pause menu.
    Close,
}

/// Initial state of the Manual tab when opening [`TableView`].
#[derive(Clone, Debug)]
pub enum ManualInitial {
    None,
    Pages(Vec<Kept>),
    FetchingScreenScraper,
    PreparingLocalPdf,
    TooLarge,
}

/// Error returned when a background guide read cannot show the file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GuideLoadError {
    TooLarge,
    Failed,
}

/// Current loading/ready state of the active text guide.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GuideLoad {
    Empty,
    Loading,
    Ready(Vec<String>),
    TooLarge,
    Failed,
}

/// Runs `f` with translation disabled so game titles, guide text, notes and URLs paint verbatim.
fn as_is<R>(text: &mut Text, f: impl FnOnce(&mut Text) -> R) -> R {
    let was = text.translating();
    text.set_translate(false);
    let out = f(text);
    text.set_translate(was);
    out
}

pub struct TableView {
    pub title: String,
    pub tabs: Vec<Tab>,
    pub tab: Tab,
    pub manual: Option<ManualView>,
    pub guides: Vec<GuideFile>,
    pub guide_index: usize,
    guide_load: GuideLoad,
    /// Bumped every time a guide read is requested: a late answer for an earlier pick (A, then B, then A
    /// again) carries an older number and is dropped instead of replacing the newer read and its scroll.
    guide_request: u64,
    /// Per-source-line wrapped cache for the current `(content_w, font_px)`. Populated lazily on demand.
    wrap_cache: Vec<Option<Vec<String>>>,
    wrap_key: (i32, u32),
    /// 0-based logical line in the original text guide at the top of the viewport.
    pub guide_line: usize,
    /// 0-based visual sub-line within `guide_line` at the top of the viewport.
    guide_subline: usize,
    /// Visual lines to scroll once `paint_guide` has `&mut Text` available to wrap newly revealed lines.
    pending_scroll_delta: isize,
    visible_lines: Cell<usize>,
    pub note: String,
    note_scroll: usize,
    pub editing: Option<Keyboard>,
    /// Normalized single-line seed placed into the on-screen keyboard so closing without edits preserves `\n`.
    note_edit_seed: Option<String>,
    pub phone_url: Option<String>,
    /// True when the note was explicitly edited on the handheld.
    pub note_dirty: bool,
    manual_dirty: bool,
    guide_dirty: bool,
    tab_dirty: bool,
    /// Compatibility aggregate: true when any field changed on the handheld.
    pub dirty: bool,
}

impl TableView {
    /// Creates a table reader from a discovered [`TableBundle`] and initial manual state.
    /// Does not read guide files synchronously; call [`Self::active_guide_to_load`] to load on a worker thread.
    pub fn open(title: &str, bundle: TableBundle, manual_init: ManualInitial, phone_url: Option<String>) -> Self {
        let mut tabs = Vec::new();
        let manual = match manual_init {
            ManualInitial::Pages(pages) => {
                let mut v = ManualView::new(title, pages);
                v.jump_to(bundle.state.manual_page);
                tabs.push(Tab::Manual);
                Some(v)
            }
            ManualInitial::FetchingScreenScraper => {
                tabs.push(Tab::Manual);
                Some(ManualView::loading(title))
            }
            ManualInitial::PreparingLocalPdf => {
                tabs.push(Tab::Manual);
                Some(ManualView::preparing(title))
            }
            ManualInitial::TooLarge => {
                let mut v = ManualView::loading(title);
                v.failed("This manual is too large for the Pocket (max 16 MB).");
                tabs.push(Tab::Manual);
                Some(v)
            }
            ManualInitial::None => None,
        };

        let guides = bundle.text_guides;
        let mut guide_index = 0usize;
        let guide_load = if !guides.is_empty() {
            tabs.push(Tab::Guide);
            if let Some(saved_name) = bundle.state.active_guide.as_deref() {
                if let Some(idx) = guides.iter().position(|g| g.name == saved_name) {
                    guide_index = idx;
                }
            }
            if guides[guide_index].too_large {
                GuideLoad::TooLarge
            } else {
                GuideLoad::Loading
            }
        } else {
            GuideLoad::Empty
        };

        tabs.push(Tab::Notes);
        let phone_url = phone_url.filter(|u| !u.is_empty());
        if phone_url.is_some() {
            tabs.push(Tab::Phone);
        }

        let tab = bundle
            .state
            .active_tab
            .filter(|t| tabs.contains(t))
            .unwrap_or_else(|| tabs.first().copied().unwrap_or(Tab::Notes));

        TableView {
            title: title.to_string(),
            tabs,
            tab,
            manual,
            guides,
            guide_index,
            guide_load,
            guide_request: 0,
            wrap_cache: Vec::new(),
            wrap_key: (0, 0),
            guide_line: bundle.state.guide_line,
            guide_subline: 0,
            pending_scroll_delta: 0,
            visible_lines: Cell::new(12),
            note: bundle.state.note,
            note_scroll: 0,
            editing: None,
            note_edit_seed: None,
            phone_url,
            note_dirty: false,
            manual_dirty: false,
            guide_dirty: false,
            tab_dirty: false,
            dirty: false,
        }
    }

    /// Returns `(request, guide_index, path)` when the currently selected text guide needs asynchronous loading.
    /// Hand `request` and `guide_index` back to [`Self::set_guide_loaded`] with the result.
    pub fn active_guide_to_load(&self) -> Option<(u64, usize, PathBuf)> {
        if self.guide_load != GuideLoad::Loading {
            return None;
        }
        let g = self.guides.get(self.guide_index)?;
        (!g.too_large).then(|| (self.guide_request, self.guide_index, g.path.clone()))
    }

    /// Delivers the result of an asynchronous guide read. Ignores stale completions: another guide picked
    /// meanwhile, an older request for the same guide, or a guide that is no longer waiting for its text.
    pub fn set_guide_loaded(&mut self, request: u64, index: usize, result: Result<Vec<String>, GuideLoadError>) {
        if request != self.guide_request || index != self.guide_index || self.guide_load != GuideLoad::Loading {
            return;
        }
        match result {
            Ok(mut lines) => {
                if lines.is_empty() {
                    lines.push(String::new());
                }
                self.wrap_cache = vec![None; lines.len()];
                self.wrap_key = (0, 0);
                self.guide_line = self.guide_line.min(lines.len().saturating_sub(1));
                self.guide_subline = 0;
                self.pending_scroll_delta = 0;
                self.guide_load = GuideLoad::Ready(lines);
            }
            Err(GuideLoadError::TooLarge) => {
                self.wrap_cache.clear();
                self.guide_load = GuideLoad::TooLarge;
            }
            Err(GuideLoadError::Failed) => {
                self.wrap_cache.clear();
                self.guide_load = GuideLoad::Failed;
            }
        }
    }

    /// Loads the active guide synchronously (used only in snapshot mode and unit tests).
    pub fn load_active_guide_sync(&mut self) {
        let Some((request, index, path)) = self.active_guide_to_load() else { return };
        let res = match read_guide_text(&path) {
            Ok(text) => Ok(text.split('\n').map(str::to_string).collect()),
            Err(e) if e.to_string().contains("too large") => Err(GuideLoadError::TooLarge),
            Err(_) => Err(GuideLoadError::Failed),
        };
        self.set_guide_loaded(request, index, res);
    }

    /// Number of source lines currently wrapped in the lazy cache (for tests verifying windowed wrapping).
    pub fn cached_wrapped_source_lines(&self) -> usize {
        self.wrap_cache.iter().filter(|entry| entry.is_some()).count()
    }

    /// Sets loaded manual pages (after async fetch or local PDF extraction) and restores the saved page bookmark.
    pub fn set_manual_pages(&mut self, pages: Vec<Kept>, saved_page: usize) {
        if let Some(m) = self.manual.as_mut() {
            m.set_pages(pages);
            m.jump_to(saved_page);
        }
    }

    pub fn manual_failed(&mut self, why: &str) {
        if let Some(m) = self.manual.as_mut() {
            m.failed(why);
        }
    }

    pub fn manual_wanted(&self) -> Vec<(usize, PathBuf)> {
        self.manual.as_ref().map_or_else(Vec::new, ManualView::wanted)
    }

    pub fn manual_decoded(&mut self, index: usize, img: Arc<Image>) {
        if let Some(m) = self.manual.as_mut() {
            m.decoded(index, img);
        }
    }

    pub fn manual_broken_page(&mut self, index: usize) {
        if let Some(m) = self.manual.as_mut() {
            m.broken_page(index);
        }
    }

    /// Opens the on-screen keyboard directly on the Notes tab (e.g. for snapshots or direct note editing).
    pub fn start_note_edit(&mut self) {
        self.tab = Tab::Notes;
        let flat = self.note.replace('\n', " ");
        self.note_edit_seed = Some(normalize_note(&flat));
        self.editing = Some(Keyboard { text: flat, ..Keyboard::default() });
    }

    /// Switches directly to `tab` when it is present in this bundle.
    pub fn select_tab(&mut self, tab: Tab) -> bool {
        if self.tabs.contains(&tab) {
            self.tab = tab;
            self.tab_dirty = true;
            self.dirty = true;
            true
        } else {
            false
        }
    }

    /// Next tab in rotation, or None when only one tab exists.
    pub fn next_tab(&self) -> Option<Tab> {
        if self.tabs.len() <= 1 {
            return None;
        }
        let pos = self.tabs.iter().position(|t| *t == self.tab).unwrap_or(0);
        Some(self.tabs[(pos + 1) % self.tabs.len()])
    }

    /// Selective update describing only what changed on the handheld during this session.
    /// Fields not modified on the handheld stay `None` so edits from the web companion are preserved.
    pub fn session_update(&self) -> SessionUpdate {
        SessionUpdate {
            note: self.note_dirty.then(|| self.note.clone()),
            manual_page: self.manual_dirty.then(|| self.manual.as_ref().map_or(0, ManualView::page)),
            guide_line: self.guide_dirty.then_some(self.guide_line),
            active_guide: self.guide_dirty.then(|| self.guides.get(self.guide_index).map(|g| g.name.clone())),
            active_tab: self.tab_dirty.then_some(self.tab),
            ..SessionUpdate::default()
        }
    }

    /// Marks persisted changes clean and refreshes the in-memory note from the merged disk state.
    pub fn mark_saved(&mut self, merged: &TableState) {
        self.note = merged.note.clone();
        self.note_dirty = false;
        self.manual_dirty = false;
        self.guide_dirty = false;
        self.tab_dirty = false;
        self.dirty = false;
    }

    /// Builds a snapshot of the current [`TableState`].
    pub fn to_state(&self) -> TableState {
        TableState {
            version: crate::game_table::STATE_VERSION,
            note: self.note.clone(),
            manual_page: self.manual.as_ref().map_or(0, ManualView::page),
            guide_line: self.guide_line,
            active_guide: self.guides.get(self.guide_index).map(|g| g.name.clone()),
            active_tab: Some(self.tab),
            ..TableState::default()
        }
    }

    /// Handles a logical button press (`confirm` = A, `cancel` = B, `Button::North` = X).
    pub fn press(&mut self, b: Button, confirm: Button, cancel: Button) -> Action {
        if let Some(kb) = self.editing.as_mut() {
            return match kb.press(b) {
                Outcome::Editing => Action::Changed,
                Outcome::Cancelled => {
                    self.editing = None;
                    self.note_edit_seed = None;
                    Action::Changed
                }
                Outcome::Done(text) => {
                    let normalized = normalize_note(&text);
                    let unchanged = self.note_edit_seed.as_deref() == Some(normalized.as_str());
                    self.editing = None;
                    self.note_edit_seed = None;
                    if unchanged {
                        // Preserve any multi-line formatting (\n) when the user confirmed without editing.
                        return Action::Changed;
                    }
                    self.note = normalized;
                    self.note_scroll = 0;
                    self.note_dirty = true;
                    self.dirty = true;
                    Action::NoteSaved
                }
            };
        }

        // X cycles tabs when more than one tab is available.
        if b == Button::North {
            if let Some(next) = self.next_tab() {
                self.tab = next;
                self.tab_dirty = true;
                self.dirty = true;
                return Action::Changed;
            }
        }

        match self.tab {
            Tab::Manual => {
                let Some(m) = self.manual.as_mut() else {
                    return if b == cancel { Action::Close } else { Action::Nothing };
                };
                match m.press(b, confirm, cancel) {
                    manual_view::Action::Nothing => Action::Nothing,
                    manual_view::Action::Close => Action::Close,
                    manual_view::Action::Moved => {
                        self.manual_dirty = true;
                        self.dirty = true;
                        Action::Changed
                    }
                }
            }
            Tab::Guide => self.press_guide(b, confirm, cancel),
            Tab::Notes => self.press_notes(b, confirm, cancel),
            Tab::Map | Tab::Phone => {
                if b == cancel {
                    Action::Close
                } else {
                    Action::Nothing
                }
            }
        }
    }

    /// Attempts to step `delta` visual lines using already-cached wrap entries; returns any leftover delta
    /// that still needs `&mut Text` in `paint_guide` to wrap newly revealed source lines.
    fn step_cached(&mut self, delta: isize) -> isize {
        let total = match &self.guide_load {
            GuideLoad::Ready(lines) => lines.len(),
            _ => return 0,
        };
        if total == 0 || delta == 0 {
            return 0;
        }
        let mut rem = delta;
        while rem > 0 {
            let Some(Some(subs)) = self.wrap_cache.get(self.guide_line) else {
                break;
            };
            if self.guide_subline + 1 < subs.len() {
                self.guide_subline += 1;
                rem -= 1;
            } else if self.guide_line + 1 < total {
                self.guide_line += 1;
                self.guide_subline = 0;
                rem -= 1;
            } else {
                rem = 0;
                break;
            }
        }
        while rem < 0 {
            if self.guide_subline > 0 {
                self.guide_subline -= 1;
                rem += 1;
            } else if self.guide_line > 0 {
                let prev_idx = self.guide_line - 1;
                let Some(Some(prev_subs)) = self.wrap_cache.get(prev_idx) else {
                    break;
                };
                self.guide_line = prev_idx;
                self.guide_subline = prev_subs.len().saturating_sub(1);
                rem += 1;
            } else {
                rem = 0;
                break;
            }
        }
        rem
    }

    fn press_guide(&mut self, b: Button, confirm: Button, cancel: Button) -> Action {
        if b == cancel {
            return Action::Close;
        }
        if b == confirm && self.guides.len() > 1 {
            self.guide_index = (self.guide_index + 1) % self.guides.len();
            self.guide_request = self.guide_request.wrapping_add(1);
            self.wrap_cache.clear();
            self.wrap_key = (0, 0);
            self.guide_line = 0;
            self.guide_subline = 0;
            self.pending_scroll_delta = 0;
            self.guide_dirty = true;
            self.dirty = true;
            if self.guides[self.guide_index].too_large {
                self.guide_load = GuideLoad::TooLarge;
                return Action::Changed;
            }
            self.guide_load = GuideLoad::Loading;
            return Action::LoadGuide(self.guide_index);
        }
        if !matches!(self.guide_load, GuideLoad::Ready(_)) {
            return Action::Nothing;
        }
        let step_page = self.visible_lines.get().saturating_sub(1).max(1) as isize;
        let delta = match b {
            Button::Up => -1,
            Button::Down => 1,
            Button::L1 | Button::Left => -step_page,
            Button::R1 | Button::Right => step_page,
            _ => return Action::Nothing,
        };
        let before = (self.guide_line, self.guide_subline, self.pending_scroll_delta);
        if delta < 0 && self.guide_line == 0 && self.guide_subline == 0 && self.pending_scroll_delta <= 0 {
            return Action::Nothing;
        }
        let total = match &self.guide_load {
            GuideLoad::Ready(lines) => lines.len(),
            _ => 0,
        };
        if delta > 0 && self.guide_line + 1 >= total && self.wrap_cache.get(self.guide_line).and_then(|o| o.as_ref()).is_some_and(|subs| self.guide_subline + 1 >= subs.len()) && self.pending_scroll_delta >= 0 {
            return Action::Nothing;
        }
        let leftover = self.step_cached(delta);
        self.pending_scroll_delta = self.pending_scroll_delta.saturating_add(leftover);
        if (self.guide_line, self.guide_subline, self.pending_scroll_delta) != before {
            self.guide_dirty = true;
            self.dirty = true;
            Action::Changed
        } else {
            Action::Nothing
        }
    }

    fn press_notes(&mut self, b: Button, confirm: Button, cancel: Button) -> Action {
        if b == cancel {
            return Action::Close;
        }
        if b == confirm {
            self.start_note_edit();
            return Action::Changed;
        }
        match b {
            Button::Up if self.note_scroll > 0 => {
                self.note_scroll -= 1;
                Action::Changed
            }
            Button::Down => {
                self.note_scroll += 1;
                Action::Changed
            }
            _ => Action::Nothing,
        }
    }

    /// Touch input forwarded to the active manual view.
    pub fn touch(&mut self, gesture: Gesture, w: i32) -> Action {
        if self.editing.is_some() {
            return Action::Nothing;
        }
        if self.tab == Tab::Manual {
            if let Some(m) = self.manual.as_mut() {
                if m.touch(gesture, w) == manual_view::Action::Moved {
                    self.manual_dirty = true;
                    self.dirty = true;
                    return Action::Changed;
                }
            }
        }
        Action::Nothing
    }

    pub fn finger_down(&mut self) {
        if let Some(m) = self.manual.as_mut() {
            m.finger_down();
        }
    }

    /// Ensures the wrap cache matches `(max_w, font_px)` and returns the wrapped visual sub-lines for `src_idx`,
    /// wrapping ONLY `src_idx` on demand if not cached yet.
    fn ensure_line_wrapped<'a>(&'a mut self, src_idx: usize, text: &mut Text, max_w: i32) -> &'a [String] {
        if self.wrap_cache.get(src_idx).is_none_or(Option::is_none) {
            let raw = match &self.guide_load {
                GuideLoad::Ready(lines) => lines.get(src_idx).map(String::as_str).unwrap_or(""),
                _ => "",
            };
            let wrapped: Vec<String> = wrap_single_line(src_idx, raw, max_w, &mut |s| as_is(text, |t| t.width(Face::Body, SMALL, s)))
                .into_iter()
                .map(|w| w.text)
                .collect();
            if src_idx < self.wrap_cache.len() {
                self.wrap_cache[src_idx] = Some(wrapped);
            }
        }
        self.wrap_cache.get(src_idx).and_then(|o| o.as_deref()).unwrap_or(&[])
    }

    /// Computes the maximum valid top `(source_line, subline)` so the last screenful does not scroll past EOF.
    /// Wraps at most `visible` source lines at the end of the file.
    fn max_top_position(&mut self, text: &mut Text, max_w: i32, visible: usize) -> (usize, usize) {
        let total = match &self.guide_load {
            GuideLoad::Ready(lines) => lines.len(),
            _ => return (0, 0),
        };
        if total == 0 {
            return (0, 0);
        }
        let mut line = total - 1;
        let last_len = self.ensure_line_wrapped(line, text, max_w).len();
        let mut sub = last_len.saturating_sub(1);
        let mut back = visible.saturating_sub(1);
        while back > 0 {
            if sub > 0 {
                sub -= 1;
                back -= 1;
            } else if line > 0 {
                line -= 1;
                let plen = self.ensure_line_wrapped(line, text, max_w).len();
                sub = plen.saturating_sub(1);
                back -= 1;
            } else {
                break;
            }
        }
        (line, sub)
    }

    /// Settles wrap key changes, applies pending scroll steps lazily, clamps to EOF, and returns the visible lines.
    fn collect_visible_guide_lines(&mut self, text: &mut Text, max_w: i32, visible: usize) -> Vec<String> {
        let total = match &self.guide_load {
            GuideLoad::Ready(lines) => lines.len(),
            _ => return Vec::new(),
        };
        if total == 0 {
            return Vec::new();
        }
        let actual_px = type_scale::px(SMALL);
        if self.wrap_key != (max_w, actual_px) || self.wrap_cache.len() != total {
            self.wrap_cache = vec![None; total];
            self.wrap_key = (max_w, actual_px);
            self.guide_line = self.guide_line.min(total - 1);
            self.guide_subline = 0;
        }

        let mut delta = std::mem::take(&mut self.pending_scroll_delta);
        while delta > 0 {
            let cur_len = self.ensure_line_wrapped(self.guide_line, text, max_w).len();
            if self.guide_subline + 1 < cur_len {
                self.guide_subline += 1;
                delta -= 1;
            } else if self.guide_line + 1 < total {
                self.guide_line += 1;
                self.guide_subline = 0;
                delta -= 1;
            } else {
                break;
            }
        }
        while delta < 0 {
            if self.guide_subline > 0 {
                self.guide_subline -= 1;
                delta += 1;
            } else if self.guide_line > 0 {
                self.guide_line -= 1;
                let plen = self.ensure_line_wrapped(self.guide_line, text, max_w).len();
                self.guide_subline = plen.saturating_sub(1);
                delta += 1;
            } else {
                break;
            }
        }

        let (max_line, max_sub) = self.max_top_position(text, max_w, visible);
        if (self.guide_line, self.guide_subline) > (max_line, max_sub) {
            self.guide_line = max_line;
            self.guide_subline = max_sub;
        }

        let mut out = Vec::with_capacity(visible);
        let mut line = self.guide_line;
        let mut sub = self.guide_subline;
        while out.len() < visible && line < total {
            let subs = self.ensure_line_wrapped(line, text, max_w);
            if sub < subs.len() {
                out.push(subs[sub].clone());
                sub += 1;
            } else {
                line += 1;
                sub = 0;
            }
        }
        out
    }

    /// Paints the active tab (or note keyboard) over the full canvas.
    pub fn paint(&mut self, c: &mut Canvas, text: &mut Text, hits: &mut HitMap) {
        crate::palette::scoped(0, || {
            if self.editing.is_some() {
                self.paint_editor(c, text, hits);
                return;
            }
            if self.tab == Tab::Manual {
                let extra: Vec<(&'static str, &'static str)> = self.next_tab().map(|t| vec![("X", t.label())]).unwrap_or_default();
                if let Some(m) = self.manual.as_ref() {
                    m.paint_with_extra_hints(c, text, hits, &extra);
                }
                return;
            }
            c.clear(0x101010);
            let header_b = self.paint_header(c, text);
            match self.tab {
                Tab::Guide => self.paint_guide(c, text, hits, header_b),
                Tab::Notes => self.paint_notes(c, text, hits, header_b),
                Tab::Phone => self.paint_phone(c, text, hits, header_b),
                Tab::Manual | Tab::Map => {}
            }
        });
    }

    fn paint_editor(&self, c: &mut Canvas, text: &mut Text, hits: &mut HitMap) {
        let Some(kb) = self.editing.as_ref() else { return };
        c.clear(0x101010);
        let title_w = c.w - 2 * PAD;
        let (px, heading) = text.fit_sizes(Face::Title, &[FONT, ROW_FONT, SMALL], "Game note", title_w);
        text.draw(c, Face::Title, px, PAD, kit::header_title(c.h), 0xf4f4f6, &heading);
        crate::setup::paint_keyboard_with(c, text, kb, "Save");
        kit::pill_hints(c, text, hits, &[("A", "Type"), ("B", "Delete"), ("X", "Shift"), ("Y", "Symbols"), ("START", "Save")]);
    }

    /// Paints the header bar with the game title on the left and compact tab pills on the right.
    fn paint_header(&self, c: &mut Canvas, text: &mut Text) -> i32 {
        let top = kit::header_top(c.h);
        let pill_h = kit::header_pill(c.h);
        let bottom = kit::header_bottom(c.h);
        let tab_gap = 10;
        let pad_x = 20;

        // Measure all tab pills first; on tight screens or Large text, fall back to only the active tab pill.
        let measure_pills = |text: &mut Text, list: &[Tab]| -> Vec<(Tab, i32)> {
            list.iter().map(|&t| (t, text.width(Face::Body, SMALL, t.label()) + 2 * pad_x)).collect()
        };
        let mut pills = measure_pills(text, &self.tabs);
        let total_w = |p: &[(Tab, i32)]| -> i32 { p.iter().map(|(_, w)| *w).sum::<i32>() + tab_gap * (p.len().saturating_sub(1) as i32) };
        let max_pills_w = c.w * 52 / 100;
        if total_w(&pills) > max_pills_w {
            pills = measure_pills(text, &[self.tab]);
        }

        let pills_w = total_w(&pills);
        let mut x = c.w - PAD - pills_w;
        let title_room = (x - PAD - 24).max(120);

        let (tpx, fitted_title) = as_is(text, |t| t.fit_sizes(Face::Title, &[FONT, ROW_FONT, SMALL], &self.title, title_room));
        as_is(text, |t| {
            t.draw(c, Face::Title, tpx, PAD, top + pill_h / 2 + type_scale::mid(tpx), 0xf4f4f6, &fitted_title);
        });

        let mid_y = top + pill_h / 2 + type_scale::mid(SMALL);
        for (tab, w) in pills {
            let active = tab == self.tab;
            let bg = if active { 0xf4f4f6 } else { 0x24242a };
            let fg = if active { 0x101010 } else { 0xb4b4bc };
            c.round_rect(x, top, w, pill_h, pill_h / 2, bg);
            let lw = text.width(Face::Body, SMALL, tab.label());
            text.draw(c, Face::Body, SMALL, x + (w - lw) / 2, mid_y, fg, tab.label());
            x += w + tab_gap;
        }
        c.rect(PAD, bottom - 2, c.w - 2 * PAD, 2, 0x2c2c34);
        bottom
    }

    fn paint_centered_message(c: &mut Canvas, text: &mut Text, top: i32, bottom: i32, msg: &str) {
        let max_w = (c.w - 2 * PAD - 2 * BTN_PAD).max(160);
        let lines = text.wrap_prose(Face::Body, SMALL, msg, max_w);
        let line_h = type_scale::line(SMALL, 10);
        let mid_y = (top + bottom) / 2 + type_scale::mid(SMALL) - (lines.len() as i32 - 1) * line_h / 2;
        for (i, l) in lines.iter().enumerate() {
            let lw = text.width(Face::Body, SMALL, l);
            text.draw(c, Face::Body, SMALL, (c.w - lw) / 2, mid_y + i as i32 * line_h, 0xa8a8b2, l);
        }
    }

    fn paint_guide(&mut self, c: &mut Canvas, text: &mut Text, hits: &mut HitMap, header_b: i32) {
        let hint_top = kit::hint_bar_top(c.h);
        let mut body_top = header_b + 14;
        let body_bottom = hint_top - 14;
        let bar_w = 8;
        let content_x = PAD;
        let content_w = (c.w - 2 * PAD - bar_w - 18).max(160);

        // When multiple guides exist, show the active file name in a quiet sub-line.
        if self.guides.len() > 1 {
            if let Some(g) = self.guides.get(self.guide_index) {
                let sub_h = type_scale::line(SMALL, 6);
                let label = format!("{} ({} / {})", g.name, self.guide_index + 1, self.guides.len());
                let fitted = as_is(text, |t| t.fit(Face::Body, SMALL, &label, content_w));
                as_is(text, |t| {
                    t.draw(c, Face::Body, SMALL, content_x, body_top + type_scale::px(SMALL) as i32, 0xa8a8b2, &fitted);
                });
                body_top += sub_h + 6;
            }
        }

        let line_h = type_scale::line(SMALL, 10).max(18);
        let room_h = (body_bottom - body_top).max(line_h);
        let visible = ((room_h / line_h) as usize).max(1);
        self.visible_lines.set(visible);

        let mut progress_text: Option<String> = None;
        match &self.guide_load {
            GuideLoad::Loading => Self::paint_centered_message(c, text, body_top, body_bottom, "Loading…"),
            GuideLoad::TooLarge => {
                Self::paint_centered_message(c, text, body_top, body_bottom, "This guide is too large for the Pocket (max 1 MB).");
            }
            GuideLoad::Failed | GuideLoad::Empty => {
                Self::paint_centered_message(c, text, body_top, body_bottom, "Could not read this guide.");
            }
            GuideLoad::Ready(_) => {
                let rows = self.collect_visible_guide_lines(text, content_w, visible);
                let ascent = (type_scale::px(SMALL) as i32 * 4 / 5).max(12);
                for (row, line_text) in rows.iter().enumerate() {
                    if line_text.is_empty() {
                        continue;
                    }
                    let y = body_top + row as i32 * line_h + ascent;
                    if y > body_bottom {
                        break;
                    }
                    as_is(text, |t| {
                        t.draw(c, Face::Body, SMALL, content_x, y, 0xe8e8ee, line_text);
                    });
                }

                let total_src = match &self.guide_load {
                    GuideLoad::Ready(lines) => lines.len(),
                    _ => 0,
                };
                let (max_line, _) = self.max_top_position(text, content_w, visible);
                if max_line > 0 {
                    let track_x = c.w - PAD - bar_w;
                    let track_h = (body_bottom - body_top).max(24);
                    c.round_rect(track_x, body_top, bar_w, track_h, bar_w / 2, 0x26262d);
                    let thumb_h = ((track_h as usize * visible) / total_src.max(visible)).max(24) as i32;
                    let thumb_y = body_top + ((track_h - thumb_h) as usize * self.guide_line.min(max_line) / max_line.max(1)) as i32;
                    c.round_rect(track_x, thumb_y, bar_w, thumb_h, bar_w / 2, 0xa8a8b2);
                }
                let pct = if max_line == 0 { 100 } else { (self.guide_line * 100 / max_line).min(100) };
                progress_text = Some(format!("{} · {pct}%", self.guide_line + 1));
            }
        }

        let mut hints: Vec<(&'static str, &'static str)> = Vec::new();
        if matches!(self.guide_load, GuideLoad::Ready(_)) {
            hints.push(("L1/R1", "Page"));
            hints.push(("D-pad", "Scroll"));
        }
        if self.guides.len() > 1 {
            hints.push(("A", "Next guide"));
        }
        if let Some(next) = self.next_tab() {
            hints.push(("X", next.label()));
        }
        hints.push(("B", "Back"));
        let hints_x = kit::pill_hints(c, text, hits, &hints);

        if let Some(progress) = progress_text {
            let pw = text.width(Face::Body, SMALL, &progress);
            if PAD + pw + 24 < hints_x {
                text.draw(c, Face::Body, SMALL, PAD, kit::hint_bar_mid(c.h) + type_scale::mid(SMALL), 0xa8a8a8, &progress);
            }
        }
    }

    fn paint_notes(&mut self, c: &mut Canvas, text: &mut Text, hits: &mut HitMap, header_b: i32) {
        let hint_top = kit::hint_bar_top(c.h);
        let panel_x = PAD;
        let panel_y = header_b + 20;
        let panel_w = c.w - 2 * PAD;
        let panel_h = (hint_top - panel_y - 20).max(80);

        c.round_rect(panel_x, panel_y, panel_w, panel_h, PANEL_R, 0x30303a);
        c.round_rect(panel_x + 2, panel_y + 2, panel_w - 4, panel_h - 4, (PANEL_R - 2).max(2), 0x1a1a20);

        let inner_x = panel_x + PANEL_PAD;
        let inner_y = panel_y + 24;
        let inner_w = (panel_w - 2 * PANEL_PAD).max(120);
        let inner_h = (panel_h - 48).max(40);

        if self.note.trim().is_empty() {
            let msg = "No note yet. Press A to write one.";
            let lines = text.wrap_prose(Face::Body, SMALL, msg, inner_w);
            let line_h = type_scale::line(SMALL, 10);
            let first_y = panel_y + panel_h / 2 + type_scale::mid(SMALL) - (lines.len() as i32 - 1) * line_h / 2;
            for (i, l) in lines.iter().enumerate() {
                let lw = text.width(Face::Body, SMALL, l);
                text.draw(c, Face::Body, SMALL, panel_x + (panel_w - lw) / 2, first_y + i as i32 * line_h, 0xa8a8b2, l);
            }
        } else {
            let note_px = if type_scale::scaled() { SMALL } else { ROW_FONT };
            let lines = wrap_guide(&self.note, inner_w, |s| as_is(text, |t| t.width(Face::Body, note_px, s)));
            let line_h = type_scale::line(note_px, 12).max(20);
            let visible = ((inner_h / line_h) as usize).max(1);
            let max_scroll = lines.len().saturating_sub(visible);
            self.note_scroll = self.note_scroll.min(max_scroll);
            let ascent = (type_scale::px(note_px) as i32 * 4 / 5).max(14);
            let end = (self.note_scroll + visible).min(lines.len());
            for (i, line) in lines[self.note_scroll..end].iter().enumerate() {
                let y = inner_y + i as i32 * line_h + ascent;
                if y > panel_y + panel_h - 16 {
                    break;
                }
                as_is(text, |t| {
                    t.draw(c, Face::Body, note_px, inner_x, y, 0xf2f2f6, &line.text);
                });
            }
        }

        let edit_label = if self.note.trim().is_empty() { "Write note" } else { "Edit note" };
        let mut hints: Vec<(&'static str, &'static str)> = vec![("A", edit_label)];
        if let Some(next) = self.next_tab() {
            hints.push(("X", next.label()));
        }
        hints.push(("B", "Back"));
        kit::pill_hints(c, text, hits, &hints);
    }

    /// Computes exact phone-tab geometry so heading, prose, URL and QR code never touch the hint bar on any screen.
    fn paint_phone(&self, c: &mut Canvas, text: &mut Text, hits: &mut HitMap, header_b: i32) {
        let hint_top = kit::hint_bar_top(c.h);
        let body_top = header_b + 16;
        let body_bottom = hint_top - 12;
        let body_h = (body_bottom - body_top).max(120);
        let url = self.phone_url.as_deref().unwrap_or("");
        let line_h = type_scale::line(SMALL, 8);

        // Side-by-side on wide screens, stacked on square screens so text never crowds the QR code.
        let wide = c.w * 10 > c.h * 11;
        if wide {
            let qr_size = (body_h - 12).min(c.w * 36 / 100).min(420).max(96.min(body_h - 12));
            let qr_x = PAD + BTN_PAD;
            let qr_y = body_top + (body_h - qr_size) / 2;
            kit::qr(c, qr_x, qr_y, qr_size, url, 2, true);

            let tx = qr_x + qr_size + 40;
            let tw = (c.w - tx - PAD).max(140);
            let (hpx, heading) = text.fit_sizes(Face::Title, &[ROW_FONT, SMALL], "Open on your phone", tw);
            let (upx, fitted_url) = as_is(text, |t| t.fit_sizes(Face::Body, &[SMALL, 24, 20], url, tw));
            let body_lines = text.wrap_prose(Face::Body, SMALL, "Scan to read the manual, upload a guide or type notes on your phone.", tw);
            let head_h = type_scale::line(hpx, 12);
            let url_h = type_scale::line(upx, 6);
            let desc = (type_scale::px(upx) as i32 / 4).max(4);
            let full_h = head_h + body_lines.len() as i32 * line_h + 8 + url_h + desc;
            let shown_lines: &[String] = if full_h <= body_h { &body_lines } else { &[] };
            let total_h = head_h + if shown_lines.is_empty() { 4 } else { shown_lines.len() as i32 * line_h + 8 } + url_h + desc;

            let ascent = (type_scale::px(hpx) as i32 * 4 / 5).max(12);
            let mut y = body_top + ((body_h - total_h) / 2).max(0) + ascent;
            text.draw(c, Face::Title, hpx, tx, y, 0xf4f4f6, &heading);
            y += head_h;
            for l in shown_lines {
                text.draw(c, Face::Body, SMALL, tx, y, 0xb8b8c2, l);
                y += line_h;
            }
            y += if shown_lines.is_empty() { 4 } else { 8 };
            let url_y = y.min(body_bottom - desc);
            as_is(text, |t| {
                t.draw(c, Face::Body, upx, tx, url_y, 0xf4f4f6, &fitted_url);
            });
        } else {
            let tw = (c.w - 2 * PAD - 2 * BTN_PAD).max(160);
            let (hpx, heading) = text.fit_sizes(Face::Title, &[ROW_FONT, SMALL], "Open on your phone", tw);
            let (upx, fitted_url) = as_is(text, |t| t.fit_sizes(Face::Body, &[SMALL, 24, 20], url, tw));
            let body_lines = text.wrap_prose(Face::Body, SMALL, "Scan to read the manual, upload a guide or type notes on your phone.", tw);
            let head_h = type_scale::line(hpx, 10);
            let url_h = type_scale::line(upx, 6);
            let desc = (type_scale::px(upx) as i32 / 4).max(4);
            let gap = 18;
            let text_h_for = |n: usize| head_h + if n == 0 { 4 } else { n as i32 * line_h + 6 } + url_h + desc;

            // Keep prose when at least 140 px remain for the QR code; on tight square Large-text screens drop prose
            // rather than pushing the URL into the hint bar.
            let shown_lines: &[String] = if body_h - gap - text_h_for(body_lines.len()) >= 140 { &body_lines } else { &[] };
            let text_h = text_h_for(shown_lines.len());
            let avail_qr = (body_h - gap - text_h).max(0);
            let qr_size = avail_qr.min(c.w * 48 / 100).min(440);
            let total_h = qr_size + gap + text_h;
            let qr_y = body_top + ((body_h - total_h) / 2).max(0);
            if qr_size >= 64 {
                kit::qr(c, (c.w - qr_size) / 2, qr_y, qr_size, url, 2, true);
            }

            let ascent = (type_scale::px(hpx) as i32 * 4 / 5).max(12);
            let mut y = qr_y + qr_size + gap + ascent;
            let hw = text.width(Face::Title, hpx, &heading);
            text.draw(c, Face::Title, hpx, (c.w - hw) / 2, y, 0xf4f4f6, &heading);
            y += head_h;
            for l in shown_lines {
                let lw = text.width(Face::Body, SMALL, l);
                text.draw(c, Face::Body, SMALL, (c.w - lw) / 2, y, 0xb8b8c2, l);
                y += line_h;
            }
            y += if shown_lines.is_empty() { 4 } else { 6 };
            let url_y = y.min(body_bottom - desc);
            let uw = as_is(text, |t| t.width(Face::Body, upx, &fitted_url));
            as_is(text, |t| {
                t.draw(c, Face::Body, upx, (c.w - uw) / 2, url_y, 0xf4f4f6, &fitted_url);
            });
        }

        let mut hints: Vec<(&'static str, &'static str)> = Vec::new();
        if let Some(next) = self.next_tab() {
            hints.push(("X", next.label()));
        }
        hints.push(("B", "Back"));
        kit::pill_hints(c, text, hits, &hints);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::game_table::{apply_session_update, discover, load_state, save_state, MAX_GUIDE_TEXT_BYTES, TableState};

    #[test]
    fn table_view_restores_bookmarks_wraps_lazily_and_preserves_phone_notes() {
        let dir = crate::testutil::TestDir::new("game-table-view");
        let rom = dir.join("roms/snes/Chrono Trigger.sfc");
        std::fs::create_dir_all(rom.parent().unwrap()).unwrap();
        std::fs::write(&rom, b"rom").unwrap();
        let guide_path = dir.join("roms/snes/Chrono Trigger.txt");
        // 500 source lines to prove lazy windowed wrapping does NOT wrap the whole file on paint.
        let guide_body = (1..=500).map(|i| format!("Line {i}: explore Guardia Forest carefully before visiting Leene Square.")).collect::<Vec<_>>().join("\n");
        std::fs::write(&guide_path, &guide_body).unwrap();

        save_state(
            &dir,
            "snes",
            &rom,
            &TableState {
                version: 1,
                note: "Visit Melchior\nBuy the Lode Sword".into(),
                manual_page: 0,
                guide_line: 10,
                active_guide: None,
                active_tab: Some(Tab::Guide),
                ..TableState::default()
            },
        )
        .unwrap();

        let bundle = discover(&dir, "snes", &rom, "en", false);
        let mut view = TableView::open("Chrono Trigger", bundle, ManualInitial::None, Some("http://192.0.2.10/table".into()));
        assert_eq!(view.tab, Tab::Guide);
        assert_eq!(view.tabs, vec![Tab::Guide, Tab::Notes, Tab::Phone]);
        // Opening must NOT have read the file synchronously.
        assert!(view.active_guide_to_load().is_some());
        view.load_active_guide_sync();
        assert!(view.active_guide_to_load().is_none());

        let mut text = Text::new();
        let mut hits = HitMap::default();
        let prev_size = type_scale::get();
        for (w, h) in [(1280u32, 960u32), (1440, 1440), (1280, 720)] {
            for large in [false, true] {
                type_scale::set(if large { crate::text_size::TextSize::Large } else { crate::text_size::TextSize::Normal });
                let mut buf = vec![0u32; (w * h) as usize];
                let mut c = Canvas::new(&mut buf, w, h);
                view.paint(&mut c, &mut text, &mut hits);
                assert!(
                    view.cached_wrapped_source_lines() < 120,
                    "{w}x{h} large={large}: lazy wrapping must only wrap visible/EOF window, wrapped {}",
                    view.cached_wrapped_source_lines()
                );
                for entry in view.wrap_cache.iter().flatten() {
                    for line in entry {
                        let lw = as_is(&mut text, |t| t.width(Face::Body, SMALL, line));
                        assert!(lw <= w as i32 - 2 * PAD, "{w}x{h} large={large}: guide line overflowed: {:?}", line);
                    }
                }
            }
        }
        type_scale::set(prev_size);

        // Simulate phone editing the note while the reader is open.
        let mut disk = load_state(&dir, "snes", &rom);
        disk.note = "Phone edit line 1\nPhone edit line 2".into();
        save_state(&dir, "snes", &rom, &disk).unwrap();

        // Scroll down on the handheld (note NOT edited).
        let before = view.to_state().guide_line;
        assert_eq!(view.press(Button::Down, Button::East, Button::South), Action::Changed);
        assert!(view.to_state().guide_line >= before);
        assert!(!view.note_dirty);

        // Applying session update on close must preserve the phone note AND save the new guide bookmark.
        let merged = apply_session_update(&dir, "snes", &rom, &view.session_update()).unwrap();
        assert_eq!(merged.note, "Phone edit line 1\nPhone edit line 2");
        assert_eq!(merged.guide_line, view.guide_line);
        view.mark_saved(&merged);

        // Open Notes keyboard and press START without editing: multi-line phone note must keep its '\n'.
        assert_eq!(view.press(Button::North, Button::East, Button::South), Action::Changed);
        assert_eq!(view.tab, Tab::Notes);
        assert_eq!(view.press(Button::East, Button::East, Button::South), Action::Changed);
        assert_eq!(view.press(Button::Start, Button::East, Button::South), Action::Changed);
        assert_eq!(view.note, "Phone edit line 1\nPhone edit line 2");
        assert!(!view.note_dirty);

        // Actually type a character and save with START: now NoteSaved fires and updates disk.
        assert_eq!(view.press(Button::East, Button::East, Button::South), Action::Changed);
        assert_eq!(view.press(Button::East, Button::East, Button::South), Action::Changed);
        assert_eq!(view.press(Button::Start, Button::East, Button::South), Action::NoteSaved);
        assert!(view.note_dirty);

        // B closes cleanly.
        assert_eq!(view.press(Button::South, Button::East, Button::South), Action::Close);
    }

    #[test]
    fn late_guide_read_for_an_earlier_pick_never_replaces_the_newer_one() {
        let dir = crate::testutil::TestDir::new("game-table-guide-request");
        let rom = dir.join("roms/snes/Secret of Mana.sfc");
        std::fs::create_dir_all(rom.parent().unwrap()).unwrap();
        std::fs::write(&rom, b"rom").unwrap();
        std::fs::write(dir.join("roms/snes/Secret of Mana.txt"), "Guide A\nline 2\nline 3").unwrap();
        std::fs::write(dir.join("roms/snes/Secret of Mana.md"), "Guide B").unwrap();
        save_state(&dir, "snes", &rom, &TableState { active_tab: Some(Tab::Guide), ..TableState::default() }).unwrap();

        let mut view = TableView::open("Secret of Mana", discover(&dir, "snes", &rom, "en", false), ManualInitial::None, None);
        assert_eq!(view.tab, Tab::Guide);
        assert_eq!(view.guides.len(), 2);
        let (first, a, _) = view.active_guide_to_load().unwrap();

        // A, then B, then A again before the first read of A answers.
        assert!(matches!(view.press(Button::East, Button::East, Button::South), Action::LoadGuide(_)));
        assert!(matches!(view.press(Button::East, Button::East, Button::South), Action::LoadGuide(_)));
        let (latest, again, _) = view.active_guide_to_load().unwrap();
        assert_eq!(again, a, "back on guide A");
        assert_ne!(latest, first, "the second pick of A is a new request");

        // The late answer of the first read must not land: the newer read is still on its way.
        view.set_guide_loaded(first, a, Ok(vec!["stale A".into()]));
        assert_eq!(view.guide_load, GuideLoad::Loading, "a stale answer for an earlier pick is dropped");

        view.set_guide_loaded(latest, a, Ok(vec!["fresh A".into(), "line 2".into(), "line 3".into()]));
        assert_eq!(view.guide_load, GuideLoad::Ready(vec!["fresh A".into(), "line 2".into(), "line 3".into()]));

        // The player scrolls; a duplicate answer arriving afterwards changes neither text nor place.
        view.guide_line = 2;
        view.set_guide_loaded(latest, a, Ok(vec!["dup".into()]));
        assert_eq!(view.guide_line, 2, "scroll position survives a late duplicate");
        assert!(matches!(&view.guide_load, GuideLoad::Ready(lines) if lines[0] == "fresh A"));
    }

    #[test]
    fn oversized_guide_shows_message_instead_of_vanishing() {
        let dir = crate::testutil::TestDir::new("game-table-oversized");
        let rom = dir.join("roms/gba/Mother 3.gba");
        std::fs::create_dir_all(rom.parent().unwrap()).unwrap();
        std::fs::write(&rom, b"rom").unwrap();
        std::fs::write(dir.join("roms/gba/Mother 3.txt"), vec![b'x'; (MAX_GUIDE_TEXT_BYTES + 32) as usize]).unwrap();

        let bundle = discover(&dir, "gba", &rom, "en", false);
        assert!(bundle.has_text_guide());
        let mut view = TableView::open("Mother 3", bundle, ManualInitial::TooLarge, None);
        assert!(view.tabs.contains(&Tab::Guide));
        assert!(view.tabs.contains(&Tab::Manual));
        assert!(view.active_guide_to_load().is_none(), "oversized guide must not be read into memory");

        let mut text = Text::new();
        let mut hits = HitMap::default();
        view.select_tab(Tab::Guide);
        let mut buf = vec![0u32; 1280 * 720];
        let mut c = Canvas::new(&mut buf, 1280, 720);
        view.paint(&mut c, &mut text, &mut hits);
        let lit = buf.iter().filter(|&&px| px != 0x101010).count();
        assert!(lit > 1000, "oversized guide tab must paint an explanatory message");
    }

    #[test]
    fn table_view_fits_all_languages_and_resolutions_in_normal_and_large_text_including_phone_qr() {
        let dir = crate::testutil::TestDir::new("game-table-fit");
        let rom = dir.join("roms/gba/Advance Wars (USA).gba");
        std::fs::create_dir_all(rom.parent().unwrap()).unwrap();
        std::fs::write(&rom, b"rom").unwrap();
        let guide = "Chapter 1: Orange Star\n\nMove infantry onto cities first to capture income quickly.\n======================================================================\nEnd of chapter.\n";
        std::fs::write(dir.join("roms/gba/Advance Wars (USA).txt"), guide).unwrap();
        save_state(
            &dir,
            "gba",
            &rom,
            &TableState {
                version: 1,
                note: "Capture the airport on turn 3 before Grit moves.".into(),
                manual_page: 0,
                guide_line: 0,
                active_guide: None,
                active_tab: Some(Tab::Guide),
                ..TableState::default()
            },
        )
        .unwrap();

        let bundle = discover(&dir, "gba", &rom, "en", false);
        let mut view = TableView::open("Advance Wars: Dual Strike", bundle, ManualInitial::None, Some("http://192.168.1.42/table".into()));
        view.load_active_guide_sync();

        let mut text = Text::new();
        let mut hits = HitMap::default();
        let prev_size = type_scale::get();
        let prev_lang = crate::i18n::current();

        for lang in crate::i18n::Lang::ALL {
            crate::i18n::set(lang);
            for (w, h) in [(1280u32, 960u32), (1440, 1440), (1280, 720), (1920, 1080)] {
                let panel_factor = type_scale::wide_page(w as i32, h as i32);
                let _panel = type_scale::panel(panel_factor);
                for large in [false, true] {
                    type_scale::set(if large { crate::text_size::TextSize::Large } else { crate::text_size::TextSize::Normal });
                    for tab in [Tab::Guide, Tab::Notes, Tab::Phone] {
                        view.select_tab(tab);
                        let mut buf = vec![0u32; (w * h) as usize];
                        {
                            let mut c = Canvas::new(&mut buf, w, h);
                            view.paint(&mut c, &mut text, &mut hits);
                        }
                        if tab == Tab::Guide {
                            for entry in view.wrap_cache.iter().flatten() {
                                for line in entry {
                                    let lw = as_is(&mut text, |t| t.width(Face::Body, SMALL, line));
                                    assert!(lw <= w as i32 - 2 * PAD, "{lang:?} {w}x{h} large={large}: guide overflow {:?}", line);
                                }
                            }
                        }
                        if tab == Tab::Phone {
                            // Verify QR painted cleanly AND the strip just above the hint bar has no overlapping URL pixels.
                            let white = buf.iter().filter(|&&px| px == 0xffffff).count();
                            assert!(white > 2500, "{lang:?} {w}x{h} large={large}: QR code must be visible ({white} px)");
                            let hint_top = kit::hint_bar_top(h as i32) as usize;
                            // Row `hint_top - 4` sits in the 12 px safety buffer between body_bottom and the hint bar.
                            let guard_row = &buf[(hint_top - 4) * w as usize..(hint_top - 3) * w as usize];
                            let leaked = guard_row.iter().filter(|&&px| px != 0x101010).count();
                            assert_eq!(leaked, 0, "{lang:?} {w}x{h} large={large}: Phone tab text overlapped the hint-bar margin ({leaked} px)");
                        }
                    }
                }
            }
        }
        crate::i18n::set(prev_lang);
        type_scale::set(prev_size);
    }
}
