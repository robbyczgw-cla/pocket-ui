//! Part of the pocket-ui binary: Settings › System › Artwork storage (Android's handheld view only).
//!
//! Where the downloaded artwork is kept (`pocket_ui::media_place`): internal storage, as always, or a removable card's
//! `pocket-ui-media` folder, so a big library's box art, game pictures and manuals don't fill a small internal storage.
//! Saves, save states and settings always stay inside the app.
//!
//! Left/Right picks the place, A moves the artwork there on a thread: every file is copied and checked first, then the
//! place switches and only then are the originals removed. Too little room, a failed write or B (stop) leave everything
//! where it was. A card taken out later shows placeholders until it is back (`media_place::dir`); the shelf looks again
//! when it comes back (`media_place_tick`).

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use pocket_ui::gfx::Canvas;
use pocket_ui::media_place::{self as place, MoveError};
use pocket_ui::pad::Button;
use pocket_ui::palette::*;
use pocket_ui::text::Face;
use pocket_ui::touch::Area;

use super::{App, SettingsPage, UserEvent, CANCEL, CONFIRM, NU_BTN_PAD, NU_PAD, NU_SMALL};

pub(crate) const SETTINGS_NAME: &str = "Artwork storage";
pub(crate) const SETTINGS_LINE: &str = "Keep box art and manuals on internal storage or a memory card.";

pub(crate) const ROW_PLACE: &str = "Keep artwork on";
pub(crate) const INTERNAL: &str = "Internal storage";
pub(crate) const ROW_ART: &str = "Artwork";
pub(crate) const ROW_FREE_INSIDE: &str = "Free on internal storage";
pub(crate) const ROW_FREE_CARD: &str = "Free on the microSD card";
pub(crate) const NOT_INSERTED: &str = "Not inserted";
pub(crate) const CARD: &str = "microSD card";
pub(crate) const ABOUT_INTERNAL: &str = "Box art, game pictures and manuals use {s} of internal storage. A microSD card can hold them instead.";
pub(crate) const ABOUT_CARD: &str = "Box art, game pictures and manuals use {s} on the microSD card, in pocket-ui-media.";
pub(crate) const STAY: &str = "Saves and settings always stay on internal storage.";
pub(crate) const TO_CARD: &str = "Press A to move your artwork ({s}) to the microSD card.";
pub(crate) const TO_INTERNAL: &str = "Press A to move your artwork ({s}) back to internal storage.";
pub(crate) const NO_CARD: &str = "No microSD card found. Insert one to keep your artwork there.";
pub(crate) const NO_ACCESS: &str = "Allow access to all files in Android settings to keep your artwork on a microSD card.";
pub(crate) const CARD_OUT: &str = "The microSD card is not inserted. Your box art shows again when you put it back.";
pub(crate) const MOVING: &str = "Moving your artwork: {s} of {s2}.";
pub(crate) const MOVING_STOP: &str = "B stops and keeps everything where it was.";
pub(crate) const DONE_CARD: &str = "Done. Your artwork is on the microSD card now, and {s} of internal storage is free again.";
pub(crate) const DONE_CARD_SHORT: &str = "Done. Your artwork is on the microSD card now.";
pub(crate) const DONE_INTERNAL: &str = "Done. Your artwork is back on internal storage.";
pub(crate) const NO_ROOM: &str = "Not enough room: your artwork needs {s} and only {s2} is free. Nothing was moved.";
pub(crate) const STOPPED: &str = "Stopped. Your artwork stays where it was.";
pub(crate) const FAILED: &str = "The move didn't finish, so your artwork stays where it was. Check the card and try again.";

/// Where the artwork goes.
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub(crate) enum Target {
    #[default]
    Internal,
    /// A card by its volume name under `/storage`, or its whole path when it is mounted elsewhere.
    Card(String),
}

#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub(crate) enum Step {
    #[default]
    Rest,
    /// (bytes done, bytes in all).
    Moving(u64, u64),
    /// What happened last; it stays until the page is opened again.
    Said(String),
}

