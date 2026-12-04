//! Part of the pocket-ui binary: Settings › System › Save backup (Android's handheld view only). Every game's saves and save
//! states go into one ZIP file where Android's file picker says, and come back from one: the Mobile view's Settings → Save
//! backup (android/src/saves_page.rs) with the same steps and the same safety. `pocket_ui::save_transfer` decides what goes
//! where; the Activity asks for the file and moves the bytes (`PocketBase.exportSaves`, `importSaves`, `importApply`,
//! `savesStatus`, `savesCancel` → `SaveBackup.java`). An import only unpacks beside the saves; `save_transfer::commit_import`
//! then swaps whole folders with a journal (all or nothing, finished at the next start after a kill: `recover_import`).
//! Until 0.8.3 the row was the Mobile view's alone, and most Android players start in this view (lead 03.12.2026).
//!
//! While Android has the file on its way, a thread asks `savesStatus` every quarter second and hands the answer over as
//! `UserEvent::SaveBackup`; the page says where it stands in words under its rows, and every step is a plain row. A result
//! that arrives after the page was left is said as a toast.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;

use pocket_ui::gfx::Canvas;
use pocket_ui::palette::*;
use pocket_ui::save_transfer;
use pocket_ui::text::Face;
use pocket_ui::touch::Area;

use super::{App, SettingsPage, UserEvent, CANCEL, CONFIRM, NU_BTN_PAD, NU_PAD, NU_SMALL};

pub(crate) const SETTINGS_NAME: &str = "Save backup";
pub(crate) const SETTINGS_LINE: &str = "Back up your saves and save states to one file, or bring them back. Removing the app deletes them.";

/// The Mobile view's words (android/src/saves_page.rs), where they say nothing of a phone.
pub(crate) const ABOUT: &str = "Your saves and save states are kept inside this app, and Android deletes them when the app is removed. Export writes them into one file. Import brings them back.";
pub(crate) const WRITING: &str = "Writing the backup. Choose where it goes when Android asks.";
pub(crate) const STOPPED: &str = "Nothing was changed.";
pub(crate) const FAILED_WRITE: &str = "The backup could not be written. Your saves are as they were. Try another folder.";
pub(crate) const FAILED_READ: &str = "The backup could not be read. Your saves are as they were.";
/// A handheld is no phone: this view's own words where the Mobile view's name the phone.
pub(crate) const NO_ROOM: &str = "Not enough room on this device for the backup's saves. Nothing was changed.";
pub(crate) const KEEP_HERE: &str = "Keep the saves here";
/// Import, until Android has the file; then while the backup's files are unpacked (Neon: "Reading" before a file was chosen).
pub(crate) const CHOOSE_FILE: &str = "Choose the backup file when Android asks.";
pub(crate) const PLACING: &str = "Putting the backup's saves in place.";
/// A start refused while an import is on its way (`queue_launch`).
pub(crate) const FINISH_IMPORT: &str = "Finish the save import first: Settings › System › Save backup.";
/// No saves yet: Import is what a fresh install wants (Neon), so the words name it.
pub(crate) const NOTHING_HERE: &str = "No saves here yet. Play a game first, or import a backup.";
/// The question when games of the backup have saves here (`{n} of the {m} games …` before it), above its rows (Neon: the rows
/// came before the question).
pub(crate) const ASK_WHICH: &str = "Keep those saves, or use the backup's? Games without saves here get the backup's either way.";

/// What an import did (`ImportPlan::sentence`), in this view's words: the Mobile view's name the phone.
fn import_sentence(plan: &save_transfer::ImportPlan) -> String {
    let kept = match plan.kept {
        0 => String::new(),
        1 => "1 game kept its existing saves.".to_string(),
        n => format!("{n} games kept their existing saves."),
    };
    let back = save_transfer::ImportPlan { restored: plan.restored, ..Default::default() }.sentence();
    [back, kept].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join("\n")
}

/// How long the thread asks Android for an answer while its picker is open (unpacking is waited for).
const ASK_FOR: Duration = Duration::from_secs(30 * 60);

