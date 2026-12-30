//! Settings → Backup & reset: the state of the page and what a press asks for. The App does the work on a thread
//! (`backup::create`, `restore`, `reset`, `backup_saves`) and reports back with an `Event`; after a restore or a reset of
//! the settings pocket-ui starts again, so everything it holds in memory comes from the files. Painting is in the binary
//! (`app_backup.rs`).
//!
//! Saves take two steps: A looks (how much, does it fit, what would a restore change), the page says so, a second A does it.
//! The copying reads and writes on its thread with `Progress` beside it, so the page keeps moving and B stops it.
//!
//! The threads belong to [`Jobs`], not to the page: a restore or a reset of the settings goes on without it, and until
//! pocket-ui starts again (or the job failed) nothing may be changed that the backup made before it doesn't have.

use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::sync::Arc;

use crate::backup::Backup;
use crate::backup_saves::{Answers, Plan, Progress, RestorePlan, Restored, SavesBackup, Unsorted, Whose};
use crate::pad::Button;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Row {
    BackUp,
    BackUpSaves,
    Reset,
    /// A backup of saves, newest first.
    Saves(usize),
    /// A backup of the settings, newest first.
    Backup(usize),
    /// An answer to [`Asking`]: 0 leaves the files in the backup, 1 gives them to the original, the others to a patch.
    Whose(usize),
}

/// What a finished job did.
#[derive(Debug)]
pub enum Done {
    BackedUp(Backup),
    /// Reset: the backup made before it.
    Reset(Backup),
    /// Restored: the backup of the state before it.
    Restored(Backup),
    SavesBackedUp(SavesBackup),
    SavesRestored(Restored),
}

#[derive(Debug)]
pub enum Event {
    Listed(Vec<Backup>, Vec<SavesBackup>),
    /// What a backup of the saves would hold.
    SavesMeasured(Plan),
    /// What a restore of the saves would change.
    SavesCompared(Result<RestorePlan, String>),
    Done(Result<Done, String>),
}

#[derive(Clone, Debug, PartialEq)]
pub enum Action {
    Nothing,
    Close,
    BackUp,
    Reset,
    Restore(PathBuf),
    MeasureSaves,
    BackUpSaves(Plan),
    /// With what the player said about files of older versions.
    CompareSaves(PathBuf, Answers),
    RestoreSaves(RestorePlan),
}

impl Done {
    /// A restore or a reset of the settings: pocket-ui starts again, and this is what the page says until then.
    fn starts_again(&self) -> Option<&'static str> {
        match self {
            Done::Reset(_) => Some("Settings reset. pocket-ui starts again…"),
            Done::Restored(_) => Some("Restored. pocket-ui starts again…"),
            _ => None,
        }
    }
}

/// The threads behind the page. Each has a number that comes back with its answer: one that belongs to an older page or an
/// older press changes nothing, and only the running job's own end ends it.
#[derive(Default)]
pub struct Jobs {
    last: u64,
    listing: u64,
    look: u64,
    job: Option<Job>,
}

/// A job that writes; one at a time.
struct Job {
    id: u64,
    /// It replaces the settings (Restore, Reset).
    settings: bool,
    busy: String,
    progress: Option<Arc<Progress>>,
    /// It replaced them: what the page says until pocket-ui starts again.
    done: Option<&'static str>,
}

impl Jobs {
    fn next(&mut self) -> u64 {
        self.last += 1;
        self.last
    }

    /// The backups are listed (again): only the newest list counts.
    pub fn list(&mut self) -> u64 {
        self.listing = self.next();
        self.listing
    }

    /// The saves are counted or compared for the page that is open.
    pub fn look(&mut self) -> u64 {
        self.look = self.next();
        self.look
    }

    /// The page closed: what it was looking at no longer matters.
    pub fn closed(&mut self) {
        self.look = 0;
    }

    /// `page` asked for a job that writes. None while another one runs.
    pub fn start(&mut self, page: &BackupPage) -> Option<u64> {
        if self.job.is_some() {
            return None;
        }
        let id = self.next();
        self.job = Some(Job { id, settings: page.held, busy: page.busy.clone().unwrap_or_default(), progress: page.progress.clone(), done: None });
        Some(id)
    }

    /// A restore or a reset of the settings is under way or done: nothing else is taken until it failed or pocket-ui ends.
    pub fn hold(&self) -> bool {
        self.job.as_ref().is_some_and(|j| j.settings)
    }

    /// The same, still writing: pocket-ui may not end now.
    pub fn replacing(&self) -> bool {
        self.job.as_ref().is_some_and(|j| j.settings && j.done.is_none())
    }

    /// Any job still writing.
    pub fn writing(&self) -> bool {
        self.job.as_ref().is_some_and(|j| j.done.is_none())
    }

    /// Whether `e`, the answer number `id`, is the one that is waited for. The end of a job counts once.
    pub fn takes(&mut self, id: u64, e: &Event) -> bool {
        match e {
            Event::Listed(..) => id == self.listing,
            Event::SavesMeasured(_) | Event::SavesCompared(_) => id == self.look,
            Event::Done(result) => {
                let Some(job) = self.job.as_mut().filter(|j| j.id == id && j.done.is_none()) else { return false };
                job.done = result.as_ref().ok().and_then(Done::starts_again);
                if job.done.is_none() {
                    self.job = None;
                }
                true
            }
        }
    }