/// What the thread tells the App.
#[derive(Debug)]
pub(crate) enum Event {
    /// The artwork's size where it is now, and the room free inside and on the card the page talks about.
    /// `art`: None when the place can't be read.
    Measured { art: Option<u64>, internal_free: Option<u64>, card_free: Option<u64> },
    Progress(u64, u64),
    /// The move ended: where the artwork is now, and the sentence for it.
    Done(Target, String),
}

#[derive(Default)]
pub(crate) struct MediaPlaceUi {
    /// Where the artwork is.
    pub(crate) current: Target,
    /// What the row shows (Left/Right); A moves there when it differs.
    pub(crate) pending: Target,
    /// The cards found when the page opened.
    pub(crate) cards: Vec<String>,
    /// The current card is mounted (always true for Internal storage).
    pub(crate) here: bool,
    /// Android lets the app write to a card's folders (`MANAGE_EXTERNAL_STORAGE`).
    pub(crate) access: bool,
    /// The artwork's size where it is, once measured.
    pub(crate) size: Option<u64>,
    /// Free room on internal storage and on the card (the current one, else the first found), once measured.
    pub(crate) internal_free: Option<u64>,
    pub(crate) card_free: Option<u64>,
    pub(crate) step: Step,
    stop: Arc<AtomicBool>,
    open: bool,
    /// Whether the card was there at the last look (`media_place_tick`).
    pub(crate) seen_here: Option<bool>,
}

fn size_text(bytes: Option<u64>) -> String {
    bytes.map_or_else(|| "…".to_string(), pocket_ui::storage::size_localized)
}

impl MediaPlaceUi {
    pub(crate) fn moving(&self) -> bool {
        matches!(self.step, Step::Moving(..))
    }

    /// The places the row steps through: Internal storage, every card found, and the current card while it is out.
    pub(crate) fn choices(&self) -> Vec<Target> {
        let mut out = vec![Target::Internal];
        if self.access {
            out.extend(self.cards.iter().map(|c| Target::Card(c.clone())));
        }
        if !out.contains(&self.current) {
            out.push(self.current.clone());
        }
        out
    }

    /// There is somewhere else to choose: without a card (or without access to it) Left/Right does nothing, so the page
    /// offers nothing to change.
    pub(crate) fn has_choice(&self) -> bool {
        self.choices().len() > 1
    }

    pub(crate) fn label(&self, t: &Target) -> String {
        let tr = pocket_ui::i18n::tr;
        match t {
            Target::Internal => tr(INTERNAL),
            Target::Card(_) if self.cards.len() <= 1 => tr(CARD),
            Target::Card(id) => tr(&format!("microSD card ({id})")),
        }
    }

    /// The lines under the choice: what the artwork takes, and the room on each side (English names; values measured
    /// on a thread, "…" until then). The card's line only where there is a card to talk about.
    pub(crate) fn info_rows(&self) -> Vec<(&'static str, String)> {
        let mut out = vec![(ROW_ART, size_text(self.size)), (ROW_FREE_INSIDE, size_text(self.internal_free))];
        let card_current = matches!(self.current, Target::Card(_));
        if card_current && !self.here {
            out.push((ROW_FREE_CARD, pocket_ui::i18n::tr(NOT_INSERTED)));
        } else if card_current || (self.access && !self.cards.is_empty()) {
            out.push((ROW_FREE_CARD, size_text(self.card_free)));
        }
        out
    }

    pub(crate) fn step_choice(&mut self, forward: bool) {
        let choices = self.choices();
        let n = choices.len();
        let at = choices.iter().position(|c| *c == self.pending).unwrap_or(0);
        self.pending = choices[if forward { (at + 1) % n } else { (at + n - 1) % n }].clone();
        if matches!(self.step, Step::Said(_)) {
            self.step = Step::Rest;
        }
    }

    pub(crate) fn value(&self) -> String {
        match self.step {
            Step::Moving(done, all) => format!("{} %", (done * 100).checked_div(all).unwrap_or(0).min(100)),
            _ => self.label(&self.pending),
        }
    }