#[derive(Clone, Default, PartialEq, Eq, Debug)]
pub(crate) enum Step {
    #[default]
    Rest,
    /// Android's picker or the copy is on its way: export (true) or import.
    Busy(bool),
    /// The picked backup has games that already have saves here.
    Ask { games: usize, here: usize },
    /// What happened last; it stays until the page is opened again.
    Said(String),
}

/// What a press on the page asks of the App.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Press {
    Nothing,
    Close,
    Export,
    Import,
    /// The answer to "already with saves here": the backup's (true) or the ones here.
    Answer(bool),
    Cancel,
    Refuse,
}

#[derive(Default)]
pub(crate) struct SaveBackupUi {
    pub(crate) sel: usize,
    /// Games with saves here: the Export row's value.
    pub(crate) games: usize,
    pub(crate) step: Step,
    /// Games the export on its way holds.
    exporting: usize,
    /// The backup that was read, while the page asks which saves count.
    backup: Option<save_transfer::Backup>,
    /// What the import on its way does: its end says it.
    plan: Option<save_transfer::ImportPlan>,
    /// The asking thread's turn: a new one (or a cancel) ends the one before.
    turn: Arc<AtomicU64>,
    /// The page is in front.
    open: bool,
    /// The backup's files are being unpacked beside the saves (after the answer): the page stays until they are in, so no
    /// game can start and save meanwhile (its new save would be taken for one of the folders the import replaces; Sol).
    pub(crate) unpacking: bool,
}

impl SaveBackupUi {
    /// An import is on its way, from the press on Import until it ends: no game may start meanwhile (`queue_launch`), as a
    /// game's save made after the backup was read would be taken for a folder the import replaces (Sol, three rounds).
    pub(crate) fn importing(&self) -> bool {
        self.unpacking || matches!(self.step, Step::Busy(false) | Step::Ask { .. })
    }

    /// The rows, English (painted translated).
    pub(crate) fn rows(&self) -> &'static [&'static str] {
        match self.step {
            Step::Ask { .. } => &[KEEP_HERE, "Use the backup's saves", "Cancel"],
            _ => &["Export saves", "Import saves"],
        }
    }

    pub(crate) fn value(&self, row: usize) -> String {
        if matches!(self.step, Step::Ask { .. }) || row != 0 {
            return String::new();
        }
        match self.games {
            0 => pocket_ui::i18n::tr("Nothing yet"),
            1 => pocket_ui::i18n::tr("1 game"),
            n => pocket_ui::i18n::tr(&format!("{n} games")),
        }
    }

    /// The words under the rows, translated; several sentences are separate lines.
    pub(crate) fn words(&self) -> Vec<String> {
        let tr = pocket_ui::i18n::tr;
        match &self.step {
            Step::Rest => vec![tr(ABOUT)],
            Step::Busy(true) => vec![tr(WRITING)],
            Step::Busy(false) if self.unpacking => vec![tr(PLACING)],
            Step::Busy(false) => vec![tr(CHOOSE_FILE)],
            Step::Ask { games, here } => vec![tr(&format!("{here} of the {games} games in this backup already have saves here.")), tr(ASK_WHICH)],
            Step::Said(sentence) => sentence.lines().map(tr).collect(),
        }
    }

    /// A press of the pad: what it asks of the App. B leaves the page (and, while it asks, cancels as its Cancel row does).
    pub(crate) fn press(&mut self, b: pocket_ui::pad::Button, confirm: pocket_ui::pad::Button, cancel: pocket_ui::pad::Button) -> Press {
        use pocket_ui::pad::Button;
        let n = self.rows().len();
        let asking = matches!(self.step, Step::Ask { .. });
        match b {
            Button::Up => self.sel = (self.sel + n - 1) % n,
            Button::Down => self.sel = (self.sel + 1) % n,
            b if b == cancel && asking => return Press::Cancel,
            b if b == cancel && self.unpacking => return Press::Refuse,
            b if b == cancel => return Press::Close,
            b if b == confirm => {
                return match (&self.step, self.sel) {
                    (Step::Ask { .. }, 0) => Press::Answer(false),
                    (Step::Ask { .. }, 1) => Press::Answer(true),
                    (Step::Ask { .. }, _) => Press::Cancel,
                    (Step::Busy(_), _) => Press::Refuse,
                    (_, 0) => Press::Export,
                    _ => Press::Import,
                };
            }
            _ => {}
        }
        Press::Nothing
    }
}