    /// A page opened while a job runs shows it, as the page that started it did.
    pub fn show_on(&self, page: &mut BackupPage) {
        let Some(job) = &self.job else { return };
        page.held = job.settings;
        match job.done {
            Some(text) => {
                page.restarting = true;
                page.message = Some((text.into(), false));
            }
            None => {
                page.busy = Some(job.busy.clone());
                page.progress = job.progress.clone();
            }
        }
    }
}

/// Files in a backup of an older version that a game and its patch shared: one question for each game, on the page's own
/// list. Nothing is written before the last one, and what comes back is shown after that as always.
#[derive(Clone, Debug)]
pub struct Asking {
    dir: PathBuf,
    /// Where the backup stands in the list.
    back: usize,
    pub questions: Vec<Unsorted>,
    pub at: usize,
    said: Answers,
}

impl Asking {
    pub fn question(&self) -> &Unsorted {
        &self.questions[self.at]
    }

    fn whose(&self, row: usize) -> Whose {
        match row {
            0 => Whose::Stay,
            1 => Whose::Original,
            n => self.question().editions.get(n - 2).map_or(Whose::Stay, |(_, key)| Whose::Edition(key.clone())),
        }
    }
}

#[derive(Default)]
pub struct BackupPage {
    /// None until listed.
    pub list: Option<Vec<Backup>>,
    pub saves: Vec<SavesBackup>,
    /// The saves were counted: what A would back up.
    pub plan: Option<Plan>,
    /// A saves backup was compared: what A would change.
    pub restore_plan: Option<RestorePlan>,
    /// Asked before that, when the backup doesn't say whose some of its files are.
    pub asking: Option<Asking>,
    /// What was answered, until the comparison with it is back.
    answered: Answers,
    /// Saves are being copied.
    pub progress: Option<Arc<Progress>>,
    pub sel: usize,
    /// A was pressed once on this row (Reset, a backup): the next A does it.
    pub confirm: Option<Row>,
    /// Work under way: what to say.
    pub busy: Option<String>,
    /// The last result: text, is an error.
    pub message: Option<(String, bool)>,
    /// A restore or a reset of the settings was confirmed: the page stays and takes nothing until it failed.
    pub held: bool,
    /// A restore or reset is done: pocket-ui starts again in a moment; nothing more is taken.
    pub restarting: bool,
}

impl BackupPage {
    pub fn new() -> BackupPage {
        BackupPage::default()
    }

    pub fn rows(&self) -> Vec<Row> {
        if let Some(a) = &self.asking {
            return (0..a.question().editions.len() + 2).map(Row::Whose).collect();
        }
        let mut rows = vec![Row::BackUpSaves, Row::BackUp, Row::Reset];
        rows.extend((0..self.saves.len()).map(Row::Saves));
        rows.extend((0..self.list.as_ref().map_or(0, Vec::len)).map(Row::Backup));
        rows
    }

    pub fn row(&self) -> Row {
        self.rows().get(self.sel).copied().unwrap_or(Row::BackUpSaves)
    }

    pub fn backup(&self, i: usize) -> Option<&Backup> {
        self.list.as_ref()?.get(i)
    }

    /// Whether a press or a tap does anything here now.
    pub fn takes_input(&self) -> bool {
        !self.held && !self.restarting
    }

    /// The backup the selection is on.
    fn chosen(&self) -> Option<PathBuf> {
        match self.row() {
            Row::Saves(i) => self.saves.get(i).map(|b| b.dir.clone()),
            Row::Backup(i) => self.backup(i).map(|b| b.dir.clone()),
            _ => None,
        }
    }

