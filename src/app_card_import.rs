//! Part of the pocket-ui binary: Settings › Games › Move from another card (`pocket_ui::sd_import`).
//!
//! The page looks for another card or USB drive on a thread as it opens and says what it found before anything is written:
//! per system the games, saves and covers, the BIOS files, what is here already and stays as it is, and the room it needs.
//! A on Copy copies on a thread (B stops between files); the end says what happened, and the receipt is in the data folder.
//! A card without room, or this handheld's own folder, is refused with the reason, and nothing is copied.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use pocket_ui::gfx::Canvas;
use pocket_ui::palette::*;
use pocket_ui::sd_import::{self, Outcome, Plan, Refusal};
use pocket_ui::text::Face;
use pocket_ui::touch::Area;

use super::{App, SettingsPage, UserEvent, CANCEL, CONFIRM, NU_BTN_PAD, NU_PAD, NU_SMALL};

pub(crate) const SETTINGS_NAME: &str = "Move from another card";
pub(crate) const SETTINGS_LINE: &str = "Copy games, saves, BIOS files and box art from another handheld's card. Nothing here is replaced.";
pub(crate) const LOOKING: &str = "Looking for another card.";
pub(crate) const NO_CARD: &str = "No other card found. Put the card from your other handheld in the second slot or connect it by USB, then open this page again.";
pub(crate) const COPY_ROW: &str = "Copy to this handheld";
pub(crate) const CARD_ROW: &str = "Card";
pub(crate) const STOPPING: &str = "Stopping after this file.";
pub(crate) const RECEIPT: &str = "A list of every copied file is in pocket-ui's card-imports folder.";
/// The card in the second slot, by what it is rather than its mount folder.
pub(crate) const SECOND_CARD: &str = "Second card";

/// What the copy thread tells the page.
#[derive(Debug)]
pub(crate) enum CardImportEvent {
    Plans(u64, Vec<Plan>),
    Progress(u64, usize, usize),
    Done(u64, Outcome),
}

#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) enum Step {
    #[default]
    Looking,
    /// No card with anything on it.
    Nothing,
    /// The plans are read: the page says what a copy would do.
    Ready,
    Copying { done: usize, total: usize },
    /// What the copy did (`Outcome::sentences`).
    Said(Vec<String>),
}

/// What a press asks of the App.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Press {
    Nothing,
    Close,
    Copy,
    Stop,
    Refuse,
}

#[derive(Default)]
pub(crate) struct CardImportUi {
    pub(crate) step: Step,
    pub(crate) plans: Vec<Plan>,
    /// The card shown, of `plans`.
    pub(crate) at: usize,
    pub(crate) sel: usize,
    /// A newer look or copy ends what an older one says.
    turn: Arc<AtomicU64>,
    look_stop: Arc<AtomicBool>,
    stop: Arc<AtomicBool>,
    stopping: bool,
}

impl CardImportUi {
    fn plan(&self) -> Option<&Plan> {
        self.plans.get(self.at)
    }