/// An Activity method's answer on Android (`PocketBase`); elsewhere (the Linux build in Android's profile, tests) none.
fn bridge(name: &str, args: &[&str]) -> String {
    #[cfg(target_os = "android")]
    {
        pocket_ui::platform::android::strings(name, args).unwrap_or_default()
    }
    #[cfg(not(target_os = "android"))]
    {
        let _ = (name, args);
        String::new()
    }
}

/// The app's data, where the player keeps `saves/<key>` and `states/<key>` (the Mobile view's `platform::data_dir`).
fn app_data() -> std::path::PathBuf {
    #[cfg(target_os = "android")]
    {
        pocket_ui::platform::android::data_dir()
    }
    #[cfg(not(target_os = "android"))]
    {
        std::env::var_os("POCKETUI_ANDROID_FILES").map(std::path::PathBuf::from).unwrap_or_default()
    }
}

impl App {
    /// The shelf's games under each of their keys (the player's: `android_handheld::game_key`), for a backup's list and for
    /// finding its games here. Game Boy games have a second key for Gambatte, as in the Mobile view (`known_games`).
    fn save_backup_known(&self) -> Vec<save_transfer::Known> {
        let mut known = Vec::new();
        for s in &self.systems {
            for g in &s.games {
                let file = g.path.file_name().and_then(|n| n.to_str()).unwrap_or_default().to_string();
                for gambatte in [false, true] {
                    if gambatte && !matches!(s.name.as_str(), "gb" | "gbc") {
                        continue;
                    }
                    if let Some(key) = pocket_ui::android_handheld::game_key(&g.path, &s.name, gambatte) {
                        known.push(save_transfer::Known { key, system: s.name.clone(), file: file.clone(), title: g.name.clone(), core: if gambatte { "gambatte".into() } else { String::new() } });
                    }
                }
            }
        }
        known
    }

    pub(crate) fn open_save_backup(&mut self) -> Option<SettingsPage> {
        let ui = &mut self.save_backup;
        ui.games = save_transfer::games_with_saves(&app_data());
        if !matches!(ui.step, Step::Busy(_) | Step::Ask { .. }) {
            ui.step = Step::Rest;
        }
        // Nothing to export: Import is what the page is opened for (a fresh install), so it has the focus.
        ui.sel = if ui.games == 0 && matches!(ui.step, Step::Rest) { 1 } else { 0 };
        ui.open = true;
        Some(SettingsPage::SaveBackup)
    }

    pub(crate) fn save_backup_input(&mut self, b: pocket_ui::pad::Button) -> Option<SettingsPage> {
        let back = Some(SettingsPage::List(super::settings_row(SETTINGS_NAME)));
        match self.save_backup.press(b, CONFIRM, CANCEL) {
            Press::Nothing => {}
            Press::Close => {
                self.save_backup.open = false;
                // What was said goes with the page; an export or import on its way goes on and is said where the player is.
                if matches!(self.save_backup.step, Step::Said(_)) {
                    self.save_backup.step = Step::Rest;
                }
                return back;
            }
            Press::Refuse => pocket_ui::ui_sound::refuse(),
            Press::Export => self.save_backup_export(),
            Press::Import => {
                self.save_backup.step = Step::Busy(false);
                self.save_backup.sel = 1;
                bridge("importSaves", &[]);
                self.save_backup_wait();
            }
            Press::Answer(replace) => match self.save_backup.backup.take() {
                Some(backup) => self.save_backup_apply(backup.plan(replace)),
                None => self.save_backup_said(STOPPED.into()),
            },
            Press::Cancel => {
                self.save_backup.turn.fetch_add(1, Ordering::SeqCst);
                self.save_backup.backup = None;
                bridge("savesCancel", &[]);
                self.save_backup_said(STOPPED.into());
            }
        }
        Some(SettingsPage::SaveBackup)
    }

    fn save_backup_export(&mut self) {
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
        let plan = save_transfer::export_plan(&app_data(), &self.save_backup_known(), now);
        if plan.games == 0 {
            self.save_backup_said(NOTHING_HERE.into());
            return;
        }
        let day = bridge("localDay", &[]).parse().unwrap_or((now / 86_400) as i64);
        self.save_backup.exporting = plan.games;
        self.save_backup.step = Step::Busy(true);
        bridge("exportSaves", &[&plan.json(), &save_transfer::file_name(day)]);
        self.save_backup_wait();
    }

