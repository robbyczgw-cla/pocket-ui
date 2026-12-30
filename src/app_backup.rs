//! Part of the pocket-ui binary: the App's side of `pocket_ui::backup` and `pocket_ui::backup_page`.
//! Settings > Backup & reset: back up the saves, or pocket-ui's settings and library notes, to a dated folder on the card,
//! restore one, or reset the settings (after a backup). Every file operation runs on a thread; after a restore or a reset of
//! the settings pocket-ui starts again (as after an app update), so nothing in memory writes the old values back.
//!
//! From the second A on until then, or until it failed, that job holds pocket-ui ([`App::settings_replaced`]): no button, no
//! touch and no browser changes anything that would be gone with the new start, whether the page is there or not.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use std::sync::atomic::Ordering;

use pocket_ui::backup::{self, Backup, Manifest, Reason, BUSY};
use pocket_ui::backup_saves::{self as saves, Plan, RestorePlan, SavesBackup};
use pocket_ui::softpatch::Group;
use pocket_ui::storage::size;
use pocket_ui::backup_page::{waiting_text, Action, BackupPage, Done, Event, Jobs, Row};
use pocket_ui::gfx::Canvas;
use pocket_ui::pad::{Button, PadEvent};
use pocket_ui::palette::*;
use pocket_ui::text::Face;
use pocket_ui::touch::Area;

use super::{App, SettingsPage, UserEvent, CANCEL, CONFIRM, NU_BTN_PAD, NU_PAD, NU_SMALL};

/// The name in the Settings list, to come back to.
pub(crate) const SETTINGS_NAME: &str = "Backup & reset";
/// Below the list: what the selected row does.
const DETAILS_H: i32 = 290;
/// After a restore or a reset: how long the page says so before pocket-ui starts again.
const RESTART_AFTER: Duration = Duration::from_millis(1500);

/// What the App keeps: the open page, and the jobs, which go on without it.
#[derive(Default)]
pub(crate) struct BackupUi {
    page: Option<BackupPage>,
    jobs: Jobs,
    /// The folders of the backups, as the page was opened with them: a job writes where the list was read.
    root: PathBuf,
    saves_root: PathBuf,
    /// What came while the settings were being replaced and is saved in one of their files ([`waits`]), in order. A job that failed
    /// gives it back; after a new start the files say what was restored.
    later: Vec<UserEvent>,
}

/// What an answer from a job's thread asks of the App.
#[derive(Debug, PartialEq)]
enum After {
    Nothing,
    /// The settings were replaced.
    StartAgain,
    /// The job failed; the page says why when there is one.
    Failed(String),
}

impl BackupUi {
    fn opened(&mut self, root: PathBuf, saves_root: PathBuf) {
        if !self.jobs.writing() {
            (self.root, self.saves_root) = (root, saves_root);
        }
        self.jobs.closed();
        let mut page = BackupPage::new();
        self.jobs.show_on(&mut page);
        self.page = Some(page);
    }

    /// The answer number `id`, for the page when it is open. One that nobody waits for any more does nothing.
    fn answer(&mut self, id: u64, e: Event) -> After {
        if !self.jobs.takes(id, &e) {
            return After::Nothing;
        }
        let after = match &e {
            Event::Done(Ok(Done::Reset(_) | Done::Restored(_))) => After::StartAgain,
            Event::Done(Err(why)) => After::Failed(why.clone()),
            _ => After::Nothing,
        };
        if let Some(page) = self.page.as_mut() {
            page.event(e);
        }
        after
    }

    /// When pocket-ui may start again, for whatever reason it wants to (`Updates::restart_at`): not while the settings are half
    /// replaced.
    pub(crate) fn restart_at(&self, at: Option<Instant>) -> Option<Instant> {
        at.filter(|_| !self.jobs.replacing())
    }

    /// A browser's edit, handed back unless it would be lost with the new start; then the browser hears that it wasn't saved.
    pub(crate) fn let_edit_in(&self, e: super::app_web::Event) -> Option<super::app_web::Event> {
        use super::app_web::{take_edit, Event as Web};
        use pocket_ui::web::Edit;
        match e {
            // These two only say that files came; what they changed on the card is there after the new start too.
            Web::Edit(edit @ (Edit::LibraryChanged(_) | Edit::MigrationBundleRestored), reply) => Some(Web::Edit(edit, reply)),
            Web::Edit(edit, reply) if self.jobs.hold() => {
                take_edit(edit, &reply, |_| Err(BUSY.into()));
                None
            }
            e => Some(e),
        }
    }
}

/// Whether `ev` stays out while the settings are being replaced: every press, stick and touch. The power key and the lid go on,
/// as do a button let go and what isn't the player's; asleep or with the power menu open (`not_ours`) everything does, because
/// then it goes to those.
fn stays_out(ev: &UserEvent, not_ours: bool) -> bool {
    match ev {
        UserEvent::Pad(PadEvent::Button { button: Button::Power, .. }) => false,
        UserEvent::Pad(PadEvent::Button { pressed: true, .. } | PadEvent::Axis { .. }) => !not_ours,
        ev => super::ends_key_repeats(ev) && !not_ours,
    }
}