    pub fn press(&mut self, b: Button, confirm: Button, cancel: Button) -> Action {
        if !self.takes_input() {
            return Action::Nothing;
        }
        // Copying saves: the page stays, whatever moves or closes it would leave the player guessing. B stops it.
        if let Some(p) = &self.progress {
            if b == cancel {
                p.cancel.store(true, Ordering::Relaxed);
                self.busy = Some("Stopping".into());
            }
            return Action::Nothing;
        }
        let n = self.rows().len();
        let before = self.sel;
        let action = match b {
            b if b == cancel && self.asking.is_some() => {
                self.stop_asking();
                return Action::Nothing;
            }
            b if b == cancel && self.confirm.take().is_some() => Action::Nothing,
            b if b == cancel => Action::Close,
            Button::Up => {
                self.sel = (self.sel + n - 1) % n;
                Action::Nothing
            }
            Button::Down => {
                self.sel = (self.sel + 1) % n;
                Action::Nothing
            }
            Button::L1 => {
                self.sel = self.sel.saturating_sub(5);
                Action::Nothing
            }
            Button::R1 => {
                self.sel = (self.sel + 5).min(n - 1);
                Action::Nothing
            }
            _ if self.busy.is_some() => Action::Nothing,
            b if b == confirm => {
                let row = self.row();
                match row {
                    Row::Whose(n) => return self.answer(n),
                    Row::BackUp => {
                        self.busy = Some("Backing up".into());
                        Action::BackUp
                    }
                    Row::BackUpSaves => match self.plan.take().filter(|_| self.confirm == Some(row)) {
                        Some(plan) => {
                            self.confirm = None;
                            self.progress = Some(Arc::default());
                            self.busy = Some("Backing up your saves".into());
                            Action::BackUpSaves(plan)
                        }
                        None => {
                            self.message = None;
                            self.busy = Some("Counting your saves".into());
                            Action::MeasureSaves
                        }
                    },
                    Row::Saves(i) => match self.restore_plan.take().filter(|_| self.confirm == Some(row)) {
                        Some(plan) => {
                            self.confirm = None;
                            self.progress = Some(Arc::default());
                            self.busy = Some("Putting your saves back".into());
                            Action::RestoreSaves(plan)
                        }
                        None => match self.saves.get(i).map(|b| b.dir.clone()) {
                            Some(dir) => {
                                self.message = None;
                                self.busy = Some("Comparing with what is on the card".into());
                                self.answered = Answers::new();
                                Action::CompareSaves(dir, Answers::new())
                            }
                            None => Action::Nothing,
                        },
                    },
                    // Reset and restore change settings: a second A first.
                    _ if self.confirm != Some(row) => {
                        // The question goes where the last result stood.
                        self.message = None;
                        self.confirm = Some(row);
                        Action::Nothing
                    }
                    Row::Reset => {
                        self.confirm = None;
                        self.held = true;
                        self.busy = Some("Backing up, then resetting".into());
                        Action::Reset
                    }
                    Row::Backup(i) => {
                        self.confirm = None;
                        match self.backup(i).map(|b| b.dir.clone()) {
                            Some(dir) => {
                                self.held = true;
                                self.busy = Some("Backing up now, then restoring".into());
                                Action::Restore(dir)
                            }
                            None => Action::Nothing,
                        }
                    }
                }
            }
            _ => Action::Nothing,
        };
        if self.sel != before {
            self.confirm = None;
            self.message = None;
        }
        // Taken back, or moved away: the next A looks again, what it saw may be old by then.
        if self.confirm.is_none() {
            self.plan = None;
            self.restore_plan = None;
        }
        action
    }

    fn answer(&mut self, row: usize) -> Action {
        let Some(a) = self.asking.as_mut() else { return Action::Nothing };
        a.said.insert(a.question().id.clone(), a.whose(row));
        if a.at + 1 < a.questions.len() {
            a.at += 1;
            self.sel = 0;
            return Action::Nothing;
        }
        let (dir, said) = (a.dir.clone(), a.said.clone());
        self.stop_asking();
        self.busy = Some("Comparing with what is on the card".into());
        self.answered = said.clone();
        Action::CompareSaves(dir, said)
    }

    /// Back on the backup in the list.
    fn stop_asking(&mut self) {
        if let Some(a) = self.asking.take() {
            self.sel = a.back.min(self.rows().len() - 1);
        }
    }