    /// The rows, English (painted translated): Copy, and Card when there is more than one to choose from.
    pub(crate) fn rows(&self) -> &'static [&'static str] {
        match self.step {
            Step::Ready if self.plans.len() > 1 => &[COPY_ROW, CARD_ROW],
            Step::Ready => &[COPY_ROW],
            _ => &[],
        }
    }

    pub(crate) fn value(&self, row: usize) -> String {
        let Some(plan) = self.plan() else { return String::new() };
        match row {
            0 if plan.refusal.is_none() && !plan.copy.is_empty() => pocket_ui::storage::size_localized(plan.need),
            1 => {
                // The second slot by what it is; a USB drive or another mount by its own name (its label).
                let name = if sd_import::second_slot(&plan.source) {
                    pocket_ui::i18n::tr(SECOND_CARD)
                } else {
                    plan.source.file_name().and_then(|n| n.to_str()).unwrap_or("/").to_string()
                };
                format!("{name} ({} / {})", self.at + 1, self.plans.len())
            }
            _ => String::new(),
        }
    }

    /// Can Copy start? Only with something to copy and nothing refused.
    fn can_copy(&self) -> bool {
        self.plan().is_some_and(|p| p.refusal.is_none() && !p.copy.is_empty())
    }

    /// The words of the page, translated; each is a paragraph of its own (the tests read them; the page paints
    /// [`Self::paragraphs`]).
    #[cfg(test)]
    pub(crate) fn words(&self) -> Vec<String> {
        self.paragraphs().into_iter().map(|p| if p.made { p.text } else { pocket_ui::i18n::tr(&p.text) }).collect()
    }

    /// The paragraphs as the page paints them: sentences in English (the painter translates while it wraps, and the snapshot
    /// checks see what it made), count lines made here from the table's own lines (`count_line`).
    pub(crate) fn paragraphs(&self) -> Vec<Para> {
        let tr = Para::english;
        match &self.step {
            Step::Looking => vec![tr(LOOKING)],
            Step::Nothing => vec![tr(NO_CARD)],
            Step::Copying { done, total } => {
                let mut out = vec![tr(&format!("Copying {done} of {total} files."))];
                if self.stopping {
                    out.push(tr(STOPPING));
                } else if !self.plan().is_some_and(Plan::writes_to_source) {
                    out.push(tr(sd_import::UNTOUCHED));
                }
                out
            }
            Step::Said(lines) => lines.iter().map(|l| tr(l)).collect(),
            Step::Ready => self.plan().map(plan_words).unwrap_or_default(),
        }
    }

    pub(crate) fn press(&mut self, b: pocket_ui::pad::Button, confirm: pocket_ui::pad::Button, cancel: pocket_ui::pad::Button) -> Press {
        use pocket_ui::pad::Button;
        let n = self.rows().len();
        if matches!(self.step, Step::Copying { .. }) {
            return if b == cancel { Press::Stop } else { Press::Nothing };
        }
        match b {
            b if b == cancel => return Press::Close,
            Button::Up | Button::Down if n > 1 => self.sel = (self.sel + 1) % n,
            Button::Left | Button::Right if self.sel == 1 && n > 1 => self.next_card(b == Button::Right),
            b if b == confirm => {
                return match (&self.step, self.sel) {
                    (Step::Ready, 0) if self.can_copy() => Press::Copy,
                    (Step::Ready, 1) => {
                        self.next_card(true);
                        Press::Nothing
                    }
                    (Step::Said(_), _) => Press::Close,
                    _ => Press::Refuse,
                };
            }
            _ => {}
        }
        Press::Nothing
    }

    fn next_card(&mut self, forward: bool) {
        let n = self.plans.len().max(1);
        self.at = if forward { (self.at + 1) % n } else { (self.at + n - 1) % n };
    }

    /// Hint bar entries matching the keys [`Self::press`] actually handles on the current step.
    pub(crate) fn hints(&self) -> Vec<(&'static str, &'static str)> {
        let sel = self.sel.min(self.rows().len().saturating_sub(1));
        match self.step {
            Step::Copying { .. } if self.stopping => vec![],
            Step::Copying { .. } => vec![("B", "Stop")],
            Step::Ready if self.can_copy() && sel == 0 => vec![("B", "Back"), ("A", "Copy")],
            Step::Ready if sel == 1 => vec![("B", "Back"), ("< >", "Card")],
            Step::Said(_) => vec![("B", "Back"), ("A", "Done")],
            _ => vec![("B", "Back")],
        }
    }
}

fn count_word(n: usize, one: &str, many: &str) -> String {
    if n == 1 { one.to_string() } else { many.replace("{n}", &n.to_string()) }
}

/// A paragraph of the page.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Para {
    pub(crate) text: String,
    /// Made in the player's language here: painted as it is.
    pub(crate) made: bool,
}

impl Para {
    fn english(s: &str) -> Para {
        Para { text: s.to_string(), made: false }
    }
}