    /// The words under the row, translated; each one a line of its own.
    pub(crate) fn words(&self) -> Vec<String> {
        let tr = pocket_ui::i18n::tr;
        let size = size_text(self.size);
        match &self.step {
            Step::Moving(done, all) => vec![
                tr(&MOVING.replace("{s2}", &pocket_ui::storage::size_localized(*all)).replace("{s}", &pocket_ui::storage::size_localized(*done))),
                tr(MOVING_STOP),
            ],
            Step::Said(s) => vec![tr(s)],
            Step::Rest if self.pending != self.current => match self.pending {
                Target::Internal => vec![tr(&TO_INTERNAL.replace("{s}", &size)), tr(STAY)],
                Target::Card(_) => vec![tr(&TO_CARD.replace("{s}", &size)), tr(STAY)],
            },
            Step::Rest => match self.current {
                Target::Card(_) if !self.here => vec![tr(CARD_OUT)],
                Target::Card(_) => vec![tr(&ABOUT_CARD.replace("{s}", &size)), tr(STAY)],
                Target::Internal if !self.access => vec![tr(&ABOUT_INTERNAL.replace("{s}", &size)), tr(NO_ACCESS)],
                Target::Internal if self.cards.is_empty() => vec![tr(&ABOUT_INTERNAL.replace("{s}", &size)), tr(NO_CARD)],
                Target::Internal => vec![tr(&ABOUT_INTERNAL.replace("{s}", &size)), tr(STAY)],
            },
        }
    }
}

/// What a press asks of the App.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Press {
    Nothing,
    Close,
    Step(bool),
    Move,
    Stop,
}

impl MediaPlaceUi {
    pub(crate) fn press(&self, b: pocket_ui::pad::Button, confirm: pocket_ui::pad::Button, cancel: pocket_ui::pad::Button) -> Press {
        use pocket_ui::pad::Button;
        match b {
            b if b == cancel && self.moving() => Press::Stop,
            b if b == cancel => Press::Close,
            _ if self.moving() => Press::Nothing,
            Button::Left | Button::Right if self.has_choice() => Press::Step(b == Button::Right),
            b if b == confirm && self.pending != self.current => Press::Move,
            b if b == confirm && self.has_choice() => Press::Step(true),
            _ => Press::Nothing,
        }
    }
}

/// Whether Android lets the app reach a card's folders directly (`MANAGE_EXTERNAL_STORAGE`).
fn has_files_access() -> bool {
    #[cfg(all(target_os = "android", feature = "handheld"))]
    {
        pocket_ui::platform::android::strings("filesAccess", &[]).unwrap_or_default() == "true"
    }
    #[cfg(not(all(target_os = "android", feature = "handheld")))]
    {
        !(super::test_driver_dir().is_some() && std::env::var_os("POCKETUI_ANDROID_FILES_DENIED").is_some_and(|v| v == "1"))
    }
}

/// Root of Android's storage volumes (`/storage`).
pub(crate) fn storage_root() -> PathBuf {
    #[cfg(target_os = "android")]
    {
        PathBuf::from("/storage")
    }
    #[cfg(not(target_os = "android"))]
    {
        std::env::var_os("POCKETUI_ANDROID_STORAGE").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("/storage"))
    }
}

/// Measures on its thread what the page shows: the artwork where it is, and the free room inside and on the card.
fn measure(proxy: winit::event_loop::EventLoopProxy<UserEvent>, data: PathBuf, card: Option<PathBuf>) {
    std::thread::spawn(move || {
        let art = place::size(&place::dir(&data));
        let internal_free = place::free_bytes(&data);
        let card_free = card.filter(|c| place::card_here(c)).and_then(|c| place::free_bytes(&c));
        let _ = proxy.send_event(UserEvent::MediaPlace(Event::Measured { art, internal_free, card_free }));
    });
}

/// The card the page's free room is about: the current one, else the first found.
fn card_of(ui: &MediaPlaceUi, storage: &std::path::Path) -> Option<PathBuf> {
    match &ui.current {
        Target::Card(id) => Some(storage.join(id)),
        Target::Internal => ui.cards.first().map(|id| storage.join(id)),
    }
}