    pub fn event(&mut self, e: Event) {
        match e {
            Event::Listed(list, saves) if self.asking.is_some() => {
                (self.list, self.saves) = (Some(list), saves);
                let first = self.asking.take().and_then(|a| Some((self.rows().iter().position(|r| matches!(r, Row::Saves(k) if self.saves[*k].dir == a.dir))?, a)));
                match first {
                    Some((back, a)) => self.asking = Some(Asking { back, ..a }),
                    // The backup is gone, and so is the question.
                    None => self.sel = 0,
                }
            }
            Event::Listed(list, saves) => {
                let (was, chosen) = (self.row(), self.chosen());
                self.list = Some(list);
                self.saves = saves;
                // The selection stays on its backup, whatever came in above it; an A that was pressed once was for that one.
                let same = (0..self.rows().len()).find(|i| {
                    let dir = match self.rows()[*i] {
                        Row::Saves(k) => Some(&self.saves[k].dir),
                        Row::Backup(k) => self.backup(k).map(|b| &b.dir),
                        _ => None,
                    };
                    chosen.is_some() && dir == chosen.as_ref()
                });
                self.sel = same.unwrap_or(self.sel).min(self.rows().len() - 1);
                if self.row() != was || same.is_none() && chosen.is_some() {
                    self.confirm = None;
                    self.plan = None;
                    self.restore_plan = None;
                }
            }
            Event::SavesMeasured(plan) => {
                self.busy = None;
                if self.row() != Row::BackUpSaves {
                    return;
                }
                if plan.items.is_empty() {
                    self.message = Some(("No saves or states on this card yet.".into(), false));
                } else if !plan.fits() {
                    let free = crate::storage::size(plan.free.unwrap_or(0));
                    self.message = Some((format!("Not enough space on the card: this needs {}, {free} are free.", crate::storage::size(plan.needed)), true));
                } else {
                    self.plan = Some(plan);
                    self.confirm = Some(Row::BackUpSaves);
                }
            }
            Event::SavesCompared(result) => {
                self.busy = None;
                if !matches!(self.row(), Row::Saves(_)) {
                    return;
                }
                match result {
                    Err(e) => self.message = Some((e, true)),
                    Ok(plan) if !plan.unsorted.is_empty() => {
                        // Asked again only about what changed meanwhile; the rest keeps its answer.
                        let said = std::mem::take(&mut self.answered);
                        self.asking = Some(Asking { dir: plan.dir, back: self.sel, questions: plan.unsorted, at: 0, said });
                        self.sel = 0;
                    }
                    Ok(plan) if plan.nothing_to_do() && !plan.waiting.is_empty() => {
                        self.message = Some((format!("Nothing to put back. {}", waiting_text(plan.waiting.len())), false));
                    }
                    Ok(plan) if plan.nothing_to_do() && plan.keep.is_empty() && plan.damaged == 0 => {
                        self.message = Some(("Everything in this backup is already on the card.".into(), false));
                    }
                    Ok(plan) if plan.nothing_to_do() => {
                        let text = if plan.damaged > 0 {
                            format!("Nothing to put back. Newer on the card: {}. Damaged in this backup: {}.", plan.keep.len(), plan.damaged)
                        } else {
                            format!("Nothing to put back. Newer on the card, staying: {}.", plan.keep.len())
                        };
                        self.message = Some((text, false));
                    }
                    Ok(plan) if !plan.fits() => {
                        let free = crate::storage::size(plan.free.unwrap_or(0));
                        self.message = Some((format!("Not enough space on the card: this needs {}, {free} are free.", crate::storage::size(plan.needed)), true));
                    }
                    Ok(plan) => {
                        self.restore_plan = Some(plan);
                        self.confirm = Some(self.row());
                    }
                }
            }
            Event::Done(result) => {
                self.busy = None;
                self.progress = None;
                if let Some(text) = result.as_ref().ok().and_then(Done::starts_again) {
                    self.restarting = true;
                    self.message = Some((text.into(), false));
                    return;
                }
                self.held = false;
                match result {
                    Ok(Done::SavesBackedUp(b)) => {
                        let (n, unreadable) = (b.manifest.items.len(), b.manifest.unreadable.len());
                        self.message = Some(if unreadable > 0 {
                            (format!("Files saved: {n}. Could not be read and missing: {unreadable}, the first: {}", b.manifest.unreadable[0]), true)
                        } else {
                            (format!("Files saved: {n}. In {}", b.dir.display()), false)
                        });
                        self.insert_saves(b);
                    }
                    Ok(Done::SavesRestored(r)) => {
                        let err = !r.failed.is_empty();
                        self.message = Some((restored_text(&r), err));
                        if let Some(b) = r.before {
                            self.insert_saves(b);
                        }
                    }
                    Ok(Done::BackedUp(b)) => {
                        self.message = Some((format!("Saved: {}", b.dir.display()), false));
                        // A list read meanwhile may have it already.
                        if !self.list.as_ref().is_some_and(|l| l.iter().any(|have| have.dir == b.dir)) {
                            if matches!(self.row(), Row::Backup(_)) {
                                self.sel += 1;
                            }
                            self.list.get_or_insert_with(Vec::new).insert(0, b);
                        }
                    }
                    Ok(Done::Reset(_) | Done::Restored(_)) => {}
                    Err(e) => self.message = Some((e, true)),
                }
            }
        }
    }

    /// A new saves backup on top of its list, the selection staying on the row it was on.
    fn insert_saves(&mut self, b: SavesBackup) {
        if matches!(self.row(), Row::Saves(_) | Row::Backup(_)) {
            self.sel += 1;
        }
        self.saves.insert(0, b);
    }

    /// The hint for A.
    /// The bar: what each key does now. While saves are copied only B (it stops the copy), nothing once stopping; while
    /// something else is under way B still goes back and A waits (audit 04.12.2026: "B Back · A Restore" stood there,
    /// A did nothing and B stopped the copy). Nothing while a restore or a reset replaces the settings.
    pub fn hints(&self) -> Vec<(&'static str, &'static str)> {
        if !self.takes_input() {
            return Vec::new();
        }
        if let Some(p) = &self.progress {
            return if p.cancel.load(Ordering::Relaxed) { Vec::new() } else { vec![("B", "Stop")] };
        }
        if self.busy.is_some() {
            return vec![("B", "Back")];
        }
        vec![("B", "Back"), ("A", self.a_hint())]
    }

    pub fn a_hint(&self) -> &'static str {
        match self.row() {
            Row::Whose(_) => "Choose",
            Row::BackUp => "Back up",
            r if self.confirm == Some(r) && r == Row::BackUpSaves => "Back up now",
            Row::BackUpSaves => "Count",
            r if self.confirm == Some(r) && r == Row::Reset => "Reset now",
            r if self.confirm == Some(r) => "Restore now",
            Row::Reset => "Reset",
            Row::Saves(_) | Row::Backup(_) => "Restore",
        }
    }
}

/// About files that stay in the backup because nobody knows, or nobody said, whose they are.
pub fn waiting_text(n: usize) -> String {
    format!("Not sorted yet, staying in the backup: {n}.")
}