/// "Game Boy Advance · 214 games · 31 saves · 198 covers" in the player's language, each part by its own line of the table.
/// The table's patterns would split such a line their own way ("{n} saves · {s}" leaves the rest in English).
fn count_line(name: Option<&str>, parts: &[String]) -> Para {
    let tr = pocket_ui::i18n::tr;
    let text = name.map(tr).into_iter().chain(parts.iter().map(|p| tr(p))).collect::<Vec<_>>().join(" · ");
    Para { text, made: true }
}

/// What a plan would do, in short translated paragraphs: the reason it is refused or the room it needs, what stays as it is,
/// the totals, then one line per system.
fn plan_words(plan: &Plan) -> Vec<Para> {
    let tr = Para::english;
    let size = pocket_ui::storage::size_localized;
    let mut out = Vec::new();
    match &plan.refusal {
        Some(Refusal::NoRoom { need, free }) => out.push(tr(&format!("Not enough free space here: needs {}, {} free. Settings › System › Storage shows what can go.", size(*need), size(*free)))),
        Some(Refusal::SameCard) => out.push(tr(sd_import::SAME_CARD)),
        Some(Refusal::NothingFound) => out.push(tr(sd_import::NOTHING_FOUND)),
        Some(Refusal::SpaceUnknown) => out.push(tr(sd_import::SPACE_UNKNOWN)),
        Some(Refusal::FileTooLarge { .. }) => out.push(tr(sd_import::FILE_TOO_LARGE)),
        Some(Refusal::CardChanged) => out.push(tr(sd_import::CARD_CHANGED)),
        None if plan.copy.is_empty() => out.push(tr(sd_import::ALL_HERE)),
        None => {
            let room = match plan.free {
                Some(free) => format!("Needs {}, {} free here.", size(plan.need), size(free)),
                None => format!("Needs {}.", size(plan.need)),
            };
            out.push(tr(&room));
        }
    }
    let saves_kept = plan.save_conflicts();
    let other_kept = plan.conflicts.len() - saves_kept;
    if saves_kept > 0 {
        out.push(tr(&count_word(saves_kept, "1 save here is different and stays as it is.", "{n} saves here are different and stay as they are.")));
    }
    if other_kept > 0 {
        out.push(tr(&count_word(other_kept, "1 file here is different and stays as it is.", "{n} files here are different and stay as they are.")));
    }
    if plan.in_place() > 0 {
        out.push(tr(&count_word(plan.in_place(), "1 game of this card is on the shelf already.", "{n} games of this card are on the shelf already.")));
    }
    let totals = parts(plan.games(), plan.saves(), plan.bios, plan.covers());
    if !totals.is_empty() {
        out.push(count_line(None, &totals));
    }
    for s in &plan.systems {
        let p = parts(s.games, s.saves, 0, s.covers);
        if p.is_empty() {
            continue;
        }
        out.push(count_line(Some(&s.name), &p));
    }
    out
}

/// "3 games", "1 save", "2 BIOS files", "10 covers", without the ones that are none (English, translated by the caller).
fn parts(games: usize, saves: usize, bios: usize, covers: usize) -> Vec<String> {
    let mut out = Vec::new();
    if games > 0 {
        out.push(count_word(games, "1 game", "{n} games"));
    }
    if saves > 0 {
        out.push(count_word(saves, "1 save", "{n} saves"));
    }
    if bios > 0 {
        out.push(count_word(bios, "1 BIOS file", "{n} BIOS files"));
    }
    if covers > 0 {
        out.push(count_word(covers, "1 cover", "{n} covers"));
    }
    out
}

impl App {
    /// Where things go here: the games folder, the BIOS folder, pocket-ui's data; None without a system list.
    fn card_import_target(&self) -> Option<sd_import::Target> {
        let catalog = pocket_ui::library::all_systems(&self.es_systems).ok()?;
        let roms_root = pocket_ui::library::roms_root(&catalog)?;
        let mut read_in_place = vec![roms_root.clone()];
        read_in_place.extend(pocket_ui::library::games_card_root());
        Some(sd_import::Target { roms_root, bios_dir: pocket_ui::hostsys::bios_dir(), data_dir: self.data_dir.clone(), catalog, read_in_place })
    }