/// Where the artwork of `data` is now, as the page names it.
fn current_target(data: &std::path::Path) -> Target {
    match place::Prefs::load(data).card {
        Some(id) => Target::Card(id),
        None => Target::Internal,
    }
}

impl App {
    pub(crate) fn open_media_place(&mut self) -> Option<SettingsPage> {
        let data = self.data_dir.clone();
        place::recheck(&data);
        let ui = &mut self.media_place;
        ui.access = has_files_access();
        ui.cards = place::cards(&storage_root()).into_iter().map(|c| c.id).collect();
        if !ui.moving() {
            ui.current = current_target(&data);
            ui.pending = ui.current.clone();
            ui.step = Step::Rest;
        }
        ui.here = !matches!(place::state(&data), place::State::Card { here: false, .. });
        ui.open = true;
        if !ui.moving() {
            (ui.size, ui.internal_free, ui.card_free) = (None, None, None);
            let card = card_of(ui, &storage_root());
            measure(self.proxy.clone(), data, card);
        }
        Some(SettingsPage::MediaPlace)
    }

    pub(crate) fn media_place_input(&mut self, b: pocket_ui::pad::Button) -> Option<SettingsPage> {
        match self.media_place.press(b, CONFIRM, CANCEL) {
            Press::Nothing => {}
            Press::Close => {
                self.media_place.open = false;
                return Some(SettingsPage::List(super::settings_row(SETTINGS_NAME)));
            }
            Press::Stop => self.media_place.stop.store(true, Ordering::SeqCst),
            Press::Step(forward) => self.media_place.step_choice(forward),
            Press::Move => self.media_place_start(),
        }
        Some(SettingsPage::MediaPlace)
    }

    fn media_place_start(&mut self) {
        let data = self.data_dir.clone();
        let storage = storage_root();
        let ui = &mut self.media_place;
        if matches!(ui.current, Target::Card(_)) && !ui.here {
            ui.step = Step::Said(CARD_OUT.into());
            return;
        }
        let target = ui.pending.clone();
        ui.stop = Arc::default();
        ui.step = Step::Moving(0, ui.size.unwrap_or(0));
        let (proxy, stop) = (self.proxy.clone(), ui.stop.clone());
        let from = place::dir(&data);
        println!("artwork: moving from {} to {target:?}", from.display());
        std::thread::spawn(move || {
            let (target, said) = move_artwork(&data, &storage, &from, target, &stop, &|done, all| {
                let _ = proxy.send_event(UserEvent::MediaPlace(Event::Progress(done, all)));
            });
            let _ = proxy.send_event(UserEvent::MediaPlace(Event::Done(target, said)));
        });
    }

    pub(crate) fn media_place_event(&mut self, event: Event) {
        match event {
            Event::Measured { art, internal_free, card_free } => {
                if !self.media_place.moving() {
                    let ui = &mut self.media_place;
                    (ui.size, ui.internal_free, ui.card_free) = (art, internal_free, card_free);
                }
            }
            Event::Progress(done, all) => {
                if self.media_place.moving() {
                    self.media_place.step = Step::Moving(done, all);
                }
            }
            Event::Done(target, said) => {
                println!("artwork: {said}");
                let ui = &mut self.media_place;
                let moved = ui.current != target;
                ui.current = target.clone();
                ui.pending = target;
                ui.here = true;
                ui.step = Step::Said(said.clone());
                if !ui.open {
                    self.toast = Some((pocket_ui::i18n::tr(&said), std::time::Instant::now()));
                }
                if moved {
                    self.media_place_reload();
                }
                if self.media_place.open {
                    let card = card_of(&self.media_place, &storage_root());
                    measure(self.proxy.clone(), self.data_dir.clone(), card);
                }
            }
        }
        self.request_redraw();
    }

    /// The pictures are somewhere else now (moved, or the card went or came): every cover and picture is looked up again.
    fn media_place_reload(&mut self) {
        self.covers.clear();
        self.pictures_changed();
        self.cabinet.covers_changed();
        self.look_previews = None;
    }