/// What a finished restore of saves says.
fn restored_text(r: &Restored) -> String {
    if r.waiting > 0 && r.failed.is_empty() && !r.stopped {
        return format!("{} {}", restored_text(&Restored { waiting: 0, ..r.clone() }), waiting_text(r.waiting));
    }
    let (back, replaced, kept) = (r.put, r.replaced, r.kept);
    if let Some(first) = r.failed.first() {
        return format!("Back: {back}. Replaced: {replaced}. Could not be written: {}, the first: {first}", r.failed.len());
    }
    if r.stopped {
        return format!("Stopped. Back: {back}. Replaced: {replaced}. The rest is still in the backup.");
    }
    if kept > 0 {
        return format!("Back: {back}. Replaced: {replaced}. Newer on the card, stayed: {kept}. This backup still has its copies.");
    }
    format!("Back: {back}. Replaced: {replaced}.")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::backup::{Manifest, Reason};
    use crate::backup_saves as saves;

    const A: Button = Button::East;
    const B: Button = Button::South;

    fn backup(name: &str, created: u64) -> Backup {
        Backup {
            dir: PathBuf::from(format!("/b/{name}")),
            manifest: Manifest { version: 1, created, reason: Reason::Manual, app: "1".into(), files: vec!["settings.json".into()] },
            bytes: 100,
        }
    }

    fn page() -> BackupPage {
        let mut p = BackupPage::new();
        p.event(Event::Listed(vec![backup("new", 2), backup("old", 1)], Vec::new()));
        p.sel = 1;
        p
    }

    fn item(path: &str) -> saves::Item {
        saves::Item { path: path.into(), stored: format!("files/{path}"), bytes: 5, modified: 1, sha256: None }
    }

    fn plan(free: u64) -> Plan {
        Plan { items: vec![item("roms/gba/A.srm")], bytes: 5, free: Some(free), needed: 100, skipped: 0, second_card: false }
    }

    fn saves_backup(name: &str) -> SavesBackup {
        SavesBackup { dir: PathBuf::from(format!("/s/{name}")), manifest: saves::Manifest { version: 1, created: 5, reason: Reason::Manual, app: "1".into(), items: vec![item("roms/gba/A.srm")], unreadable: Vec::new(), unsorted: None } }
    }

    fn restore_plan(new: usize, keep: usize) -> RestorePlan {
        RestorePlan { dir: "/s/one".into(), new: (0..new).map(|_| item("roms/gba/A.srm")).collect(), replace: Vec::new(), keep: (0..keep).map(|_| "roms/gba/B.srm".to_string()).collect(), same: 0, damaged: 0, free: Some(1000), needed: 100, seen: Default::default(), shown: Default::default(), batteries: Default::default(), slots: Default::default(), unsorted: Vec::new(), waiting: Vec::new(), originals: Default::default() }
    }

    #[test]
    fn saves_are_counted_first_and_the_size_is_on_the_page_before_a_second_a_copies() {
        let mut p = page();
        p.sel = 0;
        assert_eq!(p.row(), Row::BackUpSaves);
        assert_eq!(p.a_hint(), "Count");
        assert_eq!(p.press(A, A, B), Action::MeasureSaves);
        assert_eq!(p.press(A, A, B), Action::Nothing, "one at a time");
        p.event(Event::SavesMeasured(plan(1000)));
        assert!(p.busy.is_none() && p.plan.is_some());
        assert_eq!(p.a_hint(), "Back up now");
        assert_eq!(p.press(A, A, B), Action::BackUpSaves(plan(1000)));
        assert!(p.progress.is_some());
        // While it copies the page takes no other press, and it answers: B stops it.
        assert_eq!(p.press(Button::Down, A, B), Action::Nothing);
        assert_eq!(p.sel, 0);
        assert_eq!(p.hints(), [("B", "Stop")], "the bar names B's stop, no A");
        assert_eq!(p.press(B, A, B), Action::Nothing);
        assert!(p.hints().is_empty(), "stopping: nothing more to press");
        assert!(p.progress.as_ref().unwrap().cancel.load(Ordering::Relaxed));
        p.event(Event::Done(Ok(Done::SavesBackedUp(saves_backup("made")))));
        assert!(p.progress.is_none() && p.busy.is_none());
        assert_eq!(p.saves.len(), 1);
        assert_eq!(p.rows()[3], Row::Saves(0));
        assert!(p.message.as_ref().is_some_and(|m| !m.1 && m.0.contains("/s/made")));
    }

    #[test]
    fn what_doesnt_fit_or_isnt_there_is_said_and_nothing_can_be_started() {
        let mut p = page();
        p.sel = 0;
        p.press(A, A, B);
        p.event(Event::SavesMeasured(plan(99)));
        assert!(p.plan.is_none() && p.confirm.is_none());
        assert!(p.message.as_ref().is_some_and(|m| m.1 && m.0.starts_with("Not enough space")), "{:?}", p.message);
        p.press(A, A, B);
        let mut none = plan(1000);
        none.items.clear();
        p.event(Event::SavesMeasured(none));
        assert!(p.plan.is_none() && p.message.as_ref().is_some_and(|m| !m.1 && m.0.starts_with("No saves")));
    }

    #[test]
    fn taking_it_back_or_moving_away_counts_again() {
        let mut p = page();
        p.sel = 0;
        p.press(A, A, B);
        p.event(Event::SavesMeasured(plan(1000)));
        assert_eq!(p.press(B, A, B), Action::Nothing);
        assert!(p.plan.is_none() && p.confirm.is_none());
        assert_eq!(p.press(A, A, B), Action::MeasureSaves);
        p.event(Event::SavesMeasured(plan(1000)));
        p.press(Button::Down, A, B);
        assert!(p.plan.is_none());
        p.press(Button::Up, A, B);
        assert_eq!(p.press(A, A, B), Action::MeasureSaves);
        // An answer for a row left in the meantime asks nothing of it.
        p.press(Button::Down, A, B);
        p.event(Event::SavesMeasured(plan(1000)));
        assert!(p.plan.is_none() && p.confirm.is_none() && p.busy.is_none());
    }

    #[test]
    fn a_restore_of_saves_says_what_it_would_change_first_and_keeping_newer_files_is_said() {
        let mut p = page();
        p.event(Event::Listed(vec![backup("new", 2)], vec![saves_backup("one")]));
        p.sel = 3;
        assert_eq!(p.row(), Row::Saves(0));
        assert_eq!(p.press(A, A, B), Action::CompareSaves(PathBuf::from("/s/one"), Answers::new()));
        p.event(Event::SavesCompared(Ok(restore_plan(2, 1))));
        assert_eq!(p.a_hint(), "Restore now");
        assert_eq!(p.press(A, A, B), Action::RestoreSaves(restore_plan(2, 1)));
        p.event(Event::Done(Ok(Done::SavesRestored(Restored { put: 2, replaced: 0, kept: 1, waiting: 0, failed: Vec::new(), stopped: false, before: Some(saves_backup("before")) }))));
        assert_eq!(p.saves[p.sel - 3].dir, PathBuf::from("/s/one"), "the selection stays on the backup just restored");
        assert!(!p.restarting, "saves need no new start");
        assert!(p.message.as_ref().is_some_and(|m| !m.1 && m.0.contains("Newer on the card, stayed: 1")), "{:?}", p.message);

        p.press(A, A, B);
        p.event(Event::SavesCompared(Ok(restore_plan(0, 0))));
        assert!(p.restore_plan.is_none() && p.message.as_ref().is_some_and(|m| m.0.contains("already on the card")));
        p.press(A, A, B);
        p.event(Event::SavesCompared(Ok(restore_plan(0, 3))));
        assert!(p.restore_plan.is_none() && p.message.as_ref().is_some_and(|m| m.0.contains("Newer on the card, staying: 3")));
        p.press(A, A, B);
        p.event(Event::SavesCompared(Err("The backup's list can't be read. Nothing was changed.".into())));
        assert!(p.message.as_ref().is_some_and(|m| m.1));
        // Failed files are named.
        p.progress = Some(Arc::default());
        p.event(Event::Done(Ok(Done::SavesRestored(Restored { put: 1, replaced: 0, kept: 0, waiting: 0, failed: vec!["roms/gba/Zelda: x.srm".into()], stopped: false, before: None }))));
        assert!(p.message.as_ref().is_some_and(|m| m.1 && m.0.contains("Zelda: x.srm")));
    }

    const REFUSED: &str = "The backup's list can't be read. Nothing was changed.";

    /// The page with Reset or the older backup confirmed, and its job under way.
    fn confirmed(row: usize) -> (BackupPage, Jobs, u64) {
        let (mut p, mut jobs) = (page(), Jobs::default());
        p.sel = row;
        assert_eq!(p.press(A, A, B), Action::Nothing);
        assert_eq!(p.press(B, A, B), Action::Nothing, "B takes the question back, the page stays");
        assert!(!p.held && p.confirm.is_none() && p.press(A, A, B) == Action::Nothing);
        assert!(!jobs.hold());
        assert!(matches!(p.press(A, A, B), Action::Reset | Action::Restore(_)));
        let id = jobs.start(&p).unwrap();
        (p, jobs, id)
    }

    #[test]
    fn restore_guard_the_page_takes_nothing_until_the_job_failed_or_pocket_ui_starts_again() {
        for row in [2, 4] {
            let (mut p, mut jobs, id) = confirmed(row);
            let all = [A, B, Button::Up, Button::Down, Button::L1, Button::R1, Button::Mode, Button::Start, Button::Select];
            for b in all {
                assert_eq!(p.press(b, A, B), Action::Nothing, "{b:?}");
                assert!(p.sel == row && p.confirm.is_none() && p.busy.is_some(), "{b:?}");
            }
            assert!(p.hints().is_empty(), "the bar offers no B that does nothing");
            assert!(jobs.hold() && jobs.replacing() && jobs.writing());
            assert_eq!(jobs.start(&p), None, "no second one");

            let failed = Event::Done(Err(REFUSED.into()));
            assert!(jobs.takes(id, &failed));
            p.event(failed);
            assert!(!jobs.hold() && !jobs.writing() && p.takes_input());
            assert_eq!(p.message, Some((REFUSED.to_string(), true)));
            assert_eq!(p.hints().first(), Some(&("B", "Back")));

            p.press(A, A, B);
            assert!(matches!(p.press(A, A, B), Action::Reset | Action::Restore(_)), "tried again");
            let again = jobs.start(&p).unwrap();
            let done = Event::Done(Ok(if row == 2 { Done::Reset(backup("before", 4)) } else { Done::Restored(backup("before", 4)) }));
            assert!(!jobs.takes(id, &done), "the first one's end is no end of the second");
            assert!(jobs.takes(again, &done));
            p.event(done);
            assert!(jobs.hold() && !jobs.replacing() && p.restarting);
            for b in all {
                assert_eq!(p.press(b, A, B), Action::Nothing, "{b:?}");
            }
            assert!(p.hints().is_empty());
            assert_eq!(jobs.start(&p), None, "nothing more before the new start");
            assert!(!jobs.takes(again, &Event::Done(Err(REFUSED.into()))) && jobs.hold(), "it ends once");
        }
    }

    #[test]
    fn restore_guard_an_answer_that_came_late_changes_nothing() {
        let mut jobs = Jobs::default();
        let (first, look) = (jobs.list(), jobs.look());
        jobs.closed();
        let second = jobs.list();
        assert!(!jobs.takes(first, &Event::Listed(Vec::new(), Vec::new())), "the list of a page that is gone");
        assert!(jobs.takes(second, &Event::Listed(Vec::new(), Vec::new())));
        assert!(!jobs.takes(look, &Event::SavesMeasured(plan(1000))), "counted for a page that is gone");
        let look = jobs.look();
        assert!(!jobs.takes(look - 1, &Event::SavesCompared(Err(String::new()))));
        assert!(jobs.takes(look, &Event::SavesCompared(Err(String::new()))));

        let (_, mut jobs, id) = confirmed(4);
        for stale in [0, id - 1, id + 1] {
            assert!(!jobs.takes(stale, &Event::Done(Err(REFUSED.into()))) && !jobs.takes(stale, &Event::Done(Ok(Done::Restored(backup("x", 1))))));
        }
        let list = jobs.list();
        assert!(jobs.takes(list, &Event::Listed(Vec::new(), Vec::new())), "a list may come while it runs");
        assert!(jobs.replacing(), "and lets nothing go");
    }

    #[test]
    fn restore_guard_a_page_opened_during_the_job_shows_it() {
        let (_, mut jobs, id) = confirmed(4);
        let mut p = BackupPage::new();
        jobs.show_on(&mut p);
        assert_eq!(p.busy.as_deref(), Some("Backing up now, then restoring"));
        assert!(!p.takes_input() && p.hints().is_empty());
        jobs.takes(id, &Event::Done(Ok(Done::Restored(backup("before", 4)))));
        let mut p = BackupPage::new();
        jobs.show_on(&mut p);
        assert!(p.restarting && p.message.is_some_and(|m| m.0.starts_with("Restored.")));

        // A backup of the saves goes on with B as its Stop.
        let (mut p, mut jobs) = (page(), Jobs::default());
        p.sel = 0;
        p.press(A, A, B);
        p.event(Event::SavesMeasured(plan(1000)));
        assert!(matches!(p.press(A, A, B), Action::BackUpSaves(_)));
        let id = jobs.start(&p).unwrap();
        assert!(jobs.writing() && !jobs.hold() && !jobs.replacing());
        let mut other = BackupPage::new();
        jobs.show_on(&mut other);
        assert_eq!(other.hints(), [("B", "Stop")]);
        other.press(B, A, B);
        assert!(p.progress.unwrap().cancel.load(Ordering::Relaxed));
        assert!(jobs.takes(id, &Event::Done(Ok(Done::SavesBackedUp(saves_backup("made"))))) && !jobs.writing());
    }

    /// A failed restore leaves the backup it made before in the list: the selection stays on the one that was chosen, so the
    /// next two presses restore that one.
    #[test]
    fn restore_guard_a_new_list_keeps_the_selection_on_its_backup() {
        let mut p = page();
        p.sel = 4;
        p.press(A, A, B);
        p.event(Event::Listed(vec![backup("before", 3), backup("new", 2), backup("old", 1)], Vec::new()));
        assert_eq!((p.sel, p.confirm), (5, None));
        assert_eq!(p.press(A, A, B), Action::Nothing);
        assert_eq!(p.press(A, A, B), Action::Restore(PathBuf::from("/b/old")));

        let mut p = page();
        p.sel = 3;
        p.press(A, A, B);
        p.event(Event::Listed(vec![backup("old", 1)], Vec::new()));
        assert_eq!((p.sel, p.confirm), (3, None), "the chosen one is gone: another one isn't confirmed");

        let mut p = page();
        p.press(A, A, B);
        p.event(Event::Listed(vec![backup("newest", 3), backup("new", 2)], Vec::new()));
        p.event(Event::Done(Ok(Done::BackedUp(backup("newest", 3)))));
        assert_eq!(p.list.unwrap().len(), 2, "listed once");
    }

    #[test]
    fn backing_up_is_one_press_and_lands_on_top_of_the_list() {
        let mut p = page();
        assert_eq!(p.press(A, A, B), Action::BackUp);
        assert_eq!(p.press(A, A, B), Action::Nothing, "one at a time");
        p.event(Event::Done(Ok(Done::BackedUp(backup("newest", 3)))));
        assert_eq!(p.backup(0).unwrap().dir, PathBuf::from("/b/newest"));
        assert_eq!(p.rows().len(), 6);
    }

    #[test]
    fn reset_and_restore_take_a_second_a_and_then_pocket_ui_starts_again() {
        let mut p = page();
        p.sel = 2;
        assert_eq!(p.press(A, A, B), Action::Nothing);
        assert_eq!(p.a_hint(), "Reset now");
        assert_eq!(p.press(B, A, B), Action::Nothing, "B takes it back");
        assert_eq!(p.press(A, A, B), Action::Nothing);
        assert_eq!(p.press(A, A, B), Action::Reset);
        p.event(Event::Done(Ok(Done::Reset(backup("before", 4)))));
        assert!(p.restarting);
        assert_eq!(p.press(B, A, B), Action::Nothing, "nothing more while it starts again");

        let mut p = page();
        p.sel = 4;
        p.press(A, A, B);
        p.press(Button::Up, A, B);
        assert_eq!(p.confirm, None, "moving away takes it back");
        p.press(Button::Down, A, B);
        p.press(A, A, B);
        assert_eq!(p.press(A, A, B), Action::Restore(PathBuf::from("/b/old")));
        p.event(Event::Done(Err("The backup's list can't be read. Nothing was changed.".into())));
        assert!(!p.restarting && p.message.as_ref().is_some_and(|m| m.1));
    }

    fn question(id: &str, editions: usize) -> Unsorted {
        Unsorted { id: id.into(), group: crate::softpatch::Group::Saves, system: "gba".into(), name: id.into(), files: 1, modified: 1, editions: (0..editions).map(|n| (format!("P{n}"), format!("k{n}"))).collect() }
    }

    /// One question for each game, answered on the page's list; the comparison with the answers comes back as the usual plan.
    #[test]
    fn old_files_are_asked_about_before_anything_comes_back() {
        let mut p = BackupPage::new();
        p.event(Event::Listed(Vec::new(), vec![saves_backup("two"), saves_backup("one")]));
        p.sel = 4;
        assert_eq!(p.row(), Row::Saves(1));
        assert_eq!(p.press(A, A, B), Action::CompareSaves("/s/one".into(), Answers::new()));
        let ask = || RestorePlan { unsorted: vec![question("a", 2), question("b", 0)], ..restore_plan(0, 0) };
        p.event(Event::SavesCompared(Ok(ask())));
        assert_eq!((p.rows().len(), p.sel, p.a_hint(), p.restore_plan.is_none()), (4, 0, "Choose", true), "leaving them comes first");
        // Called off: back on the backup, and nothing is kept of it.
        p.press(Button::Down, A, B);
        assert_eq!(p.press(B, A, B), Action::Nothing);
        assert_eq!((p.row(), p.asking.is_none(), p.busy.is_none()), (Row::Saves(1), true, true));

        p.press(A, A, B);
        p.event(Event::SavesCompared(Ok(ask())));
        for _ in 0..3 {
            p.press(Button::Down, A, B);
        }
        assert_eq!(p.press(A, A, B), Action::Nothing);
        assert_eq!((p.rows().len(), p.sel, p.asking.as_ref().unwrap().question().id.as_str()), (2, 0, "b"));
        p.press(Button::Down, A, B);
        // The list comes in again with a newer backup on top.
        p.event(Event::Listed(Vec::new(), vec![saves_backup("three"), saves_backup("two"), saves_backup("one")]));
        assert_eq!(p.row(), Row::Whose(1));
        let said = Answers::from([("a".to_string(), Whose::Edition("k1".into())), ("b".to_string(), Whose::Original)]);
        assert_eq!(p.press(A, A, B), Action::CompareSaves("/s/one".into(), said));
        assert_eq!((p.row(), p.busy.is_some()), (Row::Saves(2), true));
        p.event(Event::SavesCompared(Ok(restore_plan(2, 0))));
        assert!(matches!(p.press(A, A, B), Action::RestoreSaves(_)));
    }

    #[test]
    fn what_stays_in_the_backup_is_said() {
        let mut p = BackupPage::new();
        p.event(Event::Listed(Vec::new(), vec![saves_backup("one")]));
        p.sel = 3;
        p.event(Event::SavesCompared(Ok(RestorePlan { waiting: vec!["roms/gba/A.srm".into(); 3], ..restore_plan(0, 0) })));
        assert_eq!(p.message.as_ref().unwrap().0, "Nothing to put back. Not sorted yet, staying in the backup: 3.");
        let done = Restored { put: 2, replaced: 0, kept: 0, waiting: 3, failed: Vec::new(), stopped: false, before: None };
        assert_eq!(restored_text(&done), "Back: 2. Replaced: 0. Not sorted yet, staying in the backup: 3.");
    }
}