    fn save_backup_apply(&mut self, plan: save_transfer::ImportPlan) {
        if plan.take.is_empty() {
            // Every game of the backup keeps the saves here: nothing to copy.
            bridge("savesCancel", &[]);
            self.save_backup_said(import_sentence(&plan));
            return;
        }
        self.save_backup.step = Step::Busy(false);
        self.save_backup.sel = 1;
        self.save_backup.unpacking = true;
        bridge("importApply", &[&plan.json()]);
        self.save_backup.plan = Some(plan);
        self.save_backup_wait();
    }

    /// Asks Android on a thread until it says how the export or import ended (`savesStatus`, said once).
    fn save_backup_wait(&mut self) {
        let turn = self.save_backup.turn.fetch_add(1, Ordering::SeqCst) + 1;
        let (now, proxy) = (self.save_backup.turn.clone(), self.proxy.clone());
        // Unpacking is not cut off: a cancel would leave Android's worker in `import.part` while a retry starts there (Sol).
        let unpacking = self.save_backup.unpacking;
        let spawned = std::thread::Builder::new().name("save-backup".into()).spawn(move || {
            let until = std::time::Instant::now() + ASK_FOR;
            while now.load(Ordering::SeqCst) == turn {
                let status = bridge("savesStatus", &[]);
                if !status.is_empty() {
                    let _ = proxy.send_event(UserEvent::SaveBackup(status, turn));
                    return;
                }
                // No answer for this long: Android's side is stopped (its late answer counts no more) and the page says
                // nothing was changed, never Busy for good (Sol).
                if !unpacking && std::time::Instant::now() >= until {
                    bridge("savesCancel", &[]);
                    let _ = proxy.send_event(UserEvent::SaveBackup("cancelled".into(), turn));
                    return;
                }
                std::thread::sleep(Duration::from_millis(250));
            }
        });
        if spawned.is_err() {
            bridge("savesCancel", &[]);
            self.save_backup_said(STOPPED.into());
        }
    }

    /// Android's answer (`savesStatus`: a word, and for "listed" the backup's manifest and names as JSON on the next line).
    pub(crate) fn save_backup_event(&mut self, status: String, turn: u64) {
        if self.save_backup.turn.load(Ordering::SeqCst) != turn {
            return;
        }
        let (state, rest) = status.split_once('\n').unwrap_or((status.as_str(), ""));
        let said = match state {
            "exported" => Some(save_transfer::exported_sentence(self.save_backup.exporting)),
            "export-failed" => Some(FAILED_WRITE.to_string()),
            "import-failed" => Some(FAILED_READ.to_string()),
            "no-room" => Some(NO_ROOM.to_string()),
            "cancelled" => Some(STOPPED.to_string()),
            // Every file is unpacked beside the saves: the folders swap here, the ones here kept until all are in.
            "unpacked" => Some(match self.save_backup.plan.take() {
                Some(plan) => match save_transfer::commit_import(&app_data(), &plan) {
                    Ok(()) => import_sentence(&plan),
                    Err(e) => {
                        eprintln!("saves import: not put in place: {e}");
                        FAILED_READ.to_string()
                    }
                },
                None => FAILED_READ.to_string(),
            }),
            // Read after the page was left: nothing is taken without the page in front (a game started meanwhile could save
            // into a folder the import replaces). The player starts it again from the page.
            "listed" if !self.save_backup.open => {
                bridge("savesCancel", &[]);
                Some(STOPPED.to_string())
            }
            "listed" => {
                let listing: serde_json::Value = serde_json::from_str(rest).unwrap_or_default();
                let names: Vec<String> = listing["names"].as_array().map(|a| a.iter().filter_map(|n| n.as_str().map(str::to_string)).collect()).unwrap_or_default();
                match save_transfer::read_backup(&app_data(), listing["manifest"].as_str(), &names, &self.save_backup_known()) {
                    Err(sentence) => {
                        bridge("savesCancel", &[]);
                        Some(sentence.to_string())
                    }
                    Ok(backup) if backup.here() > 0 => {
                        self.save_backup.step = Step::Ask { games: backup.games(), here: backup.here() };
                        self.save_backup.backup = Some(backup);
                        self.save_backup.sel = 0;
                        None
                    }
                    Ok(backup) => {
                        self.save_backup_apply(backup.plan(false));
                        None
                    }
                }
            }
            other => {
                eprintln!("saves: unknown answer {other:?}");
                None
            }
        };
        if let Some(sentence) = said {
            println!("saves: {state}: {}", sentence.replace('\n', " "));
            // What came back shows on the Continue shelf and in the cases at once.
            if state == "unpacked" {
                self.curator.touch();
                self.case_saves_came();
            }
            if !self.save_backup.open {
                self.toast = Some((sentence.lines().map(pocket_ui::i18n::tr).collect::<Vec<_>>().join(" "), std::time::Instant::now()));
            }
            self.save_backup_said(sentence);
        }
        self.request_redraw();
    }