    /// From the event loop: a card with the artwork taken out or put back is noticed (one look every
    /// `media_place::RECHECK` at most) and the shelf looks for its pictures again.
    pub(crate) fn media_place_tick(&mut self) {
        let here = match place::state(&self.data_dir) {
            place::State::Internal => return,
            place::State::Card { here, .. } => here,
        };
        if self.media_place.seen_here.replace(here).is_some_and(|was| was != here) {
            println!("artwork: the card is {}", if here { "back" } else { "out" });
            self.media_place.here = here;
            self.media_place_reload();
            self.request_redraw();
        }
    }

    /// Where the selection stands and what the page says: a change is what the menu sounds answer.
    pub(crate) fn media_place_row(&self) -> (usize, usize, u8) {
        let step = match self.media_place.step {
            Step::Rest => 0,
            Step::Moving(..) => 1,
            Step::Said(_) => 2,
        };
        (0, 1, step)
    }

    pub(crate) fn paint_media_place(&mut self, c: &mut Canvas) {
        c.clear(pal().void);
        let (pad, row, font) = (NU_PAD, pocket_ui::type_scale::row(58, 34), 34u32);
        self.sheet_header(c, SETTINGS_NAME);
        let (left, right) = (pad + NU_BTN_PAD, c.w - pad);
        let top = pocket_ui::kit::header_bottom(c.h) + 12;
        let hints_top = pocket_ui::kit::hint_bar_top(c.h);
        let ui = &self.media_place;
        let changes = !ui.moving() && ui.has_choice();
        let value = ui.value();
        let shown = if changes { format!("‹ {value} ›") } else { value };
        // A finger on the row steps the place, there and back again; only the "A Move" key moves the artwork.
        if changes {
            self.hits.button(Area::new(pad, top, right - pad, row), Button::Right);
        } else {
            self.hits.row(Area::new(pad, top, right - pad, row), 0);
        }
        let base = pocket_ui::kit::row_label(c, &mut self.text, (pad, top, right - pad, row), font, ROW_PLACE, true);
        pocket_ui::kit::row_value(c, &mut self.text, font, right - NU_BTN_PAD, base, &shown, true);
        self.hits.list(0, 1, 0.0, row as f32);
        // What the choice is about, as facts under the row (not rows: nothing there to select): the artwork's size and
        // the room on each side, the name on the left, the size on the right.
        let line_h = pocket_ui::type_scale::line(NU_SMALL, 12);
        let tr = pocket_ui::i18n::tr;
        let (fact_left, fact_right) = (left, right - NU_BTN_PAD);
        let mut y = top + row + 16 + line_h - 8;
        for (label, value) in self.media_place.info_rows() {
            let vw = self.text.width(Face::Body, NU_SMALL, &value);
            let name = self.text.fit(Face::Body, NU_SMALL, &tr(label), (fact_right - fact_left - vw - 24).max(40));
            self.text.draw(c, Face::Body, NU_SMALL, fact_left, y, pal().chalk, &name);
            self.text.draw(c, Face::Body, NU_SMALL, fact_right - vw, y, pal().text, &value);
            y += line_h;
        }
        let facts_end = y;

        // Under the facts: what is where and what A does, wrapped; on a short screen the last line that fits ends in "…".
        let text_w = right - NU_BTN_PAD - left;
        let colour = if matches!(self.media_place.step, Step::Rest) { pal().text } else { pal().chalk };
        let mut lines: Vec<String> = Vec::new();
        for (n, w) in self.media_place.words().iter().enumerate() {
            if n > 0 {
                lines.push(String::new());
            }
            lines.extend(self.text.wrap_prose(Face::Body, NU_SMALL, w, text_w));
        }
        let mut y = facts_end + 14;
        let bottom = hints_top - 12;
        let mut bar_y = y;
        for (n, line) in lines.iter().enumerate() {
            if y > bottom {
                break;
            }
            let line = if y + line_h > bottom && n + 1 < lines.len() { self.text.fit(Face::Body, NU_SMALL, &format!("{line} …"), text_w) } else { line.clone() };
            self.text.draw(c, Face::Body, NU_SMALL, left, y, colour, &line);
            y += if line.is_empty() { line_h / 2 } else { line_h };
            bar_y = y;
        }
        if let Step::Moving(done, all) = self.media_place.step {
            let h = if pocket_ui::retro::on() { 6 } else { 8 };
            if bar_y + h < bottom {
                let w = text_w;
                let filled = (w as u64 * done.min(all) / all.max(1)) as i32;
                // Retro's shapes are square (its status dots too, `extras_page`); Barlow's are round.
                if pocket_ui::retro::on() {
                    c.rect(left, bar_y, w, h, pal().band);
                    if filled > 0 {
                        c.rect(left, bar_y, filled, h, pal().amber);
                    }
                } else {
                    c.round_rect(left, bar_y, w, h, h / 2, pal().band);
                    if filled > 0 {
                        c.round_rect(left, bar_y, filled.max(h), h, h / 2, pal().amber);
                    }
                }
            }
        }
        let hints: Vec<(&str, &str)> = if self.media_place.moving() {
            vec![("B", "Stop")]
        } else {
            let mut h = vec![("B", "Back")];
            if self.media_place.has_choice() {
                h.push(("< >", "Change"));
            }
            if self.media_place.pending != self.media_place.current {
                h.push(("A", "Move"));
            }
            h
        };
        self.nu_hints(c, &hints);
    }