    pub(crate) fn open_card_import(&mut self) -> Option<SettingsPage> {
        if matches!(self.card_import.step, Step::Copying { .. }) {
            return Some(SettingsPage::CardImport);
        }
        let ui = &mut self.card_import;
        ui.look_stop.store(true, Ordering::SeqCst);
        let look_stop = Arc::new(AtomicBool::new(false));
        ui.look_stop = look_stop.clone();
        ui.step = Step::Looking;
        ui.plans.clear();
        ui.at = 0;
        ui.sel = 0;
        let turn = ui.turn.fetch_add(1, Ordering::SeqCst) + 1;
        let proxy = self.proxy.clone();
        let Some(target) = self.card_import_target() else {
            self.card_import.step = Step::Nothing;
            return Some(SettingsPage::CardImport);
        };
        let spawned = std::thread::Builder::new().name("card-import-look".into()).spawn(move || {
            let plans = pocket_ui::background_io::job(|| {
                sd_import::plans_cancellable(&target, &|| look_stop.load(Ordering::SeqCst))
            })
            .unwrap_or_default();
            if !look_stop.load(Ordering::SeqCst) {
                let _ = proxy.send_event(UserEvent::CardImport(CardImportEvent::Plans(turn, plans)));
            }
        });
        if spawned.is_err() {
            self.card_import.step = Step::Nothing;
        }
        Some(SettingsPage::CardImport)
    }

    /// The page stands over the first start's Your games, which offered it.
    pub(crate) fn card_import_over_setup(&self) -> bool {
        self.setup.is_some() && self.settings_page == Some(SettingsPage::CardImport)
    }

    pub(crate) fn card_import_input(&mut self, b: pocket_ui::pad::Button) -> Option<SettingsPage> {
        match self.card_import.press(b, CONFIRM, CANCEL) {
            Press::Nothing => {}
            Press::Close => {
                self.card_import.look_stop.store(true, Ordering::SeqCst);
                // Opened from the first start: back to its Your games.
                if self.setup.is_some() {
                    return None;
                }
                return Some(SettingsPage::List(super::settings_row(SETTINGS_NAME)));
            }
            Press::Refuse => pocket_ui::ui_sound::refuse(),
            Press::Stop => {
                self.card_import.stop.store(true, Ordering::SeqCst);
                self.card_import.stopping = true;
            }
            Press::Copy => self.card_import_copy(),
        }
        Some(SettingsPage::CardImport)
    }

    fn card_import_copy(&mut self) {
        let Some(plan) = self.card_import.plan().cloned() else { return };
        let ui = &mut self.card_import;
        let turn = ui.turn.fetch_add(1, Ordering::SeqCst) + 1;
        ui.stop.store(false, Ordering::SeqCst);
        ui.stopping = false;
        ui.step = Step::Copying { done: 0, total: plan.copy.len() };
        let (stop, proxy, data_dir) = (ui.stop.clone(), self.proxy.clone(), self.data_dir.clone());
        let spawned = std::thread::Builder::new().name("card-import".into()).spawn(move || {
            let mut said = Instant::now();
            let progress_proxy = proxy.clone();
            let outcome = sd_import::apply(
                &plan,
                &data_dir,
                |done, total| {
                    // A few words a second are enough; a card of small files would flood the page otherwise.
                    if done == total || said.elapsed() >= Duration::from_millis(150) {
                        said = Instant::now();
                        let _ = progress_proxy.send_event(UserEvent::CardImport(CardImportEvent::Progress(turn, done, total)));
                    }
                },
                || stop.load(Ordering::SeqCst),
            );
            let _ = proxy.send_event(UserEvent::CardImport(CardImportEvent::Done(turn, outcome)));
        });
        if spawned.is_err() {
            self.card_import.step = Step::Said(vec![sd_import::STOPPED.to_string()]);
        }
    }