/// Whether `ev` is the end of something begun before that is saved in one of the files being replaced: Tailscale took the new
/// name, Syncthing was switched.
fn waits(ev: &UserEvent) -> bool {
    use pocket_ui::{sync_page, tailscale_page};
    matches!(ev, UserEvent::Tailscale(tailscale_page::Event::HostnameSet { .. }) | UserEvent::Sync(sync_page::Event::Switched { .. }))
}

/// The journeys (`tests/user_journeys.rs`) stop a restore or a reset between the backup it made and its first change: it says
/// so in `backup-held`, and goes on when the other end of the pipe `backup-hold` was opened and closed.
fn journeys_hold() {
    let Some(dir) = super::test_driver_dir() else { return };
    let hold = dir.join("backup-hold");
    if hold.exists() {
        use std::io::Write;
        let held = std::fs::OpenOptions::new().create(true).append(true).open(dir.join("backup-held"));
        let _ = held.and_then(|mut f| f.write_all(b"held\n"));
        let _ = std::fs::read(&hold);
    }
}

fn now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

impl App {
    pub(crate) fn open_backup(&mut self) -> Option<SettingsPage> {
        self.open_backup_at(PathBuf::from(backup::ROOT), PathBuf::from(saves::ROOT))
    }

    /// The normal page and reader, with card roots supplied by the journey harness.
    pub(crate) fn open_backup_at(&mut self, root: PathBuf, saves_root: PathBuf) -> Option<SettingsPage> {
        self.backup.opened(root, saves_root);
        self.backup_list();
        Some(SettingsPage::Backup)
    }

    /// The backups on the card, read on a thread.
    fn backup_list(&mut self) {
        let (id, proxy) = (self.backup.jobs.list(), self.proxy.clone());
        let (root, saves_root) = (self.backup.root.clone(), self.backup.saves_root.clone());
        std::thread::spawn(move || {
            let _ = proxy.send_event(UserEvent::Backup(id, Event::Listed(backup::list(&root), saves::list(&saves_root))));
        });
    }

    pub(crate) fn backup_input(&mut self, b: Button) -> Option<SettingsPage> {
        let back = Some(SettingsPage::List(super::settings_row(SETTINGS_NAME)));
        let Some(page) = self.backup.page.as_mut() else { return back };
        let (proxy, data_dir, app) = (self.proxy.clone(), self.data_dir.clone(), pocket_ui::update::app_version().to_string());
        let (root, saves_root) = (self.backup.root.clone(), self.backup.saves_root.clone());
        let storage = PathBuf::from(saves::STORAGE);
        let job: Option<Box<dyn FnOnce() -> Result<Done, String> + Send>> = match page.press(b, CONFIRM, CANCEL) {
            Action::Nothing => None,
            Action::Close => {
                self.backup.page = None;
                self.backup.jobs.closed();
                return back;
            }
            Action::BackUp => Some(Box::new(move || backup::create(&data_dir, &root, Reason::Manual, now(), &app).map(Done::BackedUp))),
            Action::Reset => Some(Box::new(move || backup::reset_with(&data_dir, &root, now(), &app, journeys_hold).map(Done::Reset))),
            Action::Restore(dir) => Some(Box::new(move || backup::restore_with(&data_dir, &dir, &root, now(), &app, journeys_hold).map(Done::Restored))),
            Action::MeasureSaves => {
                let (id, proxy) = (self.backup.jobs.look(), proxy.clone());
                std::thread::spawn(move || {
                    let _ = proxy.send_event(UserEvent::Backup(id, Event::SavesMeasured(saves::measure(&storage, &saves_root, saves::second_card()))));
                });
                None
            }
            Action::CompareSaves(dir, answers) => {
                let (id, proxy) = (self.backup.jobs.look(), proxy.clone());
                std::thread::spawn(move || {
                    let _ = proxy.send_event(UserEvent::Backup(id, Event::SavesCompared(saves::compare_as(&dir, &storage, &saves_root, &answers))));
                });
                None
            }
            Action::BackUpSaves(plan) => {
                let progress = page.progress.clone().unwrap_or_default();
                Some(Box::new(move || saves::create(&storage, &saves_root, &plan.items, Reason::Manual, now(), &app, &progress).map(Done::SavesBackedUp)))
            }
            Action::RestoreSaves(plan) => {
                let progress = page.progress.clone().unwrap_or_default();
                Some(Box::new(move || {
                    pocket_ui::save_history::guard_external_save_write(
                        &pocket_ui::save_history::default_root(),
                        |why| why,
                        |_| saves::restore(&plan, &storage, &saves_root, now(), &app, &progress).map(Done::SavesRestored),
                    )
                }))
            }
        };
        if let Some(job) = job {
            // Before its thread: no event comes between the second A and the hold.
            let Some(id) = self.backup.page.as_ref().and_then(|page| self.backup.jobs.start(page)) else { return Some(SettingsPage::Backup) };
            if self.backup.jobs.hold() {
                self.let_go_of_input();
            }
            std::thread::spawn(move || {
                let result = job();
                match &result {
                    Ok(d) => println!("backup: {d:?}"),
                    Err(e) => eprintln!("backup: {e}"),
                }
                let _ = proxy.send_event(UserEvent::Backup(id, Event::Done(result)));
            });
        }
        Some(SettingsPage::Backup)
    }