    /// `--snapshot media-place[:<state>]`: `card` (on the card), `ask` (A moves it there), `moving`, `out` (the card is
    /// out), `nocard`, `done`, `noroom`.
    pub(crate) fn media_place_snapshot(&mut self, state: &str) -> bool {
        let Some(rest) = state.strip_prefix("media-place") else { return false };
        let ui = &mut self.media_place;
        let gb = 1_000_000_000;
        *ui = MediaPlaceUi {
            cards: vec!["1A2B-3C4D".into()],
            access: true,
            here: true,
            size: Some(2_340_000_000),
            internal_free: Some(3_100_000_000),
            card_free: Some(58_400_000_000),
            open: true,
            ..Default::default()
        };
        let card = Target::Card("1A2B-3C4D".into());
        match rest.trim_start_matches(':') {
            "card" => (ui.current, ui.pending) = (card.clone(), card),
            "ask" => ui.pending = card,
            "moving" => {
                ui.pending = card;
                ui.step = Step::Moving(gb, 2_340_000_000);
            }
            "out" => {
                (ui.current, ui.pending) = (card.clone(), card);
                ui.here = false;
            }
            "nocard" => ui.cards.clear(),
            "done" => {
                (ui.current, ui.pending) = (card.clone(), card);
                ui.step = Step::Said(DONE_CARD.replace("{s}", &pocket_ui::storage::size_localized(2_340_000_000)));
            }
            "noroom" => {
                ui.pending = card;
                ui.card_free = Some(900_000_000);
                ui.step = Step::Said(NO_ROOM.replace("{s2}", &pocket_ui::storage::size_localized(900_000_000)).replace("{s}", &pocket_ui::storage::size_localized(2_404_000_000)));
            }
            _ => {}
        }
        self.settings_page = Some(SettingsPage::MediaPlace);
        true
    }
}