    pub(crate) fn card_import_event(&mut self, e: CardImportEvent) {
        let now = self.card_import.turn.load(Ordering::SeqCst);
        match e {
            CardImportEvent::Plans(turn, plans) if turn == now => {
                let ui = &mut self.card_import;
                ui.step = if plans.is_empty() { Step::Nothing } else { Step::Ready };
                // A card with something to copy first.
                ui.at = plans.iter().position(|p| p.refusal.is_none() && !p.copy.is_empty()).unwrap_or(0);
                ui.plans = plans;
                ui.sel = 0;
            }
            CardImportEvent::Progress(turn, done, total) if turn == now => self.card_import.step = Step::Copying { done, total },
            CardImportEvent::Done(turn, outcome) if turn == now => {
                println!(
                    "card import: copied {}, unconfirmed {}, same {}, kept {}, failed {}, stopped {}, out_of_space {}, receipt_failed {}",
                    outcome.copied, outcome.unconfirmed, outcome.same, outcome.kept, outcome.failed, outcome.stopped, outcome.out_of_space, outcome.receipt_failed
                );
                let mut said = outcome.sentences();
                if outcome.receipt.is_some() && !outcome.receipt_failed {
                    said.push(RECEIPT.to_string());
                }
                self.card_import.step = Step::Said(said);
                self.card_import.stopping = false;
                if outcome.copied > 0 || outcome.unconfirmed > 0 {
                    // New games, saves and covers: read the folders again, the cases show the saves.
                    self.library_rescan("card import");
                    if let Some(setup) = self.setup.as_mut() {
                        setup.games_copied();
                    }
                    self.cases_look_changed();
                }
            }
            _ => {}
        }
        self.request_redraw();
    }

    /// True while Card import is scanning for removable cards or copying files asynchronously (`app_nav_probe` `@busy`).
    pub(crate) fn card_import_busy(&self) -> bool {
        matches!(self.card_import.step, Step::Looking | Step::Copying { .. })
    }

    /// Where the selection stands and what the page says: a change is what the menu sounds answer.
    pub(crate) fn card_import_row(&self) -> (usize, usize, u8) {
        let step = match self.card_import.step {
            Step::Looking => 0,
            Step::Nothing => 1,
            Step::Ready => 2,
            Step::Copying { .. } => 3,
            Step::Said(_) => 4,
        };
        (self.card_import.sel + self.card_import.at * 8, self.card_import.rows().len(), step)
    }

    pub(crate) fn paint_card_import(&mut self, c: &mut Canvas) {
        c.clear(pal().void);
        let (pad, row, font) = (NU_PAD, pocket_ui::type_scale::row(58, 34), 34u32);
        self.sheet_header(c, SETTINGS_NAME);
        let (left, right) = (pad + NU_BTN_PAD, c.w - pad);
        let top = pocket_ui::kit::header_bottom(c.h) + 12;
        let hints_top = pocket_ui::kit::hint_bar_top(c.h);
        let rows = self.card_import.rows();
        let sel = self.card_import.sel.min(rows.len().saturating_sub(1));
        for (i, label) in rows.iter().enumerate() {
            let y = top + i as i32 * row;
            self.hits.row(Area::new(pad, y, right - pad, row), i);
            let selected = i == sel;
            let base = pocket_ui::kit::row_label(c, &mut self.text, (pad, y, right - pad, row), font, label, selected);
            pocket_ui::kit::row_value(c, &mut self.text, font, right - NU_BTN_PAD, base, &self.card_import.value(i), selected);
        }
        if !rows.is_empty() {
            self.hits.list(sel, rows.len(), 0.0, row as f32);
        }
        // The words under the rows, a paragraph each; the last line that fits says there is more rather than ending mid-way.
        let line_h = pocket_ui::type_scale::line(NU_SMALL, 12);
        let text_w = right - NU_BTN_PAD - left;
        let mut lines: Vec<(String, bool, bool)> = Vec::new();
        for (n, p) in self.card_import.paragraphs().iter().enumerate() {
            let wrapped = if p.made { self.text.literal(|t| t.wrap_prose(Face::Body, NU_SMALL, &p.text, text_w)) } else { self.text.wrap_prose(Face::Body, NU_SMALL, &p.text, text_w) };
            lines.extend(wrapped.into_iter().map(|l| (l, n == 0, p.made)));
        }
        let mut y = top + rows.len() as i32 * row + if rows.is_empty() { 8 } else { 20 } + line_h - 8;
        let bottom = hints_top - 12;
        for (n, (line, first, made)) in lines.iter().enumerate() {
            if y > bottom {
                break;
            }
            let colour = if *first { pal().chalk } else { pal().text };
            let more = y + line_h > bottom && n + 1 < lines.len();
            let mut paint = |t: &mut pocket_ui::text::Text| {
                let line = if more { t.fit(Face::Body, NU_SMALL, &format!("{line} …"), text_w) } else { line.clone() };
                t.draw(c, Face::Body, NU_SMALL, left, y, colour, &line);
            };
            if *made {
                self.text.literal(paint);
            } else {
                paint(&mut self.text);
            }
            y += line_h;
        }
        let hints = self.card_import.hints();
        self.nu_hints(c, &hints);
    }