    pub(crate) fn backup_event(&mut self, id: u64, e: Event) {
        match self.backup.answer(id, e) {
            After::Nothing => {}
            // Like after an app update: the launcher starts pocket-ui again, which reads the files afresh.
            After::StartAgain => {
                self.updates.restart_at.get_or_insert(Instant::now() + RESTART_AFTER);
            }
            After::Failed(why) => {
                if self.backup.page.is_none() || self.settings_page != Some(SettingsPage::Backup) {
                    self.warn(why);
                }
                // The backup it made first is the way back, so the list has it.
                self.backup_list();
                // What the other devices changed meanwhile (`sync_or_wait`).
                self.library_sync_after_game();
                for ev in std::mem::take(&mut self.backup.later) {
                    let _ = self.proxy.send_event(ev);
                }
            }
        }
    }

    /// A restore or a reset of the settings is under way, or done and pocket-ui about to start again: what would be saved now is
    /// in no backup, or written over what was just put back.
    pub(crate) fn settings_replaced(&self) -> bool {
        self.backup.jobs.hold()
    }

    /// `ev` again, unless it stays out while [`Self::settings_replaced`] (`stays_out`) or has to wait for the end of that (`waits`).
    pub(crate) fn settings_replaced_lets_in(&mut self, ev: UserEvent) -> Option<UserEvent> {
        if !self.settings_replaced() {
            return Some(ev);
        }
        if waits(&ev) {
            self.backup.later.push(ev);
            return None;
        }
        let not_ours = self.sys.power_menu_open() || self.sleep.state() != pocket_ui::sleep::State::Awake;
        (!stays_out(&ev, not_ours)).then_some(ev)
    }

    /// What was held or begun as the job starts does nothing more: no repeat, no hold that opens something, no tap that ends.
    fn let_go_of_input(&mut self) {
        self.held = None;
        self.home_tap = false;
        self.exit_since = None;
        self.tv_sheet = None;
        self.start_tap.disarm();
        self.select_key.disarm();
        self.box_key.disarm();
        self.sys.cancel_home_tap();
        self.touch_rec.reset();
    }

    /// What a sync brought from the other devices waits while the settings are being replaced: a restore that failed takes it
    /// then, and after a new start the next pass finds it again.
    pub(crate) fn sync_or_wait(&mut self, e: pocket_ui::sync_page::Event) {
        match e {
            pocket_ui::sync_page::Event::Library(out) if self.settings_replaced() => self.sync.get_mut().library_waiting = Some(out),
            e => self.sync_event(e),
        }
    }

    /// The journeys' browser: a favourite set through the same door as a real one's, and its answer in `web-answer`.
    pub(crate) fn journeys_web_star(&mut self, dir: PathBuf, system: &str, path: &str) {
        use super::app_web::{take_edit, Event as Web};
        let (reply, wait) = pocket_ui::web::EditReply::new();
        let name = Path::new(path).file_stem().unwrap_or_default().to_string_lossy().into_owned();
        let edit = pocket_ui::web::Edit::Favorite { system: system.into(), name, path: path.into(), on: true };
        // The server is off here, so the edit is applied without asking for it (`App::web_event`).
        if let Some(Web::Edit(edit, reply)) = self.backup.let_edit_in(Web::Edit(edit, reply)) {
            take_edit(edit, &reply, |edit| self.web_apply(edit));
        }
        let answer = format!("{:?}\n", wait.answer(Duration::ZERO));
        std::fs::write(dir.join("web-answer"), answer).unwrap();
    }

    /// The journeys' Tailscale: it took the new name `name`, as its thread says at the end.
    pub(crate) fn journeys_tailscale_name(&self, name: &str) {
        let done = pocket_ui::tailscale_page::Event::HostnameSet { name: name.into(), result: Ok(()) };
        let _ = self.proxy.send_event(UserEvent::Tailscale(done));
    }

    /// The journeys take the page away while its job runs.
    pub(crate) fn journeys_backup_gone(&mut self) -> Option<SettingsPage> {
        self.backup.page = None;
        None
    }

    /// Where the page's selection stands: a change is what the menu sounds and haptics answer.
    pub(crate) fn backup_row(&self) -> Option<(usize, bool, bool)> {
        self.backup.page.as_ref().map(|p| (p.sel, p.confirm.is_some(), p.busy.is_some()))
    }

    /// A job is under way: no idle sleep, or it stops halfway until someone wakes the handheld.
    pub(crate) fn backup_working(&self) -> bool {
        self.backup.jobs.writing() || self.backup.page.as_ref().is_some_and(|p| p.busy.is_some())
    }