    fn save_backup_said(&mut self, sentence: String) {
        let ui = &mut self.save_backup;
        ui.games = save_transfer::games_with_saves(&app_data());
        // The focus stays on the row of what just ended (an answer's row of three comes back to Import).
        ui.sel = if matches!(ui.step, Step::Ask { .. }) { 1 } else { ui.sel.min(1) };
        ui.step = Step::Said(sentence);
        ui.plan = None;
        ui.backup = None;
        ui.unpacking = false;
    }

    /// Where the selection stands and what the page says: a change is what the menu sounds answer.
    pub(crate) fn save_backup_row(&self) -> (usize, usize, u8) {
        let step = match self.save_backup.step {
            Step::Rest => 0,
            Step::Busy(_) => 1,
            Step::Ask { .. } => 2,
            Step::Said(_) => 3,
        };
        (self.save_backup.sel, self.save_backup.rows().len(), step)
    }

    pub(crate) fn paint_save_backup(&mut self, c: &mut Canvas) {
        c.clear(pal().void);
        let (pad, row, font) = (NU_PAD, pocket_ui::type_scale::row(58, 34), 34u32);
        self.sheet_header(c, SETTINGS_NAME);
        let (left, right) = (pad + NU_BTN_PAD, c.w - pad);
        let top = pocket_ui::kit::header_bottom(c.h) + 12;
        let hints_top = pocket_ui::kit::hint_bar_top(c.h);
        let rows = self.save_backup.rows();
        let sel = self.save_backup.sel.min(rows.len() - 1);
        let asking = matches!(self.save_backup.step, Step::Ask { .. });
        // Where the page stands, in words (bright once something happened): under the rows, except the question, which comes
        // before its answers (Neon). The last line that fits says there is more rather than ending mid-sentence.
        let line_h = pocket_ui::type_scale::line(NU_SMALL, 12);
        let text_w = right - NU_BTN_PAD - left;
        let colour = if matches!(self.save_backup.step, Step::Rest) { pal().text } else { pal().chalk };
        let lines: Vec<String> = self.save_backup.words().iter().flat_map(|l| self.text.wrap_prose(Face::Body, NU_SMALL, l, text_w)).collect();
        let words_h = lines.len() as i32 * line_h;
        let rows_top = if asking { top + 12 + words_h + 16 } else { top };
        for (i, label) in rows.iter().enumerate() {
            let y = rows_top + i as i32 * row;
            self.hits.row(Area::new(pad, y, right - pad, row), i);
            let selected = i == sel;
            let base = pocket_ui::kit::row_label(c, &mut self.text, (pad, y, right - pad, row), font, label, selected);
            pocket_ui::kit::row_value(c, &mut self.text, font, right - NU_BTN_PAD, base, &self.save_backup.value(i), selected);
        }
        self.hits.list(sel, rows.len(), 0.0, row as f32);
        let mut y = if asking { top + 12 + line_h - 8 } else { top + rows.len() as i32 * row + 20 + line_h - 8 };
        let bottom = if asking { rows_top } else { hints_top - 12 };
        for (n, line) in lines.iter().enumerate() {
            if y > bottom {
                break;
            }
            let line = if y + line_h > bottom && n + 1 < lines.len() { self.text.fit(Face::Body, NU_SMALL, &format!("{line} …"), text_w) } else { line.clone() };
            self.text.draw(c, Face::Body, NU_SMALL, left, y, colour, &line);
            y += line_h;
        }
        // B on the question cancels the import, as its Cancel row does.
        // While the backup's files are put in place B does nothing, so the bar names none (Sol).
        let mut hints = if self.save_backup.unpacking { vec![] } else { vec![("B", if asking { "Cancel" } else { "Back" })] };
        if !matches!(self.save_backup.step, Step::Busy(_)) {
            hints.push(("A", "Choose"));
        }
        self.nu_hints(c, &hints);
    }