/// The whole move on its thread: copy and check, switch, remove the originals. Returns where the artwork is afterwards
/// and the sentence for the page (English; painted translated).
pub(crate) fn move_artwork(
    data: &std::path::Path,
    storage: &std::path::Path,
    from: &std::path::Path,
    target: Target,
    stop: &AtomicBool,
    progress: &dyn Fn(u64, u64),
) -> (Target, String) {
    let was = current_target(data);
    let _moving = place::Moving::start();
    let to = match &target {
        Target::Internal => data.to_path_buf(),
        Target::Card(id) => match place::prepare_card(&storage.join(id)) {
            Ok(media) => media,
            Err(e) => {
                println!("artwork: the card's folder: {e}");
                return (was, FAILED.into());
            }
        },
    };
    let moved = match place::move_media(from, &to, progress, &|| stop.load(Ordering::SeqCst)) {
        Ok(moved) => moved,
        Err(e) => {
            println!("artwork: not moved: {e:?}");
            if let Target::Card(_) = target {
                place::tidy_card(&to);
            }
            let said = match e {
                MoveError::NoRoom { need, free } => NO_ROOM.replace("{s2}", &pocket_ui::storage::size_localized(free)).replace("{s}", &pocket_ui::storage::size_localized(need)),
                MoveError::Stopped => STOPPED.into(),
                MoveError::Unsafe | MoveError::Failed(_) => FAILED.into(),
            };
            return (was, said);
        }
    };
    // The switch: kept first (on the disk, its folder synced), then used. A choice that can't be kept is no switch: the
    // old choice is written back and the copies go again. When even that can't be kept, both places keep the artwork,
    // so whichever choice the next start reads finds it.
    let prefs_of = |t: &Target| place::Prefs { card: match t { Target::Card(id) => Some(id.clone()), Target::Internal => None } };
    if let Err(e) = prefs_of(&target).save(data) {
        println!("artwork: the choice could not be kept: {e}");
        match prefs_of(&was).save(data) {
            Ok(()) => {
                place::remove_moved(&to, from, &moved);
            }
            Err(e) => println!("artwork: the old choice could not be kept either, both places keep the artwork: {e}"),
        }
        return (was, FAILED.into());
    }
    match &target {
        Target::Card(id) => place::use_card(data, &storage.join(id)),
        Target::Internal => place::use_internal(data),
    }
    let freed = place::remove_moved(from, &to, &moved);
    if let Target::Internal = target {
        place::tidy_card(from);
    }
    println!("artwork: moved {} files, {} bytes; {freed} bytes freed", moved.files.len(), moved.bytes);
    let said = match target {
        Target::Card(_) if freed == 0 => DONE_CARD_SHORT.into(),
        Target::Card(_) => DONE_CARD.replace("{s}", &pocket_ui::storage::size_localized(freed)),
        Target::Internal => DONE_INTERNAL.into(),
    };
    (target, said)
}

#[cfg(test)]
mod tests {
    use super::*;
    use pocket_ui::pad::Button;

    #[test]
    fn artwork_storage_is_android_s_alone() {
        assert!(!pocket_ui::device::hides_in("android_media", false, false, true), "Settings › System › Artwork storage on Android");
        assert!(pocket_ui::device::hides_in("android_media", true, false, false), "not on a Linux handheld: its artwork is on the card already");
    }

    #[test]
    fn the_row_steps_through_internal_and_the_cards_and_a_moves_only_to_another_place() {
        let mut ui = MediaPlaceUi { cards: vec!["1A2B-3C4D".into()], access: true, here: true, ..Default::default() };
        let (a, b) = (Button::East, Button::South);
        assert_eq!(ui.press(a, a, b), Press::Step(true), "A on the place it is already: the next choice");
        ui.step_choice(true);
        assert_eq!(ui.pending, Target::Card("1A2B-3C4D".into()));
        assert_eq!(ui.press(a, a, b), Press::Move);
        ui.step_choice(true);
        assert_eq!(ui.pending, Target::Internal, "round again");
        ui.access = false;
        assert_eq!(ui.choices(), [Target::Internal], "without access to the card's files, no card");
        ui.pending = Target::Internal;
        assert_eq!((ui.press(Button::Right, a, b), ui.press(a, a, b)), (Press::Nothing, Press::Nothing), "one place only: nothing to change");
        ui.step = Step::Moving(1, 2);
        assert_eq!(ui.press(Button::Right, a, b), Press::Nothing, "the place doesn't change during a move");
        assert_eq!(ui.press(b, a, b), Press::Stop, "B stops a move");
    }