    /// `--snapshot card-import[:<step>]`: `looking`, `none` (no card), `plan` (a card with three systems), `conflicts` (and
    /// different saves here, two cards), `noroom`, `same` (everything here already), `copying`, `done`.
    pub(crate) fn card_import_snapshot(&mut self, state: &str) -> bool {
        let Some(rest) = state.strip_prefix("card-import") else { return false };
        let ui = &mut self.card_import;
        ui.plans = vec![snapshot_plan(false)];
        ui.at = 0;
        ui.sel = 0;
        ui.stopping = false;
        ui.step = match rest.trim_start_matches(':') {
            "looking" | "" => Step::Looking,
            "none" => Step::Nothing,
            "conflicts" => {
                let mut second = snapshot_plan(false);
                second.source = "/var/media/USB STICK".into();
                ui.plans = vec![snapshot_plan(true), second];
                Step::Ready
            }
            "noroom" => {
                ui.plans[0].refusal = Some(Refusal::NoRoom { need: 31_400_000_000, free: 2_100_000_000 });
                Step::Ready
            }
            "same" => {
                let p = &mut ui.plans[0];
                p.same = std::mem::take(&mut p.copy);
                p.systems.iter_mut().for_each(|s| (s.games, s.saves, s.covers) = (0, 0, 0));
                p.bios = 0;
                Step::Ready
            }
            "copying" => Step::Copying { done: 1_234, total: 4_321 },
            "done" => {
                let outcome = Outcome { copied: 1_412, copied_saves: 38, kept: 2, kept_saves: 2, receipt: Some("/x".into()), ..Default::default() };
                let mut said = outcome.sentences();
                said.push(RECEIPT.to_string());
                Step::Said(said)
            }
            _ => Step::Ready,
        };
        self.settings_page = Some(SettingsPage::CardImport);
        true
    }
}

/// A made-up card for the snapshots: three systems, BIOS files, box art.
fn snapshot_plan(conflicts: bool) -> Plan {
    use sd_import::{Item, Kind, SystemCount};
    let item = |kind, dst: &str| Item { kind, system: "gba".into(), src: "/media/CARD/x".into(), dst: dst.into(), bytes: 1 };
    let sys = |id: &str, name: &str, games, saves, covers| SystemCount { system: id.into(), name: name.into(), games, in_place: 0, saves, covers };
    let mut plan = Plan::default();
    plan.source = "/storage/games-external".into();
    plan.copy = vec![item(Kind::Game, "/storage/roms/gba/a.gba")];
    plan.conflicts = if conflicts { vec![item(Kind::Save, "/storage/roms/gba/a.srm"), item(Kind::Save, "/storage/roms/gba/b.srm")] } else { vec![] };
    plan.systems = vec![
        sys("gba", "Game Boy Advance", 214, 31, 198),
        sys("psx", "PlayStation", 48, 6, 40),
        sys("snes", "Super Nintendo", 365, 12, 350),
    ];
    plan.bios = 7;
    plan.need = 18_700_000_000;
    plan.free = Some(92_400_000_000);
    plan
}

#[cfg(test)]
mod tests {
    use super::*;
    use pocket_ui::pad::Button;

    const A: Button = Button::East;
    const B: Button = Button::South;