    pub(crate) fn backup_animating(&self) -> bool {
        self.backup.page.as_ref().is_some_and(|p| p.busy.is_some() || p.list.is_none())
    }

    /// `--snapshot backup[:<row>][:reset|:restore|:restoring|:done|:empty|:saves-counted|:saves-copying|:saves-full|:saves-restore|:saves-whose|:saves-whose-states|:saves-done]`:
    /// the page with made-up backups.
    pub(crate) fn backup_snapshot(&mut self, state: &str) -> bool {
        let Some(rest) = state.strip_prefix("backup") else { return false };
        let mut parts = rest.trim_start_matches(':').split(':');
        let first = parts.next().unwrap_or("");
        let (row, mode) = match first.parse::<usize>() {
            Ok(r) => (r, parts.next().unwrap_or("")),
            Err(_) => (0, first),
        };
        let made = |name: &str, created: u64, reason: Reason, files: usize| Backup {
            dir: Path::new(backup::ROOT).join(name),
            manifest: Manifest { version: 1, created, reason, app: "0.9.0".into(), files: (0..files).map(|i| format!("f{i}")).collect() },
            bytes: files as u64 * 3100,
        };
        let list = if mode == "empty" {
            Vec::new()
        } else {
            vec![
                made("2026-10-23_1420", 1_792_765_200, Reason::Manual, 14),
                made("2026-10-20_0905", 1_792_487_100, Reason::BeforeReset, 12),
                made("2026-10-12_2131", 1_791_833_460, Reason::Manual, 9),
            ]
        };
        let item = |path: &str, bytes: u64| saves::Item { path: path.into(), stored: format!("files/{path}"), bytes, modified: 1_792_000_000, sha256: None };
        let saves_made = |name: &str, created: u64, reason: Reason| SavesBackup {
            dir: Path::new(saves::ROOT).join(name),
            manifest: saves::Manifest { version: 1, created, reason, app: "0.9.0".into(), items: vec![item("roms/gba/Game.srm", 3_550_000); 412], unreadable: Vec::new(), unsorted: None },
        };
        let saves_list = if mode == "empty" { Vec::new() } else { vec![saves_made("2026-10-23_1430", 1_792_765_800, Reason::Manual)] };
        let counted = Plan { items: vec![item("roms/gba/Game.srm", 3_550_000); 412], bytes: 1_460_000_000, free: Some(18_300_000_000), needed: 1_530_000_000, skipped: 0, second_card: false };
        let mut page = BackupPage::new();
        page.event(Event::Listed(list, saves_list));
        page.sel = row.min(page.rows().len() - 1);
        match mode {
            "reset" => {
                page.sel = 2;
                page.press(Button::East, Button::East, Button::South);
            }
            "restore" | "restoring" => {
                page.sel = 5;
                for _ in 0..if mode == "restore" { 1 } else { 2 } {
                    page.press(Button::East, Button::East, Button::South);
                }
            }
            "saves-counted" | "saves-copying" | "saves-card" => {
                page.sel = 0;
                let second_card = mode == "saves-card";
                page.event(Event::SavesMeasured(Plan { second_card, ..counted }));
                if mode == "saves-copying" {
                    page.press(Button::East, Button::East, Button::South);
                    if let Some(p) = &page.progress {
                        p.total.store(412, Ordering::Relaxed);
                        p.done.store(137, Ordering::Relaxed);
                    }
                }
            }
            "saves-full" => {
                page.sel = 0;
                page.event(Event::SavesMeasured(Plan { free: Some(300_000_000), ..counted }));
            }
            "saves-restore" => {
                page.sel = 3;
                page.event(Event::SavesCompared(Ok(RestorePlan {
                    dir: Path::new(saves::ROOT).join("2026-10-23_1430"),
                    new: vec![item("roms/gba/Game.srm", 20_000); 390],
                    replace: vec![item("roms/gba/Other.srm", 20_000); 12],
                    keep: vec!["roms/gba/Newer.srm".into(); 3],
                    same: 7,
                    damaged: 0,
                    free: Some(18_300_000_000),
                    needed: 1_530_000_000,
                    seen: Default::default(),
                    shown: Default::default(),
                    batteries: Default::default(),
                    slots: Default::default(),
                    unsorted: Vec::new(),
                    waiting: Vec::new(),
                    originals: Default::default(),
                })));
            }
            "saves-whose" | "saves-whose-states" => {
                page.sel = 3;
                let (group, kind, files) = if mode == "saves-whose" { (Group::Saves, "saves", 2) } else { (Group::States, "states", 5) };
                let entry = |name: &str, editions: Vec<(String, String)>| saves::Unsorted {
                    id: format!("{kind}:roms/gba/{name}"),
                    group,
                    system: "gba".into(),
                    name: name.into(),
                    files,
                    modified: 1_792_000_000,
                    editions,
                };
                page.event(Event::SavesCompared(Ok(RestorePlan {
                    dir: Path::new(saves::ROOT).join("2026-10-23_1430"),
                    new: Vec::new(),
                    replace: Vec::new(),
                    keep: Vec::new(),
                    same: 0,
                    damaged: 0,
                    free: None,
                    needed: 0,
                    seen: Default::default(),
                    shown: Default::default(),
                    batteries: Default::default(),
                    slots: Default::default(),
                    unsorted: vec![entry("Harbour Lights (Europe) (En,Fr,De)", vec![("Harbour Lights - Second Summer v1.2".into(), "patch-00000001".into())]), entry("Tide", Vec::new())],
                    waiting: Vec::new(),
                    originals: Default::default(),
                })));
                page.sel = 1;
            }
            "saves-done" => {
                page.sel = 0;
                page.event(Event::Done(Ok(Done::SavesBackedUp(saves_made("2026-10-23_1502", 1_792_767_720, Reason::Manual)))));
            }
            "done" => {
                page.event(Event::Done(Ok(Done::BackedUp(made("2026-10-23_1502", 1_792_767_720, Reason::Manual, 14)))));
            }
            _ => {}
        }
        self.backup.page = Some(page);
        self.settings_page = Some(SettingsPage::Backup);
        true
    }