    /// `--snapshot save-backup[:<step>]`: the page at rest, `busy`, `ask` (3 games, 2 with saves here), `done` (an import's
    /// sentence) or `nothing` (no saves yet).
    pub(crate) fn save_backup_snapshot(&mut self, state: &str) -> bool {
        let Some(rest) = state.strip_prefix("save-backup") else { return false };
        let ui = &mut self.save_backup;
        ui.games = 4;
        ui.step = match rest.trim_start_matches(':') {
            "busy" => Step::Busy(false),
            "ask" => Step::Ask { games: 3, here: 2 },
            "done" => Step::Said(import_sentence(&save_transfer::ImportPlan { restored: 2, kept: 1, ..Default::default() })),
            "nothing" => {
                ui.games = 0;
                Step::Said(NOTHING_HERE.into())
            }
            _ => Step::Rest,
        };
        ui.sel = 0;
        ui.open = true;
        self.settings_page = Some(SettingsPage::SaveBackup);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pocket_ui::pad::Button;

    const A: Button = Button::East;
    const B: Button = Button::South;

    /// Android's handheld view is where most Android players start; until 0.8.3 Save backup was the Mobile view's alone, so a
    /// player there could not get their saves out before removing the app. The row is there now, Android only.
    #[test]
    fn android_s_handheld_view_has_save_backup_and_linux_has_not() {
        assert!(!pocket_ui::device::hides_in("android_saves", false, false, true), "Settings › System › Save backup on Android");
        assert!(pocket_ui::device::hides_in("android_saves", true, false, false), "not on a Linux handheld (Backup & reset is there)");
    }

    #[test]
    fn the_page_walks_export_import_and_the_question_with_the_pad() {
        let mut ui = SaveBackupUi { games: 2, ..Default::default() };
        assert_eq!(ui.rows(), ["Export saves", "Import saves"]);
        assert_eq!(ui.press(A, A, B), Press::Export);
        assert_eq!(ui.press(Button::Down, A, B), Press::Nothing);
        assert_eq!(ui.press(A, A, B), Press::Import);
        // Round at the ends.
        ui.press(Button::Down, A, B);
        assert_eq!(ui.sel, 0);
        // While Android has the file: A does nothing (a sound says so), B still leaves.
        ui.step = Step::Busy(false);
        assert_eq!(ui.press(A, A, B), Press::Refuse);
        assert_eq!(ui.press(B, A, B), Press::Close);
        // While the backup's files are unpacked, B doesn't leave: no game may start and save until they are in.
        ui.unpacking = true;
        assert_eq!(ui.press(B, A, B), Press::Refuse);
        ui.unpacking = false;
        // The question: keep, use the backup's, cancel; B cancels as the Cancel row does.
        ui.step = Step::Ask { games: 3, here: 2 };
        ui.sel = 0;
        assert_eq!(ui.rows(), [KEEP_HERE, "Use the backup's saves", "Cancel"]);
        assert_eq!(ui.press(A, A, B), Press::Answer(false));
        ui.sel = 1;
        assert_eq!(ui.press(A, A, B), Press::Answer(true));
        ui.sel = 2;
        assert_eq!(ui.press(A, A, B), Press::Cancel);
        assert_eq!(ui.press(B, A, B), Press::Cancel);
    }

    /// Never an empty page: at rest it says what the backup is for, and every state says where it stands.
    #[test]
    fn every_step_says_where_it_stands_in_every_language() {
        let done = |restored, kept| Step::Said(import_sentence(&save_transfer::ImportPlan { restored, kept, ..Default::default() }));
        let steps = [Step::Rest, Step::Busy(true), Step::Busy(false), Step::Ask { games: 3, here: 2 }, Step::Said(NO_ROOM.into()), done(2, 1), done(0, 3)];
        for lang in pocket_ui::i18n::Lang::ALL.iter().copied() {
            let _l = pocket_ui::i18n::for_this_thread(lang);
            for step in &steps {
                let ui = SaveBackupUi { step: step.clone(), ..Default::default() };
                let words = ui.words();
                assert!(!words.is_empty() && words.iter().all(|w| !w.trim().is_empty()), "{lang:?} {step:?}");
                if lang == pocket_ui::i18n::Lang::En {
                    // A handheld is no phone (the Mobile view's words name one).
                    assert!(words.iter().chain(ui.rows().iter().map(|r| r.to_string()).collect::<Vec<_>>().iter()).all(|w| !w.contains("phone")), "{words:?}");
                } else {
                    for r in ui.rows() {
                        assert_ne!(pocket_ui::i18n::tr(r), *r, "{lang:?} has no line for {r}");
                    }
                    let english: Vec<String> = { let _e = pocket_ui::i18n::for_this_thread(pocket_ui::i18n::Lang::En); ui.words() };
                    for (said, line) in words.iter().zip(&english) {
                        assert_ne!(said, line, "{lang:?} has no line for {line}");
                    }
                }
            }
            if lang != pocket_ui::i18n::Lang::En {
                for line in [SETTINGS_NAME, SETTINGS_LINE, ABOUT, WRITING, CHOOSE_FILE, PLACING, FINISH_IMPORT, NOTHING_HERE, ASK_WHICH, STOPPED, FAILED_WRITE, FAILED_READ, NO_ROOM, KEEP_HERE, "2 of the 3 games in this backup already have saves here."] {
                    assert_ne!(pocket_ui::i18n::tr(line), line, "{lang:?} has no line for {line}");
                }
            }
        }
    }

    /// Sol 03.12.2026: a game started while the backup's files were put in place (B left the page, or the home screen's
    /// Continue) could save into a folder the import then replaced. Every start goes through `queue_launch`, which refuses
    /// then; B stays on the page; a backup read after the page was left is not applied.
    #[test]
    fn no_game_starts_while_a_backup_is_put_in_place() {
        let launch = include_str!("app_launch.rs");
        let queue = &launch[launch.find("fn queue_launch(").unwrap()..];
        let guard = queue.find("if self.save_backup.importing() {").expect("queue_launch refuses during an import");
        assert!(guard < queue.find("if let Some(run) = &self.running").unwrap(), "before anything is prepared");
        let src = include_str!("app_save_backup.rs");
        assert!(src.contains("\"listed\" if !self.save_backup.open => {"), "a backup read after the page was left is not applied");
        let mut ui = SaveBackupUi { step: Step::Busy(false), unpacking: true, ..Default::default() };
        assert_eq!(ui.press(B, A, B), Press::Refuse);
        // From the press on Import (Android lists the backup, the page asks) until it ends; an export blocks nothing.
        for (step, unpacking, importing) in [(Step::Busy(false), false, true), (Step::Ask { games: 2, here: 1 }, false, true), (Step::Busy(false), true, true),
            (Step::Busy(true), false, false), (Step::Rest, false, false), (Step::Said(STOPPED.into()), false, false)] {
            assert_eq!(SaveBackupUi { step: step.clone(), unpacking, ..Default::default() }.importing(), importing, "{step:?}");
        }
    }

    /// The handheld view's keys are the player's (and the Mobile view's), so a backup made in either view finds its games in
    /// the other; Game Boy games also under Gambatte's key.
    #[test]
    fn a_backup_s_games_are_known_by_the_player_s_keys() {
        let path = std::path::Path::new("/storage/emulated/0/ROMs/gb/Tetris.gb");
        let plain = pocket_ui::android_handheld::game_key(path, "gb", false).unwrap();
        let gambatte = pocket_ui::android_handheld::game_key(path, "gb", true).unwrap();
        assert_ne!(plain, gambatte);
        let src = include_str!("app_save_backup.rs");
        assert!(src.contains("pocket_ui::android_handheld::game_key(&g.path, &s.name, gambatte)"));
    }
}