    fn ready(plans: Vec<Plan>) -> CardImportUi {
        CardImportUi { step: Step::Ready, plans, ..Default::default() }
    }

    /// Copy only with something to copy and nothing refused; B leaves except while copying, where it stops.
    #[test]
    fn the_page_copies_only_a_plan_that_is_not_refused() {
        let mut ui = ready(vec![snapshot_plan(false)]);
        assert_eq!(ui.rows(), [COPY_ROW]);
        assert_eq!(ui.press(A, A, B), Press::Copy);
        let mut full = snapshot_plan(false);
        full.refusal = Some(Refusal::NoRoom { need: 2, free: 1 });
        let mut ui = ready(vec![full]);
        assert_eq!(ui.press(A, A, B), Press::Refuse, "no room: nothing is copied");
        let mut same = snapshot_plan(false);
        same.copy.clear();
        assert_eq!(ready(vec![same]).press(A, A, B), Press::Refuse, "nothing to copy");
        assert_eq!(ui.press(B, A, B), Press::Close);
        ui.step = Step::Copying { done: 1, total: 3 };
        assert_eq!(ui.press(B, A, B), Press::Stop);
        assert_eq!(ui.press(A, A, B), Press::Nothing);
        ui.step = Step::Nothing;
        assert_eq!(ui.press(A, A, B), Press::Refuse, "no card found: only B goes back, matching the hint bar");
        assert_eq!(ui.hints(), vec![("B", "Back")]);
        assert_eq!(ui.press(B, A, B), Press::Close);
        ui.step = Step::Said(vec![]);
        assert_eq!(ui.hints(), vec![("B", "Back"), ("A", "Done")]);
        assert_eq!(ui.press(A, A, B), Press::Close);
    }

    /// Two cards: the Card row switches between them, with A or Left/Right.
    #[test]
    fn two_cards_are_chosen_on_the_card_row() {
        let mut ui = ready(vec![snapshot_plan(false), snapshot_plan(true)]);
        assert_eq!(ui.rows(), [COPY_ROW, CARD_ROW]);
        ui.press(Button::Down, A, B);
        assert_eq!(ui.sel, 1);
        ui.press(A, A, B);
        assert_eq!(ui.at, 1);
        ui.press(Button::Right, A, B);
        assert_eq!(ui.at, 0);
        ui.press(Button::Left, A, B);
        assert_eq!(ui.at, 1);
        assert_eq!(ui.value(1), "Second card (2 / 2)");
        ui.plans[1].source = "/var/media/OLD CARD".into();
        assert_eq!(ui.value(1), "OLD CARD (2 / 2)", "a drive by its own name");
    }