    pub(crate) fn paint_backup(&mut self, c: &mut Canvas) {
        let Some(page) = self.backup.page.take() else { return };
        self.paint_backup_page(c, &page);
        self.backup.page = Some(page);
    }

    fn paint_backup_page(&mut self, c: &mut Canvas, page: &BackupPage) {
        c.clear(pal().void);
        let (pad, row, font) = (NU_PAD, pocket_ui::type_scale::row(58, 34), 34u32);
        self.sheet_header(c, SETTINGS_NAME);
        let (top, right) = (pocket_ui::kit::header_bottom(c.h) + 12, c.w - pad);
        let rows = page.rows();
        let dots = ".".repeat(1 + (self.started.elapsed().as_millis() / 400 % 3) as usize);
        let confirming = page.confirm.is_some() && page.confirm == Some(page.row());
        let (head, lines, color): (String, Vec<String>, u32) = if let (Some(b), Some(p)) = (&page.busy, &page.progress) {
            let (done, total) = (p.done.load(Ordering::Relaxed), p.total.load(Ordering::Relaxed));
            let count = if total == 1 { format!("{done} of 1 file.") } else { format!("{done} of {total} files.") };
            (format!("{b}{dots}"), vec![count, "Press B to cancel. Stopped backups leave no partial files.".into()], pal().chalk)
        } else if let Some(b) = &page.busy {
            (format!("{b}{dots}"), vec!["This takes a moment.".into()], pal().chalk)
        } else if let Some((m, err)) = &page.message {
            (if *err { "That did not work".into() } else { "Done".into() }, vec![m.clone()], if *err { pal().alert } else { pal().chalk })
        } else if let Some(a) = &page.asking {
            let q = a.question();
            let mut lines = vec![
                // Names, on whatever lines they come to stand: "Game" alone is no word to translate.
                pocket_ui::i18n::as_typed(&format!("{} · {}", q.name, self.systems.iter().find(|s| s.name == q.system).map_or(q.system.as_str(), |s| &s.fullname))),
                format!("Files: {}. The newest is from {}.", q.files, backup::when_text(q.modified)),
                match q.group {
                    Group::Saves => "Older versions kept one in-game save for the original and the patch. Which one did you play?".into(),
                    Group::States => "Older versions kept one set of save states for the original and the patch. Which one did you play?".into(),
                },
            ];
            if a.questions.len() > 1 {
                lines.push(format!("Question {} of {}.", a.at + 1, a.questions.len()));
            }
            let head = match q.group { Group::Saves => "Whose saves are these?", Group::States => "Whose save states are these?" };
            (head.into(), lines, pal().chalk)
        } else if confirming && page.row() == Row::Reset {
            (
                "Reset pocket-ui's settings?".into(),
                vec!["Look, sounds, haptics, LEDs, sleep, performance, Curator and every Options page go back to their defaults. A backup is made first. Press A again; B keeps them.".into()],
                pal().alert,
            )
        } else if let (true, Some(plan)) = (confirming, &page.plan) {
            let mut lines = vec![match plan.free {
                Some(f) => format!("Files: {}. Free on the card: {}.", plan.items.len(), size(f)),
                None => format!("Files: {}. The card doesn't say how much is free.", plan.items.len()),
            }];
            if plan.skipped > 0 {
                lines.push(format!("Could not be read, staying out: {}.", plan.skipped));
            }
            lines.push(if plan.second_card {
                "It goes on your games card, which flashing the system card does not touch.".into()
            } else {
                // No Wi-Fi chip (RG28XX, R36S): the card itself goes into a PC (tests/no_wifi_walk.rs).
                pocket_ui::device::wifi_or(
                    "Reflashing this card wipes the backup too. Copy the backup folder to a PC over Wi-Fi.",
                    "Reflashing this card wipes the backup too. Copy the backup folder to a PC with a card reader.",
                )
                .into()
            });
            lines.push("Press A again; B keeps things as they are.".into());
            (format!("Back up {}?", size(plan.bytes)), lines, pal().chalk)
        } else if let (true, Some(plan)) = (confirming, &page.restore_plan) {
            let mut lines = vec![format!("Coming back: {}. Older ones replaced, after a copy of them: {}.", plan.new.len(), plan.replace.len())];
            if !plan.keep.is_empty() {
                lines.push(format!("Newer on the card, staying: {}. The backup keeps its copies.", plan.keep.len()));
            }
            if plan.damaged > 0 {
                lines.push(format!("Damaged in this backup, staying out: {}.", plan.damaged));
            }
            if !plan.waiting.is_empty() {
                lines.push(waiting_text(plan.waiting.len()));
            }
            lines.push("Press A again; B keeps things as they are.".into());
            ("Put these saves back?".into(), lines, pal().alert)
        } else if confirming {
            (
                "Restore this backup?".into(),
                vec!["Settings and library notes go back to how they were then; what you have now is backed up first. Press A again; B keeps it.".into()],
                pal().alert,
            )
        } else {
            match page.row() {
                Row::BackUpSaves => (
                    "Back up saves".into(),
                    vec![
                        if brick() { "Battery saves and save states. No games, no BIOS files." } else { "Battery saves, save states, and the memory cards and save data of PS2, GameCube, Wii and 3DS. No games, no BIOS files." }.into(),
                        "A counts them first and shows the size.".into(),
                        if brick() {
                            format!("To {} on the SD card. Copy it to a computer too.", shown(saves::ROOT))
                        } else {
                            format!("To {} on the SD card. Flashing the card erases it, so copy it to a computer too.", saves::ROOT)
                        },
                    ],
                    pal().chalk,
                ),
                Row::Saves(k) => (
                    page.saves.get(k).map(|b| backup::when_text(b.manifest.created)).unwrap_or_default(),
                    vec![
                        page.saves.get(k).map_or(String::new(), |b| format!("Files: {}, {}, made by pocket-ui {}. {}", b.manifest.items.len(), size(b.bytes()), b.manifest.app, shown(&b.dir.display().to_string()))),
                        "Press A to preview changes. Newer files already on the card stay untouched.".into(),
                    ],
                    pal().chalk,
                ),
                Row::Whose(_) => (String::new(), Vec::new(), pal().chalk),
                Row::BackUp => (
                    "Back up settings".into(),
                    vec![
                        "pocket-ui's settings, every Options page, and your library notes (status, notes, time played, favourites).".into(),
                        format!("To {} on the SD card. Not your games, saves or states.", shown(backup::ROOT)),
                    ],
                    pal().chalk,
                ),
                Row::Reset => (
                    "Reset settings".into(),
                    vec![
                        "pocket-ui's settings and Options back to their defaults, after a backup.".into(),
                        "Kept: your library notes, Sync, Tailscale, accounts and what the Store installed. pocket-ui starts again.".into(),
                    ],
                    pal().chalk,
                ),
                Row::Backup(k) => (
                    page.backup(k).map(Backup::when).unwrap_or_default(),
                    vec![
                        page.backup(k).map_or_else(String::new, |b| {
                            let (files, version, dir) = (b.manifest.files.len(), &b.manifest.app, b.dir.display());
                            if files == 1 { format!("1 file, made by pocket-ui {version}. {dir}") }
                            else { format!("{files} files, made by pocket-ui {version}. {dir}") }
                        }),
                        "A restores it; what you have now is backed up first. pocket-ui starts again.".into(),
                    ],
                    pal().chalk,
                ),
            }
        };
        // A question is read whole: its text takes what it needs, down to three rows of the list above it, and there its lines
        // stand closer.
        let width = c.w - 2 * (pad + NU_BTN_PAD);
        let lines: Vec<String> = lines.iter().flat_map(|text| self.text.wrap_prose(Face::Body, NU_SMALL, text, width).into_iter().take(3)).collect();
        let (mut step, mut details_h) = (pocket_ui::type_scale::line(NU_SMALL, 12), DETAILS_H);
        if page.asking.is_some() || confirming {
            let (n, room) = (lines.len().max(1) as i32, pocket_ui::kit::hint_bar_top(c.h) - 16 - top - 3 * row);
            step = step.min(((room - 108) / n).max(pocket_ui::type_scale::line(NU_SMALL, 2)));
            details_h = (108 + n * step).max(DETAILS_H);
        }
        let list_bottom = pocket_ui::kit::hint_bar_top(c.h) - 16 - details_h;
        let visible = (((list_bottom - top) / row) as usize).max(3);
        let first = super::window_start(page.sel, visible, rows.len());
        if rows.len() > visible {
            let track = visible as i32 * row;
            pocket_ui::kit::scrollbar(c, top, track, first, visible, rows.len());
        }
        for (i, r) in rows.iter().enumerate().skip(first).take(visible) {
            let y = top + (i - first) as i32 * row;
            if page.takes_input() {
                self.hits.row(Area::new(pad, y, right - pad, row), i);
            }
            let base = y + row / 2 + pocket_ui::type_scale::mid(font);
            let (name, value) = match r {
                Row::BackUpSaves => ("Back up saves".to_string(), String::new()),
                Row::BackUp => ("Back up settings".to_string(), String::new()),
                Row::Reset => ("Reset settings".to_string(), String::new()),
                Row::Saves(k) => match page.saves.get(*k) {
                    Some(b) if b.manifest.reason == Reason::BeforeRestore => (backup::when_text(b.manifest.created), format!("Before restore · {}", size(b.bytes()))),
                    Some(b) => (backup::when_text(b.manifest.created), format!("Saves · {}", size(b.bytes()))),
                    None => (String::new(), String::new()),
                },
                Row::Backup(k) => match page.backup(*k) {
                    Some(b) => (b.when(), format!("{} · {} KB", b.manifest.reason.label(), b.bytes.div_ceil(1024))),
                    None => (String::new(), String::new()),
                },
                Row::Whose(0) => ("Leave them in the backup".to_string(), String::new()),
                Row::Whose(1) => ("The original's".to_string(), String::new()),
                Row::Whose(n) => ("The patch's".to_string(), page.asking.as_ref().and_then(|a| a.question().editions.get(n - 2)).map(|(label, _)| label.clone()).unwrap_or_default()),
            };
            let value = if matches!(r, Row::Whose(_)) { self.text.fit(Face::Body, font, &value, (right - pad) * 3 / 5) } else { value };
            let value_w = if value.is_empty() { 0 } else { self.text.width(Face::Body, font, &value) + 40 };
            let name = self.text.fit(Face::Body, font, &name, right - pad - 2 * NU_BTN_PAD - value_w);
            let selected = i == page.sel;
            if selected {
                pocket_ui::kit::selection(c, pad, y, right - pad, row);
            }
            self.text.draw(c, Face::Body, font, pad + NU_BTN_PAD, base, if selected { pal().ink } else { pal().text }, &name);
            self.text.draw_right(c, Face::Body, font, right - NU_BTN_PAD, base, if selected { pal().ink } else { pal().dust }, &value);
        }
        self.hits.list(page.sel, rows.len(), 0.0, row as f32);

        let left = pad + NU_BTN_PAD;
        let y0 = list_bottom + 14;
        c.rect(left, y0, width, 2, pal().spine);
        let head = self.text.fit(Face::Title, 44, &head, width);
        self.text.draw(c, Face::Title, 44, left, y0 + 58, color, &head);
        let mut y = y0 + 108;
        for line in lines {
            if y > y0 + details_h - 10 {
                break;
            }
            self.text.draw(c, Face::Body, NU_SMALL, left, y, pal().text, &line);
            y += step;
        }
        let hints = page.hints();
        if hints.is_empty() {
            // Restarting or stopping: no bar at all (an empty pill would still paint), and a TV remote's sheet offers
            // nothing of the page before.
            pocket_ui::tv_mode::note_no_bar();
        } else {
            self.nu_hints(c, &hints);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pocket_ui::web::{Edit, EditReply};

    fn made() -> Backup {
        let manifest = Manifest { version: 1, created: 1, reason: Reason::BeforeRestore, app: "1".into(), files: Vec::new() };
        Backup { dir: "/b/before".into(), manifest, bytes: 0 }
    }

    /// The page open on a backup (or on Reset), confirmed twice, its job started.
    fn started(reset: bool) -> (BackupUi, u64) {
        let mut ui = BackupUi::default();
        ui.opened("/b".into(), "/s".into());
        let id = ui.jobs.list();
        assert_eq!(ui.answer(id, Event::Listed(vec![made()], Vec::new())), After::Nothing);
        let page = ui.page.as_mut().unwrap();
        page.sel = if reset { 2 } else { 3 };
        page.press(CONFIRM, CONFIRM, CANCEL);
        assert!(matches!(page.press(CONFIRM, CONFIRM, CANCEL), Action::Reset | Action::Restore(_)));
        let id = ui.jobs.start(page).unwrap();
        (ui, id)
    }

    fn done(reset: bool) -> Event {
        Event::Done(Ok(if reset { Done::Reset(made()) } else { Done::Restored(made()) }))
    }

    #[test]
    fn restore_guard_the_end_of_a_job_counts_without_its_page_and_only_once() {
        let soon = Some(Instant::now());
        for reset in [false, true] {
            for page in [true, false] {
                let (mut ui, id) = started(reset);
                if !page {
                    ui.page = None;
                }
                assert_eq!(ui.restart_at(soon), None, "an update that is done waits for the files");
                assert_eq!(ui.answer(id - 1, done(reset)), After::Nothing, "another job's end");
                assert_eq!(ui.answer(id, done(reset)), After::StartAgain, "reset {reset}, page {page}");
                assert_eq!(ui.restart_at(soon), soon);
                assert!(ui.jobs.hold(), "until pocket-ui ends");
                assert_eq!(ui.answer(id, done(reset)), After::Nothing, "one new start");
                // Opened again before that: it says so and takes nothing.
                ui.opened("/other".into(), "/other".into());
                assert!(ui.page.as_ref().is_some_and(|p| p.restarting && !p.takes_input()));

                let (mut ui, id) = started(reset);
                if !page {
                    ui.page = None;
                }
                assert_eq!(ui.answer(id, Event::Done(Err("no".into()))), After::Failed("no".into()));
                assert!(!ui.jobs.hold() && !ui.jobs.writing());
                assert!(ui.page.as_ref().is_none_or(|p| p.takes_input() && p.message.is_some()));
            }
        }
    }

    #[test]
    fn restore_guard_a_page_opened_meanwhile_keeps_the_jobs_folders() {
        let (mut ui, id) = started(false);
        ui.opened("/other".into(), "/other".into());
        assert_eq!((ui.root.clone(), ui.saves_root.clone()), ("/b".into(), "/s".into()));
        assert!(!ui.page.as_ref().unwrap().takes_input());
        ui.answer(id, Event::Done(Err("no".into())));
        ui.opened("/other".into(), "/other".into());
        assert_eq!(ui.root, PathBuf::from("/other"));
    }

    #[test]
    fn restore_guard_a_browser_hears_that_its_edit_was_not_taken() {
        use super::super::app_web::Event as Web;
        let edit = || Edit::Note { path: "/g/a.gb".into(), note: "mine".into() };
        let (mut ui, id) = started(false);
        let (reply, wait) = EditReply::new();
        assert!(ui.let_edit_in(Web::Edit(edit(), reply)).is_none());
        assert_eq!(wait.answer(Duration::ZERO), Err(BUSY.to_string()));
        let (reply, _wait) = EditReply::new();
        assert!(ui.let_edit_in(Web::Edit(Edit::MigrationBundleRestored, reply)).is_some(), "its files are on the card already");
        assert!(ui.let_edit_in(Web::Changed).is_some());
        ui.answer(id, Event::Done(Err("no".into())));
        let (reply, _wait) = EditReply::new();
        assert!(ui.let_edit_in(Web::Edit(edit(), reply)).is_some(), "failed: edits are taken again");
        assert!(pocket_ui::i18n::tr_in(pocket_ui::i18n::Lang::De, BUSY) != BUSY);
    }

    #[test]
    fn restore_guard_buttons_and_touches_stay_out_and_the_power_key_goes_on() {
        use pocket_ui::touch::{Phase, TouchEvent};
        let press = |button, pressed| UserEvent::Pad(PadEvent::Button { source: 0, button, pressed });
        let touch = |phase| UserEvent::Touch(TouchEvent { phase, x: 0.5, y: 0.5 });
        for b in [CONFIRM, CANCEL, Button::Mode, Button::Start, Button::Select, Button::Down, Button::West, Button::North, Button::VolUp] {
            assert!(stays_out(&press(b, true), false), "{b:?}");
            assert!(!stays_out(&press(b, false), false), "{b:?} let go");
            assert!(!stays_out(&press(b, true), true), "{b:?} is the power menu's, or wakes the Pocket");
        }
        for phase in [Phase::Down, Phase::Move, Phase::Up] {
            assert!(stays_out(&touch(phase), false) && !stays_out(&touch(phase), true));
        }
        for pressed in [true, false] {
            assert!(!stays_out(&press(Button::Power, pressed), false));
        }
        assert!(!stays_out(&UserEvent::Pad(PadEvent::Lid { source: 0, closed: true }), false));
        assert!(!stays_out(&UserEvent::PowerOff, false) && !stays_out(&UserEvent::Backup(1, done(false)), false));
        // What only shows how things stand goes on; what ends in a file waits.
        use pocket_ui::{sync_page, tailscale_page};
        assert!(waits(&UserEvent::Tailscale(tailscale_page::Event::HostnameSet { name: "den".into(), result: Ok(()) })));
        assert!(waits(&UserEvent::Sync(sync_page::Event::Switched { on: true, result: Ok(None) })));
        assert!(!waits(&UserEvent::Tailscale(tailscale_page::Event::LoggedOut(Ok(())))) && !waits(&UserEvent::Backup(1, done(false))));
    }
}

/// The TrimUI Brick: nothing is flashed there, and the PS2, GameCube, Wii and 3DS saves don't exist.
fn brick() -> bool {
    #[cfg(feature = "brick")]
    {
        pocket_ui::device::brick()
    }
    #[cfg(not(feature = "brick"))]
    {
        false
    }
}

/// A folder as the player finds it: on the Brick's card a computer sees /storage/roms as "Roms" (deploy/brick/start.sh).
fn shown(path: &str) -> String {
    match path.strip_prefix("/storage/roms/") {
        Some(rest) if brick() => format!("Roms/{rest}"),
        _ => path.to_string(),
    }
}