    /// The whole flow the page runs, on real folders: a card's move, a refused one, and the way back.
    #[test]
    fn a_move_switches_the_place_only_when_every_copy_is_there() {
        let dir = tempfile::tempdir().unwrap();
        let (data, storage) = (dir.path().join("handheld"), dir.path().join("storage"));
        let card = storage.join("1A2B-3C4D");
        std::fs::create_dir_all(&card).unwrap();
        std::fs::create_dir_all(data.join("covers/gba")).unwrap();
        std::fs::write(data.join("covers/gba/Golden Sun.png"), b"\x89PNGcover").unwrap();
        std::fs::create_dir_all(data.join("saves/gba")).unwrap();
        std::fs::write(data.join("saves/gba/Golden Sun.srm"), b"save").unwrap();
        let stop = AtomicBool::new(false);
        let (at, said) = move_artwork(&data, &storage, &data, Target::Card("1A2B-3C4D".into()), &stop, &|_, _| {});
        assert_eq!(at, Target::Card("1A2B-3C4D".into()), "{said}");
        assert!(said.starts_with("Done."), "{said}");
        assert_eq!(place::Prefs::load(&data).card.as_deref(), Some("1A2B-3C4D"), "the choice is kept for the next start");
        let rom = std::path::Path::new("/roms/gba/Golden Sun.gba");
        assert_eq!(pocket_ui::covers::cover_path(&data, "gba", rom), card.join("pocket-ui-media/covers/gba/Golden Sun.png"));
        assert_eq!(std::fs::read(card.join("pocket-ui-media/covers/gba/Golden Sun.png")).unwrap(), b"\x89PNGcover");
        assert!(!data.join("covers").exists() && data.join("saves/gba/Golden Sun.srm").is_file());

        // The way back, with a stop on the way: nothing changes.
        stop.store(true, Ordering::SeqCst);
        let (at, said) = move_artwork(&data, &storage, &place::dir(&data), Target::Internal, &stop, &|_, _| {});
        assert_eq!((at, said.as_str()), (Target::Card("1A2B-3C4D".into()), STOPPED));
        assert!(card.join("pocket-ui-media/covers/gba/Golden Sun.png").is_file() && !data.join("covers").exists());
        stop.store(false, Ordering::SeqCst);
        let (at, _) = move_artwork(&data, &storage, &place::dir(&data), Target::Internal, &stop, &|_, _| {});
        assert_eq!(at, Target::Internal);
        assert_eq!(place::Prefs::load(&data).card, None);
        assert_eq!(std::fs::read(data.join("covers/gba/Golden Sun.png")).unwrap(), b"\x89PNGcover");
        assert!(!card.join("pocket-ui-media").exists(), "nothing of ours left on the card");
        place::use_internal(&data);
    }

    /// A card taken out while the move starts is no empty library: the move fails, the place stays the card and nothing
    /// inside changes. Red before: the listing skipped what it couldn't read, the "move" of no files succeeded and the
    /// choice switched to internal storage, so every cover on the card was lost to the shelf.
    #[test]
    fn a_card_that_cannot_be_read_never_switches_the_place() {
        let dir = tempfile::tempdir().unwrap();
        let (data, storage) = (dir.path().join("handheld"), dir.path().join("storage"));
        let card = storage.join("1A2B-3C4D");
        std::fs::create_dir_all(card.join("pocket-ui-media/covers/gba")).unwrap();
        std::fs::write(card.join("pocket-ui-media/covers/gba/Golden Sun.png"), b"\x89PNGcover").unwrap();
        std::fs::create_dir_all(&data).unwrap();
        place::Prefs { card: Some("1A2B-3C4D".into()) }.save(&data).unwrap();
        place::activate(&data, &storage);
        let away = dir.path().join("ejected");
        std::fs::rename(&card, &away).unwrap();
        place::recheck(&data);
        let stop = AtomicBool::new(false);
        let (at, said) = move_artwork(&data, &storage, &place::dir(&data), Target::Internal, &stop, &|_, _| {});
        let gone = move_artwork(&data, &storage, &storage.join("1A2B-3C4D/pocket-ui-media"), Target::Internal, &stop, &|_, _| {});
        std::fs::rename(&away, &card).unwrap();
        place::use_internal(&data);
        assert_eq!((at, said.as_str()), (Target::Card("1A2B-3C4D".into()), FAILED));
        assert_eq!((gone.0, gone.1.as_str()), (Target::Card("1A2B-3C4D".into()), FAILED));
        assert_eq!(place::Prefs::load(&data).card.as_deref(), Some("1A2B-3C4D"), "the choice stays the card");
        assert!(card.join("pocket-ui-media/covers/gba/Golden Sun.png").is_file());
        assert!(!data.join("covers").exists());
    }
}