    /// Never an empty page: every step says where it stands, in every language, and nothing is left in English.
    #[test]
    fn every_step_says_where_it_stands_in_every_language() {
        let mut noroom = snapshot_plan(false);
        noroom.refusal = Some(Refusal::NoRoom { need: 31_400_000_000, free: 2_100_000_000 });
        let mut same = snapshot_plan(false);
        same.same = std::mem::take(&mut same.copy);
        same.systems.clear();
        same.bios = 0;
        let mut in_place = snapshot_plan(false);
        in_place.systems[0].in_place = 12;
        in_place.free = None;
        let one = |kept_saves, kept, failed, stopped| Outcome { copied: 1, kept, kept_saves, failed, stopped, ..Default::default() };
        let steps = vec![
            Step::Looking,
            Step::Nothing,
            Step::Copying { done: 3, total: 9 },
            Step::Said(one(1, 1, 1, true).sentences()),
            Step::Said(Outcome { copied: 5, kept: 4, kept_saves: 2, failed: 2, ..Default::default() }.sentences()),
            Step::Said(Outcome { refusal: Some(Refusal::NoRoom { need: 1, free: 0 }), ..Default::default() }.sentences()),
            Step::Said(Outcome { refusal: Some(Refusal::SameCard), ..Default::default() }.sentences()),
            Step::Said(Outcome { refusal: Some(Refusal::NothingFound), ..Default::default() }.sentences()),
            Step::Said(Outcome { refusal: Some(Refusal::SpaceUnknown), ..Default::default() }.sentences()),
            Step::Said(Outcome { refusal: Some(Refusal::FileTooLarge { name: "big.iso".into(), bytes: 5, limit: 4 }), ..Default::default() }.sentences()),
            Step::Said(Outcome { refusal: Some(Refusal::CardChanged), ..Default::default() }.sentences()),
            Step::Said(Outcome { copied: 1, unconfirmed: 1, out_of_space: true, receipt_failed: true, ..Default::default() }.sentences()),
            Step::Said(Outcome { copied: 2, unconfirmed: 3, ..Default::default() }.sentences()),
            Step::Said(Outcome::default().sentences()),
            Step::Said(vec![RECEIPT.into(), sd_import::NOTHING_FOUND.into()]),
        ];
        let plans = [snapshot_plan(false), snapshot_plan(true), noroom, same, in_place, {
            let mut p = snapshot_plan(true);
            p.conflicts[1].kind = sd_import::Kind::Game;
            p.systems[0].saves = 1;
            p.systems[0].covers = 1;
            p.systems[0].games = 1;
            p.bios = 1;
            p.refusal = Some(Refusal::SameCard);
            p
        }];
        for lang in pocket_ui::i18n::Lang::ALL.iter().copied() {
            let _l = pocket_ui::i18n::for_this_thread(lang);
            let mut uis: Vec<CardImportUi> = steps.iter().map(|s| CardImportUi { step: s.clone(), ..Default::default() }).collect();
            uis.extend(plans.iter().map(|p| ready(vec![p.clone()])));
            for ui in &uis {
                let words = ui.words();
                assert!(!words.is_empty() && words.iter().all(|w| !w.trim().is_empty()), "{lang:?} {:?}", ui.step);
                if lang == pocket_ui::i18n::Lang::En {
                    continue;
                }
                let english: Vec<String> = {
                    let _e = pocket_ui::i18n::for_this_thread(pocket_ui::i18n::Lang::En);
                    ui.words()
                };
                for (said, line) in words.iter().zip(&english) {
                    // A line of only names and numbers ("PlayStation · 48 games") still changes: the counts are words.
                    assert_ne!(said, line, "{lang:?} has no line for {line}");
                }
            }
            if lang != pocket_ui::i18n::Lang::En {
                for line in [SETTINGS_NAME, SETTINGS_LINE, COPY_ROW, CARD_ROW, LOOKING, NO_CARD, STOPPING, RECEIPT, SECOND_CARD, "Copy", "Card", "Stop"] {
                    assert_ne!(pocket_ui::i18n::tr(line), line, "{lang:?} has no line for {line}");
                }
            }
        }
    }

    /// The count lines are made of the table's own lines, one per part, so none stays English inside a translated line.
    #[test]
    fn every_count_part_has_its_own_line_in_every_language() {
        for lang in pocket_ui::i18n::Lang::ALL.iter().copied().filter(|l| *l != pocket_ui::i18n::Lang::En) {
            let _l = pocket_ui::i18n::for_this_thread(lang);
            for n in [1, 2, 31] {
                for part in parts(n, n, n, n) {
                    // A line of its own, even where it reads as in English (Vietnamese says "1 game").
                    assert!(lang.table().and_then(|t| t.translate(&part)).is_some(), "{lang:?} has no line for {part}");
                }
            }
            // Each part by its own line: the whole is the player's language, though a word may read as in English where the
            // table says so (Portuguese "saves", Vietnamese "game").
            let line = count_line(Some("PlayStation"), &parts(48, 6, 0, 40)).text;
            assert_ne!(line, "PlayStation · 48 games · 6 saves · 40 covers", "{lang:?}");
        }
    }

    /// Android reads the folders a player picks where they are and has Save backup; the card move is the Linux handhelds'.
    #[test]
    fn the_card_move_is_a_linux_handheld_row() {
        assert!(!pocket_ui::device::hides_in("card_import", true, false, false), "on a Linux handheld");
        assert!(pocket_ui::device::hides_in("card_import", false, false, true), "not on Android");
    }
}
