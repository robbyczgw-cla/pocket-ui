//! Part of the pocket-ui binary: Settings › System › Save backup (Android's handheld view only).
//!
//! Combines two layers of Android save protection:
//! 1. **Visible save mirror (`pocket_ui::android_save_mirror`)**: atomically mirrors built-in
//!    player saves, save states, allowlisted central settings, and read-safe snapshots of visible
//!    standalone Android emulator saves (Dolphin, DuckStation, PPSSPP, NetherSX2 / AetherSX2,
//!    Azahar / Citra) into `pocket-ui/` on internal storage or a removable card, with fresh-install
//!    and on-demand restore that never overwrites newer saves.
//! 2. **ZIP backup (`pocket_ui::save_transfer`)**: packs every game's saves and save states into
//!    one ZIP file via Android's file picker (`PocketBase.exportSaves`, `importSaves`,
//!    `importApply`, `savesStatus`, `savesCancel` -> `SaveBackup.java`), with journalled atomic
//!    folder swap (`save_import::commit_import`, `recover_import`).

use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;

use pocket_ui::android_save_mirror as mirror;
use pocket_ui::gfx::Canvas;
use pocket_ui::palette::*;
use pocket_ui::save_import::{self, Imported};
use pocket_ui::save_transfer;
use pocket_ui::text::Face;
use pocket_ui::touch::Area;

use super::{App, SettingsPage, UserEvent, CANCEL, CONFIRM, NU_BTN_PAD, NU_PAD, NU_SMALL};

pub(crate) const SETTINGS_NAME: &str = "Save backup";
pub(crate) const SETTINGS_LINE: &str = "Mirror saves, settings and emulator saves to pocket-ui/, or back up to a file.";

/// Row labels for the Save backup page.
pub(crate) const ROW_MIRROR: &str = "Save mirror";
pub(crate) const ROW_STANDALONE: &str = "Emulator app saves";
pub(crate) const ROW_MIRROR_NOW: &str = "Mirror now";
pub(crate) const ROW_RESTORE_FOLDER: &str = "Restore from folder";
pub(crate) const ROW_EXPORT: &str = "Export saves";
pub(crate) const ROW_IMPORT: &str = "Import saves";

/// Descriptions and status lines for the visible save mirror.
pub(crate) const MIRROR_ABOUT: &str = "Mirrors saves, save states and central settings to pocket-ui/ in visible storage. Newer saves are never overwritten.";
pub(crate) const STANDALONE_ABOUT: &str = "Snapshots visible saves from Dolphin, DuckStation, PPSSPP, NetherSX2 and Azahar into pocket-ui/standalone-saves/.";
pub(crate) const MIRROR_NOW_ABOUT: &str = "Updates pocket-ui/ right now with your latest saves, settings and standalone emulator saves.";
pub(crate) const RESTORE_ABOUT: &str = "Restores saves, save states and central settings from pocket-ui/. Newer saves on this device stay untouched.";
pub(crate) const MIRROR_BUSY: &str = "Updating your pocket-ui/ mirror folder.";
pub(crate) const RESTORE_BUSY: &str = "Restoring saves and settings from pocket-ui/.";
pub(crate) const MIRROR_OFF_NOTE: &str = "Turn Save mirror on first to update your pocket-ui/ folder.";
pub(crate) const MIRROR_NO_ACCESS: &str = "Allow access to all files in Android settings to use the save mirror.";
pub(crate) const MIRROR_UNAVAILABLE: &str = "The chosen storage is not available right now. Check that the card is inserted.";
pub(crate) const MIRROR_NOT_FOUND: &str = "No pocket-ui/ folder with saves or settings was found on this device.";
pub(crate) const STARTUP_RESTORED: &str = "Restored saves and settings from pocket-ui/.";
pub(crate) const MIRRORING_VAL: &str = "Mirroring…";
pub(crate) const RESTORING_VAL: &str = "Restoring…";
pub(crate) const FOUND_VAL: &str = "Found";

/// ZIP backup descriptions and status lines.
pub(crate) const ABOUT: &str = "Your saves and save states are kept inside this app, and Android deletes them when the app is removed. Export writes them into one file. Import brings them back.";
pub(crate) const WRITING: &str = "Writing the backup. Choose where it goes when Android asks.";
pub(crate) const STOPPED: &str = "Nothing was changed.";
pub(crate) const FAILED_WRITE: &str = "The backup could not be written. Your saves are as they were. Try another folder.";
pub(crate) const FAILED_READ: &str = "The backup could not be read. Your saves are as they were.";
pub(crate) const NO_ROOM: &str = "Not enough room on this device for the backup's saves. Nothing was changed.";
pub(crate) const KEEP_HERE: &str = "Keep the saves here";
pub(crate) const USE_BACKUP: &str = "Use the backup's saves";
/// The saves here changed between the answer and the import: asked again, also when none are left.
pub(crate) const CHOOSE_AGAIN: &str = "Your saves changed while unpacking. Choose again.";
pub(crate) const GO_ON: &str = "Your saves changed while unpacking. Continue the import?";
pub(crate) const CONTINUE_IMPORT: &str = "Continue import";
/// The picked file was read once and can't be read again (Android took the access back, or the file is gone).
pub(crate) const FILE_GONE: &str = "The backup file can't be read anymore. Nothing was changed.";
/// An import that can't go on right now: its games wait for it.
pub(crate) const WAITS: &str = "The import isn't finished yet. It goes on the next time pocket-ui starts.";
pub(crate) const FINISHED: &str = "The save import is finished.";
pub(crate) const CHOOSE_FILE: &str = "Choose the backup file when Android asks.";
pub(crate) const PLACING: &str = "Putting the backup's saves in place.";
/// A start refused while an import or folder restore is on its way (`queue_launch`).
pub(crate) const FINISH_IMPORT: &str = "Finish the save import first: Settings › System › Save backup.";
pub(crate) const NOTHING_HERE: &str = "No saves here yet. Play a game first, or import a backup.";
pub(crate) const ASK_WHICH: &str = "Keep those saves, or use the backup's? Games without saves here get the backup's either way.";

/// Background mirror/restore completion events sent to the main event loop.
#[derive(Debug)]
pub(crate) enum MirrorEvent {
    ManualMirror(mirror::Report),
    ManualRestore(mirror::Report),
    #[cfg_attr(not(all(target_os = "android", feature = "handheld")), allow(dead_code))]
    AutoMirror(mirror::Report),
    AutoRestore(mirror::StartupRestore),
}

/// What a ZIP import did (`ImportPlan::sentence`), in handheld wording.
fn import_sentence(plan: &save_transfer::ImportPlan) -> String {
    let kept = match plan.kept {
        0 => String::new(),
        1 => "1 game kept its existing saves.".to_string(),
        n => format!("{n} games kept their existing saves."),
    };
    let back = save_transfer::ImportPlan::counted(plan.restored, 0).sentence();
    [back, kept].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join("\n")
}

/// Where the files are that an import moved out of the way without replacing them (`save_import::Imported::Done`).
fn kept_sentence(kept: &std::path::Path) -> String {
    let name = kept.file_name().unwrap_or_default().to_string_lossy();
    format!("Files the backup didn't replace are kept in {}/{name}", save_import::IMPORT_KEPT)
}

/// How an import ended that an earlier start left unfinished.
#[cfg_attr(not(all(target_os = "android", feature = "handheld")), allow(dead_code))]
pub(crate) fn ended_sentence(ended: &Imported) -> &'static str {
    match ended {
        Imported::Done(_) => FINISHED,
        Imported::Undone | Imported::Changed | Imported::Refused(_) => save_transfer::NOT_IMPORTED,
        Imported::Waiting(_) => WAITS,
    }
}

/// How long the thread asks Android for an answer while its picker is open (unpacking is waited for).
const ASK_FOR: Duration = Duration::from_secs(30 * 60);

#[derive(Clone, Default, PartialEq, Eq, Debug)]
pub(crate) enum Step {
    #[default]
    Rest,
    /// Android's picker or ZIP copy is on its way: export (true) or import.
    Busy(bool),
    /// Mirroring to visible pocket-ui/ on a worker thread.
    MirrorBusy,
    /// Restoring from visible pocket-ui/ on a worker thread.
    RestoreBusy,
    /// The picked ZIP backup has games that already have saves here. `again`: the saves here changed after the answer, so
    /// it is asked once more, and also when there are none here any more.
    Ask { games: usize, here: usize, again: bool },
    /// What happened last; it stays until the page is opened again.
    Said(String),
}

/// What a press on the page asks of the App.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Press {
    Nothing,
    Close,
    StepMirror(bool),
    ToggleStandalone,
    MirrorNow,
    RestoreFolder,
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
    /// Games the ZIP export on its way holds.
    exporting: usize,
    /// The ZIP backup that was read, while the page asks which saves count.
    backup: Option<save_transfer::Backup>,
    /// What the picked ZIP holds (its list and its names), as long as it may have to be asked about again.
    listing: Option<(Option<String>, Vec<String>)>,
    /// What the ZIP import on its way does: its end says it.
    plan: Option<save_transfer::ImportPlan>,
    /// The saves here changed after the answer, and it was asked again.
    again: bool,
    /// The asking thread's turn: a new one (or a cancel) ends the one before.
    turn: Arc<AtomicU64>,
    /// The page is in front.
    open: bool,
    /// The ZIP backup's files are being unpacked beside the saves (after the answer): the page stays until they are in.
    pub(crate) unpacking: bool,
    /// Visible save mirror preferences.
    pub(crate) mirror_prefs: mirror::Prefs,
    /// Storage volumes discovered when the page opened.
    pub(crate) mirror_targets: Vec<mirror::StorageTarget>,
    /// Whether an existing pocket-ui/ mirror folder with saves or settings was found on storage.
    pub(crate) mirror_found: bool,
}

impl SaveBackupUi {
    /// An import or folder restore is on its way: no game may start meanwhile (`queue_launch`), as a
    /// game's save made during restore would race the incoming files.
    pub(crate) fn importing(&self) -> bool {
        self.unpacking || matches!(self.step, Step::Busy(false) | Step::RestoreBusy | Step::Ask { .. })
    }

    fn busy(&self) -> bool {
        matches!(self.step, Step::Busy(_) | Step::MirrorBusy | Step::RestoreBusy)
    }

    /// The rows, English (painted translated).
    pub(crate) fn rows(&self) -> &'static [&'static str] {
        match self.step {
            Step::Ask { here: 0, .. } => &[CONTINUE_IMPORT, "Cancel"],
            Step::Ask { .. } => &[KEEP_HERE, USE_BACKUP, "Cancel"],
            _ => &[ROW_MIRROR, ROW_STANDALONE, ROW_MIRROR_NOW, ROW_RESTORE_FOLDER, ROW_EXPORT, ROW_IMPORT],
        }
    }

    /// Whether row `row` is an in-place switch (stepped with Left/Right or A).
    pub(crate) fn changes_in_place(&self, row: usize) -> bool {
        !matches!(self.step, Step::Ask { .. }) && matches!(row, 0 | 1)
    }

    pub(crate) fn value(&self, row: usize) -> String {
        if matches!(self.step, Step::Ask { .. }) {
            return String::new();
        }
        let tr = pocket_ui::i18n::tr;
        match row {
            0 => {
                if !self.mirror_prefs.enabled {
                    tr("Off")
                } else if let Some(target) = mirror::resolve_target(&self.mirror_prefs, &self.mirror_targets) {
                    tr(&target.label)
                } else if self.mirror_prefs.volume == mirror::INTERNAL_VOLUME {
                    tr("Internal storage")
                } else {
                    tr("Not connected")
                }
            }
            1 => tr(if self.mirror_prefs.standalone { "On" } else { "Off" }),
            2 => match self.step {
                Step::MirrorBusy => tr(MIRRORING_VAL),
                _ if !self.mirror_prefs.enabled => tr("Off"),
                _ => tr("Ready"),
            },
            3 => match self.step {
                Step::RestoreBusy => tr(RESTORING_VAL),
                _ if self.mirror_found => tr(FOUND_VAL),
                _ => tr("Nothing yet"),
            },
            4 => match self.games {
                0 => tr("Nothing yet"),
                1 => tr("1 game"),
                n => tr(&format!("{n} games")),
            },
            _ => String::new(),
        }
    }

    /// The words under the rows, translated; several sentences are separate lines.
    pub(crate) fn words(&self) -> Vec<String> {
        let tr = pocket_ui::i18n::tr;
        match &self.step {
            Step::Rest => match self.sel {
                0 => {
                    let mut out = vec![tr(MIRROR_ABOUT)];
                    if self.mirror_prefs.enabled {
                        if let Some(target) = mirror::resolve_target(&self.mirror_prefs, &self.mirror_targets) {
                            out.push(target.mirror_dir.display().to_string());
                        }
                    }
                    out
                }
                1 => vec![tr(STANDALONE_ABOUT)],
                2 => vec![tr(MIRROR_NOW_ABOUT)],
                3 => vec![tr(RESTORE_ABOUT)],
                _ => vec![tr(ABOUT)],
            },
            Step::Busy(true) => vec![tr(WRITING)],
            Step::Busy(false) if self.unpacking => vec![tr(PLACING)],
            Step::Busy(false) => vec![tr(CHOOSE_FILE)],
            Step::MirrorBusy => vec![tr(MIRROR_BUSY)],
            Step::RestoreBusy => vec![tr(RESTORE_BUSY)],
            Step::Ask { here: 0, .. } => vec![tr(GO_ON)],
            Step::Ask { games, here, again } => again
                .then(|| tr(CHOOSE_AGAIN))
                .into_iter()
                .chain([tr(&format!("{here} of the {games} games in this backup already have saves here.")), tr(ASK_WHICH)])
                .collect(),
            Step::Said(sentence) => sentence.lines().map(tr).collect(),
        }
    }

    /// Steps the Save mirror target choice across `Off` and all discovered storage volumes.
    pub(crate) fn step_mirror(&mut self, forward: bool) {
        let mut choices: Vec<Option<String>> = vec![None];
        if self.mirror_targets.is_empty() {
            choices.push(Some(mirror::INTERNAL_VOLUME.to_string()));
        } else {
            for t in &self.mirror_targets {
                choices.push(Some(t.id.clone()));
            }
        }
        let cur = if !self.mirror_prefs.enabled {
            0
        } else {
            choices
                .iter()
                .position(|c| c.as_deref() == Some(self.mirror_prefs.volume.as_str()))
                .unwrap_or(1)
        };
        let n = choices.len();
        let next = if forward { (cur + 1) % n } else { (cur + n - 1) % n };
        match &choices[next] {
            None => self.mirror_prefs.enabled = false,
            Some(vol) => {
                self.mirror_prefs.enabled = true;
                self.mirror_prefs.volume = vol.clone();
            }
        }
    }

    /// A press of the pad: what it asks of the App. B leaves the page (and, while it asks, cancels as its Cancel row does).
    pub(crate) fn press(&mut self, b: pocket_ui::pad::Button, confirm: pocket_ui::pad::Button, cancel: pocket_ui::pad::Button) -> Press {
        use pocket_ui::pad::Button;
        let n = self.rows().len();
        let asking = matches!(self.step, Step::Ask { .. });
        let locked_in = self.unpacking || matches!(self.step, Step::RestoreBusy);
        match b {
            Button::Up => self.sel = (self.sel + n - 1) % n,
            Button::Down => self.sel = (self.sel + 1) % n,
            Button::Left | Button::Right if !asking && !self.busy() && self.sel == 0 => {
                return Press::StepMirror(b == Button::Right);
            }
            Button::Left | Button::Right if !asking && !self.busy() && self.sel == 1 => {
                return Press::ToggleStandalone;
            }
            b if b == cancel && asking => return Press::Cancel,
            b if b == cancel && locked_in => return Press::Refuse,
            b if b == cancel => return Press::Close,
            b if b == confirm => {
                return match (&self.step, self.sel) {
                    (Step::Ask { here: 0, .. }, 0) => Press::Answer(true),
                    (Step::Ask { here: 0, .. }, _) => Press::Cancel,
                    (Step::Ask { .. }, 0) => Press::Answer(false),
                    (Step::Ask { .. }, 1) => Press::Answer(true),
                    (Step::Ask { .. }, _) => Press::Cancel,
                    (Step::Busy(_) | Step::MirrorBusy | Step::RestoreBusy, _) => Press::Refuse,
                    (_, 0) => Press::StepMirror(true),
                    (_, 1) => Press::ToggleStandalone,
                    (_, 2) => Press::MirrorNow,
                    (_, 3) => Press::RestoreFolder,
                    (_, 4) => Press::Export,
                    _ => Press::Import,
                };
            }
            _ => {}
        }
        Press::Nothing
    }

    /// Reads the picked ZIP's list against the saves that are here now, and asks when that takes an answer. `again`: it was
    /// answered before, for saves that are others by now, so it asks in any case. A plan: go ahead with it. Err: a sentence.
    fn read(&mut self, data: &std::path::Path, known: &[save_transfer::Known], again: bool) -> Result<Option<save_transfer::ImportPlan>, String> {
        let (manifest, names) = self.listing.as_ref().ok_or(FAILED_READ)?;
        let backup = save_transfer::read_backup(data, manifest.as_deref(), names, known)?;
        if backup.here() == 0 && !again {
            return Ok(Some(backup.plan(false)));
        }
        self.step = Step::Ask { games: backup.games(), here: backup.here(), again };
        self.backup = Some(backup);
        self.unpacking = false;
        self.sel = 0;
        Ok(None)
    }

    /// Everything is unpacked: the backup's saves go in. None: the saves here aren't those any more that the player decided
    /// about, nothing was changed, and the page asks again.
    fn put_in(&mut self, data: &std::path::Path, known: &[save_transfer::Known]) -> Option<String> {
        let Some(plan) = self.plan.take() else { return Some(FAILED_READ.into()) };
        let done = import_sentence(&plan);
        let ended = save_import::commit_import(data, plan);
        println!("saves import: {ended:?}");
        match ended {
            Imported::Done(None) => Some(done),
            Imported::Done(Some(kept)) => Some(format!("{done}\n{}", kept_sentence(&kept))),
            Imported::Changed => {
                // What was unpacked is only a copy of the ZIP's. The next answer unpacks it anew.
                save_import::recover_import(data);
                self.read(data, known, true).err()
            }
            other => Some(ended_sentence(&other).into()),
        }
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

/// Whether Android currently grants direct access to shared storage files (`MANAGE_EXTERNAL_STORAGE`).
fn has_files_access() -> bool {
    #[cfg(all(target_os = "android", feature = "handheld"))]
    {
        bridge("filesAccess", &[]) == "true"
    }
    #[cfg(not(all(target_os = "android", feature = "handheld")))]
    {
        !(super::test_driver_dir().is_some()
            && std::env::var_os("POCKETUI_ANDROID_FILES_DENIED").is_some_and(|v| v == "1"))
    }
}

/// The app's data, where the player keeps `saves/<key>` and `states/<key>`.
fn app_data() -> PathBuf {
    #[cfg(target_os = "android")]
    {
        pocket_ui::platform::android::data_dir()
    }
    #[cfg(not(target_os = "android"))]
    {
        std::env::var_os("POCKETUI_ANDROID_FILES").map(PathBuf::from).unwrap_or_default()
    }
}

/// Root of Android's shared storage volumes (`/storage`).
fn storage_root() -> PathBuf {
    #[cfg(target_os = "android")]
    {
        PathBuf::from("/storage")
    }
    #[cfg(not(target_os = "android"))]
    {
        std::env::var_os("POCKETUI_ANDROID_STORAGE")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("/storage"))
    }
}

impl App {
    /// The shelf's games under each of their keys (`android_handheld::game_key`), for backup and mirror remapping.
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
                        known.push(save_transfer::Known {
                            key,
                            system: s.name.clone(),
                            file: file.clone(),
                            title: g.name.clone(),
                            core: if gambatte { "gambatte".into() } else { String::new() },
                        });
                    }
                }
            }
        }
        known
    }

    pub(crate) fn open_save_backup(&mut self) -> Option<SettingsPage> {
        let ui = &mut self.save_backup;
        ui.games = save_transfer::games_with_saves(&app_data());
        ui.mirror_prefs = mirror::Prefs::load(&self.data_dir);
        let root = storage_root();
        ui.mirror_targets = if has_files_access() { mirror::storage_targets(&root) } else { Vec::new() };
        ui.mirror_found = has_files_access() && !mirror::detect_mirrors(&root).is_empty();
        if !matches!(ui.step, Step::Busy(_) | Step::MirrorBusy | Step::RestoreBusy | Step::Ask { .. }) {
            ui.step = Step::Rest;
        }
        ui.sel = ui.sel.min(ui.rows().len().saturating_sub(1));
        ui.open = true;
        Some(SettingsPage::SaveBackup)
    }

    pub(crate) fn save_backup_input(&mut self, b: pocket_ui::pad::Button) -> Option<SettingsPage> {
        let back = Some(SettingsPage::List(super::settings_row(SETTINGS_NAME)));
        match self.save_backup.press(b, CONFIRM, CANCEL) {
            Press::Nothing => {}
            Press::Close => {
                self.save_backup.open = false;
                if matches!(self.save_backup.step, Step::Said(_)) {
                    self.save_backup.step = Step::Rest;
                }
                return back;
            }
            Press::Refuse => pocket_ui::ui_sound::refuse(),
            Press::StepMirror(forward) => {
                self.save_backup.step_mirror(forward);
                let _ = self.save_backup.mirror_prefs.save(&self.data_dir);
                self.save_backup.step = Step::Rest;
            }
            Press::ToggleStandalone => {
                self.save_backup.mirror_prefs.standalone = !self.save_backup.mirror_prefs.standalone;
                let _ = self.save_backup.mirror_prefs.save(&self.data_dir);
                self.save_backup.step = Step::Rest;
            }
            Press::MirrorNow => self.save_mirror_start_manual(),
            Press::RestoreFolder => self.save_mirror_start_restore(),
            Press::Export => self.save_backup_export(),
            Press::Import if self.unfinished_import() => {}
            Press::Import => {
                self.save_backup.step = Step::Busy(false);
                self.save_backup.sel = 5;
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

    fn save_mirror_start_manual(&mut self) {
        if !self.save_backup.mirror_prefs.enabled {
            self.save_backup_said(MIRROR_OFF_NOTE.into());
            return;
        }
        if !has_files_access() {
            self.save_backup_said(MIRROR_NO_ACCESS.into());
            return;
        }
        let root = storage_root();
        let targets = mirror::storage_targets(&root);
        let Some(target) = mirror::resolve_target(&self.save_backup.mirror_prefs, &targets).cloned() else {
            self.save_backup_said(MIRROR_UNAVAILABLE.into());
            return;
        };
        let standalone_roots: Vec<PathBuf> = targets.iter().map(|t| t.root.clone()).collect();
        let include_standalone = self.save_backup.mirror_prefs.standalone;
        let files = app_data();
        let view_data = self.data_dir.clone();
        let known = self.save_backup_known();
        let proxy = self.proxy.clone();
        let now = pocket_ui::recents::now_secs();
        self.save_backup.step = Step::MirrorBusy;
        let spawned = std::thread::Builder::new().name("save-mirror".into()).spawn(move || {
            let report = mirror::mirror_now(
                &files,
                &view_data,
                &target.mirror_dir,
                &standalone_roots,
                include_standalone,
                &known,
                now,
            );
            let _ = proxy.send_event(UserEvent::SaveMirror(MirrorEvent::ManualMirror(report)));
        });
        if spawned.is_err() {
            self.save_backup_said(STOPPED.into());
        }
    }

    fn save_mirror_start_restore(&mut self) {
        if !has_files_access() {
            self.save_backup_said(MIRROR_NO_ACCESS.into());
            return;
        }
        let root = storage_root();
        let targets = mirror::storage_targets(&root);
        let chosen_dir = mirror::resolve_target(&self.save_backup.mirror_prefs, &targets)
            .map(|t| t.mirror_dir.clone())
            .filter(|d| d.is_dir());
        let mirror_dir = chosen_dir.or_else(|| {
            mirror::detect_mirrors(&root)
                .into_iter()
                .next()
                .map(|d| d.target.mirror_dir)
        });
        let Some(mirror_dir) = mirror_dir else {
            self.save_backup_said(MIRROR_NOT_FOUND.into());
            return;
        };
        let files = app_data();
        let view_data = self.data_dir.clone();
        let known = self.save_backup_known();
        let proxy = self.proxy.clone();
        let now = pocket_ui::recents::now_secs();
        self.save_backup.step = Step::RestoreBusy;
        let spawned = std::thread::Builder::new().name("save-mirror-restore".into()).spawn(move || {
            let report = mirror::restore_from_mirror(&files, &view_data, &mirror_dir, &known, now);
            let _ = proxy.send_event(UserEvent::SaveMirror(MirrorEvent::ManualRestore(report)));
        });
        if spawned.is_err() {
            self.save_backup_said(STOPPED.into());
        }
    }

    /// Quiet background mirror after a game returns on Android (never blocks the UI thread).
    #[cfg(all(target_os = "android", feature = "handheld"))]
    pub(crate) fn android_save_mirror_background(&self) {
        if !pocket_ui::device::android_profile() || super::snapshot_run() || !has_files_access() || self.save_backup.importing() || pocket_ui::background_io::paused() {
            return;
        }
        let prefs = mirror::Prefs::load(&self.data_dir);
        if !prefs.enabled {
            return;
        }
        let root = storage_root();
        let files = app_data();
        let view_data = self.data_dir.clone();
        let known = self.save_backup_known();
        let proxy = self.proxy.clone();
        let now = pocket_ui::recents::now_secs();
        let _ = std::thread::Builder::new().name("save-mirror-bg".into()).spawn(move || {
            let targets = mirror::storage_targets(&root);
            let Some(target) = mirror::resolve_target(&prefs, &targets) else { return };
            let standalone_roots: Vec<PathBuf> = targets.iter().map(|t| t.root.clone()).collect();
            // The first pass of an installation that finds an earlier one's mirror brings back what is missing here first.
            if mirror::first_access_due(&files, &view_data) {
                if let Some(restored) = mirror::restore_on_first_access(&files, &view_data, &root, &known, now) {
                    let _ = proxy.send_event(UserEvent::SaveMirror(MirrorEvent::AutoRestore(restored)));
                }
            }
            if let Some(report) = mirror::try_mirror_now(
                &files,
                &view_data,
                &target.mirror_dir,
                &standalone_roots,
                prefs.standalone,
                &known,
                now,
            ) {
                let _ = proxy.send_event(UserEvent::SaveMirror(MirrorEvent::AutoMirror(report)));
            }
        });
    }

    /// The first time this installation can read the files, on a fresh install or after games were played without the
    /// access: looks for an existing `pocket-ui/` mirror and brings back what is missing here, on a background thread.
    pub(crate) fn android_save_mirror_check_first_access(&self) {
        if !pocket_ui::device::android_profile() || super::snapshot_run() || !has_files_access() || self.save_backup.importing() {
            return;
        }
        let files = app_data();
        if !mirror::first_access_due(&files, &self.data_dir) {
            return;
        }
        let root = storage_root();
        // Without such a folder there is nothing to look up the games for (this runs at every start until one exists).
        if !mirror::storage_targets(&root).iter().any(|t| t.mirror_dir.is_dir()) {
            return;
        }
        let view_data = self.data_dir.clone();
        let known = self.save_backup_known();
        let proxy = self.proxy.clone();
        let now = pocket_ui::recents::now_secs();
        let _ = std::thread::Builder::new().name("save-mirror-first".into()).spawn(move || {
            if let Some(restored) = mirror::restore_on_first_access(&files, &view_data, &root, &known, now) {
                let _ = proxy.send_event(UserEvent::SaveMirror(MirrorEvent::AutoRestore(restored)));
            }
        });
    }

    /// Handles completion of a manual or background mirror/restore pass.
    pub(crate) fn save_mirror_event(&mut self, event: MirrorEvent) {
        match event {
            MirrorEvent::ManualMirror(report) => {
                let sentence = report.mirror_sentence();
                println!("save mirror: {}", sentence.replace('\n', " "));
                self.save_backup.mirror_found = has_files_access() && !mirror::detect_mirrors(&storage_root()).is_empty();
                if !self.save_backup.open {
                    self.toast = Some((
                        sentence.lines().map(pocket_ui::i18n::tr).collect::<Vec<_>>().join(" "),
                        std::time::Instant::now(),
                    ));
                }
                self.save_backup_said(sentence);
            }
            MirrorEvent::ManualRestore(report) => {
                let sentence = report.restore_sentence();
                println!("save mirror restore: {}", sentence.replace('\n', " "));
                if report.copied_files > 0 {
                    self.apply_restored_data(report.settings_files > 0);
                }
                if !self.save_backup.open {
                    self.toast = Some((
                        sentence.lines().map(pocket_ui::i18n::tr).collect::<Vec<_>>().join(" "),
                        std::time::Instant::now(),
                    ));
                }
                self.save_backup_said(sentence);
            }
            MirrorEvent::AutoMirror(report) => {
                println!(
                    "save mirror (bg): copied={} unchanged={} standalone={} preserved_newer={} conflicts={} failed={} paused={}",
                    report.copied_files,
                    report.unchanged_files,
                    report.standalone_files,
                    report.preserved_newer,
                    report.conflicts.len(),
                    report.failed,
                    report.paused
                );
                if self.save_backup.open && matches!(self.save_backup.step, Step::Rest) {
                    self.save_backup.mirror_found = has_files_access() && !mirror::detect_mirrors(&storage_root()).is_empty();
                }
            }
            MirrorEvent::AutoRestore(restored) => {
                println!(
                    "save mirror (first access): from {} games={} settings={} held={} kept={}",
                    restored.target.mirror_dir.display(),
                    restored.report.restored_games,
                    restored.report.settings_files,
                    restored.report.held_games,
                    restored.report.kept_earlier
                );
                let mut said = Vec::new();
                if restored.report.copied_files > 0 {
                    self.apply_restored_data(restored.report.settings_files > 0);
                    said.push(pocket_ui::i18n::tr(STARTUP_RESTORED));
                }
                if restored.report.kept_earlier > 0 {
                    said.push(pocket_ui::i18n::tr(mirror::EARLIER_KEPT));
                }
                if !said.is_empty() {
                    self.toast = Some((said.join(" "), std::time::Instant::now()));
                }
            }
        }
        self.request_redraw();
    }

    fn apply_restored_data(&mut self, settings_restored: bool) {
        self.curator.touch();
        self.case_saves_came();
        if settings_restored {
            self.recents = pocket_ui::recents::Recents::load(&self.data_dir);
            self.favorites = pocket_ui::favorites::Favorites::load(&self.data_dir);
            self.library = pocket_ui::library_meta::LibraryMeta::load(&self.data_dir);
            self.save_backup.mirror_prefs = mirror::Prefs::load(&self.data_dir);
        }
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

    /// An earlier import isn't finished: it goes on now, and a new one only begins after it. True: it still isn't, and why
    /// is said.
    fn unfinished_import(&mut self) -> bool {
        let data = app_data();
        if !save_import::unfinished(&data) {
            return false;
        }
        save_import::recover_import(&data);
        self.case_saves_came();
        let Some(why) = save_import::unfinished_words(&data) else { return false };
        self.save_backup_said(if why == save_import::PENDING { WAITS } else { why }.into());
        true
    }

    /// Before a game starts: an import isn't finished with it. It goes on now, and when it can't be finished the player is
    /// told, or asked when a kept moment is gone. True: the game doesn't start now.
    pub(crate) fn import_first(&mut self, system: &str, name: &str, path: &std::path::Path, core: &str) -> bool {
        if !pocket_ui::device::android_profile() {
            return false;
        }
        let data = app_data();
        if data.as_os_str().is_empty() || !save_import::unfinished(&data) {
            return false;
        }
        #[cfg(all(target_os = "android", feature = "handheld"))]
        let key = super::app_android::player_key(path, system, core);
        #[cfg(not(all(target_os = "android", feature = "handheld")))]
        let key = pocket_ui::android_handheld::game_key(path, system, core == "gambatte");
        let Some(key) = key.filter(|k| save_import::waiting(&data, k).is_some()) else { return false };
        save_import::recover_import(&data);
        self.case_saves_came();
        let Some(pending) = save_import::waiting(&data, &key) else { return false };
        println!("launch: {} not started, {pending}", path.display());
        let missing = pending == save_import::ImportPending::Missing;
        let go = pocket_ui::notice::Go::Import { system: system.into(), name: name.into(), path: path.into(), missing };
        self.notice = Some(pocket_ui::notice::Notice::new(pending.words()).go(go));
        self.import_waits_for = Some(key);
        self.request_redraw();
        true
    }

    /// The player's word: the game is played without the moment that was found nowhere.
    pub(crate) fn play_without_moment(&mut self, system: String, name: String, path: PathBuf) {
        if let Some(key) = self.import_waits_for.take() {
            if let Err(e) = save_import::play_without(&app_data(), &key) {
                eprintln!("saves import: {key} stays locked: {e}");
            }
        }
        self.queue_launch(system, name, path);
    }

    fn save_backup_apply(&mut self, plan: save_transfer::ImportPlan) {
        if plan.take.is_empty() {
            bridge("savesCancel", &[]);
            self.save_backup_said(import_sentence(&plan));
            return;
        }
        self.save_backup.step = Step::Busy(false);
        self.save_backup.sel = 5;
        self.save_backup.unpacking = true;
        bridge("importApply", &[&plan.json()]);
        self.save_backup.plan = Some(plan);
        self.save_backup_wait();
    }

    /// Asks Android on a thread until it says how the export or import ended (`savesStatus`, said once).
    fn save_backup_wait(&mut self) {
        let turn = self.save_backup.turn.fetch_add(1, Ordering::SeqCst) + 1;
        let (now, proxy) = (self.save_backup.turn.clone(), self.proxy.clone());
        let unpacking = self.save_backup.unpacking;
        let spawned = std::thread::Builder::new().name("save-backup".into()).spawn(move || {
            let until = std::time::Instant::now() + ASK_FOR;
            while now.load(Ordering::SeqCst) == turn {
                let status = bridge("savesStatus", &[]);
                if !status.is_empty() {
                    let _ = proxy.send_event(UserEvent::SaveBackup(status, turn));
                    return;
                }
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
            "import-failed" if self.save_backup.again => Some(FILE_GONE.to_string()),
            "import-failed" => Some(FAILED_READ.to_string()),
            "no-room" => Some(NO_ROOM.to_string()),
            "cancelled" => Some(STOPPED.to_string()),
            "unpacked" => {
                let known = self.save_backup_known();
                let said = self.save_backup.put_in(&app_data(), &known);
                self.save_backup.again |= said.is_none();
                // The question belongs to the page: left meanwhile, it isn't answered.
                if said.is_none() && !self.save_backup.open { Some(save_transfer::NOT_IMPORTED.to_string()) } else { said }
            }
            "listed" if !self.save_backup.open => Some(STOPPED.to_string()),
            "listed" => {
                let listing: serde_json::Value = serde_json::from_str(rest).unwrap_or_default();
                let names: Vec<String> = listing["names"]
                    .as_array()
                    .map(|a| a.iter().filter_map(|n| n.as_str().map(str::to_string)).collect())
                    .unwrap_or_default();
                let known = self.save_backup_known();
                self.save_backup.listing = Some((listing["manifest"].as_str().map(str::to_string), names));
                match self.save_backup.read(&app_data(), &known, false) {
                    Err(sentence) => Some(sentence),
                    Ok(None) => None,
                    Ok(Some(plan)) => {
                        self.save_backup_apply(plan);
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
            // It ended, one way or the other: only now Android lets go of the picked file.
            if !matches!(state, "exported" | "export-failed") {
                bridge("savesCancel", &[]);
            }
            if state == "unpacked" {
                self.curator.touch();
                self.case_saves_came();
            }
            if !self.save_backup.open {
                self.toast = Some((
                    sentence.lines().map(pocket_ui::i18n::tr).collect::<Vec<_>>().join(" "),
                    std::time::Instant::now(),
                ));
            }
            self.save_backup_said(sentence);
        }
        self.request_redraw();
    }

    fn save_backup_said(&mut self, sentence: String) {
        let ui = &mut self.save_backup;
        ui.games = save_transfer::games_with_saves(&app_data());
        ui.sel = if matches!(ui.step, Step::Ask { .. }) { 5 } else { ui.sel.min(5) };
        ui.step = Step::Said(sentence);
        ui.plan = None;
        ui.backup = None;
        ui.listing = None;
        ui.again = false;
        ui.unpacking = false;
    }

    /// Where the selection stands and what the page says: a change is what the menu sounds answer.
    pub(crate) fn save_backup_row(&self) -> (usize, usize, u8) {
        let step = match self.save_backup.step {
            Step::Rest => 0,
            Step::Busy(_) | Step::MirrorBusy | Step::RestoreBusy => 1,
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
        let locked_in = self.save_backup.unpacking || matches!(self.save_backup.step, Step::RestoreBusy);
        let line_h = pocket_ui::type_scale::line(NU_SMALL, 12);
        let text_w = right - NU_BTN_PAD - left;
        let colour = if matches!(self.save_backup.step, Step::Rest) { pal().text } else { pal().chalk };
        let lines: Vec<String> = self
            .save_backup
            .words()
            .iter()
            .flat_map(|l| self.text.wrap_prose(Face::Body, NU_SMALL, l, text_w))
            .collect();
        let words_h = lines.len() as i32 * line_h;
        let rows_top = if asking { top + 12 + words_h + 16 } else { top };

        // Reserve room for description/status lines beneath the list and scroll cleanly on compact screens.
        let reserved_words = if asking { 0 } else { (lines.len().clamp(1, 3) as i32 * line_h) + 28 };
        let list_h = (hints_top - 12 - reserved_words - rows_top).max(row * 2);
        let visible = ((list_h / row).max(2) as usize).min(rows.len());
        let first = sel.saturating_add(1).saturating_sub(visible).min(rows.len().saturating_sub(visible));

        for (slot, i) in (first..first + visible).enumerate() {
            let y = rows_top + slot as i32 * row;
            self.hits.row(Area::new(pad, y, right - pad, row), i);
            let selected = i == sel;
            let base = pocket_ui::kit::row_label(c, &mut self.text, (pad, y, right - pad, row), font, rows[i], selected);
            let raw_val = self.save_backup.value(i);
            let shown_val = if self.save_backup.changes_in_place(i) && selected && !raw_val.is_empty() {
                format!("‹ {raw_val} ›")
            } else {
                raw_val
            };
            pocket_ui::kit::row_value(c, &mut self.text, font, right - NU_BTN_PAD, base, &shown_val, selected);
        }
        if rows.len() > visible {
            pocket_ui::kit::scrollbar(c, rows_top, visible as i32 * row, first, visible, rows.len());
        }
        self.hits.list(sel, rows.len(), 0.0, row as f32);

        let mut y = if asking {
            top + 12 + line_h - 8
        } else {
            rows_top + visible as i32 * row + 20 + line_h - 8
        };
        let bottom = if asking { rows_top } else { hints_top - 12 };
        for (n, line) in lines.iter().enumerate() {
            if y > bottom {
                break;
            }
            let line = if y + line_h > bottom && n + 1 < lines.len() {
                self.text.fit(Face::Body, NU_SMALL, &format!("{line} …"), text_w)
            } else {
                line.clone()
            };
            self.text.draw(c, Face::Body, NU_SMALL, left, y, colour, &line);
            y += line_h;
        }
        let mut hints = if locked_in {
            vec![]
        } else {
            vec![("B", if asking { "Cancel" } else { "Back" })]
        };
        if !self.save_backup.busy() {
            if self.save_backup.changes_in_place(sel) {
                hints.push(("< >", "Change"));
            } else {
                hints.push(("A", "Choose"));
            }
        }
        self.nu_hints(c, &hints);
    }

    /// `--snapshot save-backup[:<step>]`: the page at rest, `busy`, `ask`, `ask-again`, `ask-none`, `kept`, `done`, `nothing` or `mirror`.
    pub(crate) fn save_backup_snapshot(&mut self, state: &str) -> bool {
        let Some(rest) = state.strip_prefix("save-backup") else { return false };
        let ui = &mut self.save_backup;
        ui.games = 4;
        ui.mirror_prefs = mirror::Prefs::default();
        ui.mirror_targets = vec![mirror::StorageTarget {
            id: mirror::INTERNAL_VOLUME.to_string(),
            label: "Internal storage".to_string(),
            root: PathBuf::from("/storage/emulated/0"),
            mirror_dir: PathBuf::from("/storage/emulated/0/pocket-ui"),
        }];
        ui.mirror_found = true;
        ui.step = match rest.trim_start_matches(':') {
            "busy" => Step::Busy(false),
            "ask" => Step::Ask { games: 3, here: 2, again: false },
            "ask-again" => Step::Ask { games: 3, here: 2, again: true },
            "ask-none" => Step::Ask { games: 3, here: 0, again: true },
            "kept" => Step::Said(format!("{}\n{}", import_sentence(&save_transfer::ImportPlan::counted(2, 1)), kept_sentence("1766822400000.old".as_ref()))),
            "done" => Step::Said(import_sentence(&save_transfer::ImportPlan::counted(2, 1))),
            "nothing" => {
                ui.games = 0;
                Step::Said(NOTHING_HERE.into())
            }
            "mirror" => Step::Said(
                mirror::Report {
                    copied_files: 6,
                    mirrored_games: 3,
                    standalone_emulators: vec!["dolphin".into(), "nethersx2".into()],
                    ..Default::default()
                }
                .mirror_sentence(),
            ),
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

    #[test]
    fn android_s_handheld_view_has_save_backup_and_linux_has_not() {
        assert!(!pocket_ui::device::hides_in("android_saves", false, false, true), "Settings › System › Save backup on Android");
        assert!(pocket_ui::device::hides_in("android_saves", true, false, false), "not on a Linux handheld (Backup & reset is there)");
    }

    #[test]
    fn the_page_walks_mirror_export_import_and_the_question_with_the_pad() {
        let mut ui = SaveBackupUi {
            games: 2,
            mirror_prefs: mirror::Prefs::default(),
            mirror_targets: vec![
                mirror::StorageTarget {
                    id: "internal".into(),
                    label: "Internal storage".into(),
                    root: PathBuf::from("/storage/emulated/0"),
                    mirror_dir: PathBuf::from("/storage/emulated/0/pocket-ui"),
                },
                mirror::StorageTarget {
                    id: "1234-ABCD".into(),
                    label: "Storage card (1234-ABCD)".into(),
                    root: PathBuf::from("/storage/1234-ABCD"),
                    mirror_dir: PathBuf::from("/storage/1234-ABCD/pocket-ui"),
                },
            ],
            ..Default::default()
        };
        assert_eq!(ui.rows(), [ROW_MIRROR, ROW_STANDALONE, ROW_MIRROR_NOW, ROW_RESTORE_FOLDER, ROW_EXPORT, ROW_IMPORT]);
        // Row 0: Save mirror cycles with Left/Right/A.
        assert_eq!(ui.press(Button::Right, A, B), Press::StepMirror(true));
        ui.step_mirror(true);
        assert!(ui.mirror_prefs.enabled && ui.mirror_prefs.volume == "1234-ABCD");
        ui.step_mirror(true);
        assert!(!ui.mirror_prefs.enabled);
        ui.step_mirror(true);
        assert!(ui.mirror_prefs.enabled && ui.mirror_prefs.volume == "internal");
        // Row 1: Emulator app saves toggles.
        assert_eq!(ui.press(Button::Down, A, B), Press::Nothing);
        assert_eq!(ui.press(Button::Right, A, B), Press::ToggleStandalone);
        // Row 2: Mirror now.
        assert_eq!(ui.press(Button::Down, A, B), Press::Nothing);
        assert_eq!(ui.press(A, A, B), Press::MirrorNow);
        // Row 3: Restore from folder.
        assert_eq!(ui.press(Button::Down, A, B), Press::Nothing);
        assert_eq!(ui.press(A, A, B), Press::RestoreFolder);
        // Row 4: Export saves.
        assert_eq!(ui.press(Button::Down, A, B), Press::Nothing);
        assert_eq!(ui.press(A, A, B), Press::Export);
        // Row 5: Import saves.
        assert_eq!(ui.press(Button::Down, A, B), Press::Nothing);
        assert_eq!(ui.press(A, A, B), Press::Import);
        // Wrap around to row 0.
        ui.press(Button::Down, A, B);
        assert_eq!(ui.sel, 0);
        // While Android has the file: A refuses, B leaves.
        ui.step = Step::Busy(false);
        assert_eq!(ui.press(A, A, B), Press::Refuse);
        assert_eq!(ui.press(B, A, B), Press::Close);
        // While unpacking or restoring from folder, B refuses so no game starts mid-restore.
        ui.unpacking = true;
        assert_eq!(ui.press(B, A, B), Press::Refuse);
        ui.unpacking = false;
        ui.step = Step::RestoreBusy;
        assert_eq!(ui.press(B, A, B), Press::Refuse);
        // The ZIP overwrite question: keep, use the backup's, cancel; B cancels.
        ui.step = Step::Ask { games: 3, here: 2, again: false };
        ui.sel = 0;
        assert_eq!(ui.rows(), [KEEP_HERE, USE_BACKUP, "Cancel"]);
        assert_eq!(ui.press(A, A, B), Press::Answer(false));
        ui.sel = 1;
        assert_eq!(ui.press(A, A, B), Press::Answer(true));
        ui.sel = 2;
        assert_eq!(ui.press(A, A, B), Press::Cancel);
        assert_eq!(ui.press(B, A, B), Press::Cancel);
    }

    /// Never an empty page: every row, state, and mirror sentence is translated in every language.
    #[test]
    fn every_step_says_where_it_stands_in_every_language() {
        let done = |restored, kept| Step::Said(import_sentence(&save_transfer::ImportPlan::counted(restored, kept)));
        let mirror_done = Step::Said(
            mirror::Report {
                copied_files: 4,
                mirrored_games: 2,
                standalone_emulators: vec!["dolphin".into(), "ppsspp".into()],
                preserved_newer: 1,
                ..Default::default()
            }
            .mirror_sentence(),
        );
        let restore_done = Step::Said(
            mirror::Report {
                copied_files: 3,
                restored_games: 2,
                settings_files: 1,
                preserved_newer: 1,
                ..Default::default()
            }
            .restore_sentence(),
        );
        let steps = [
            Step::Rest,
            Step::Busy(true),
            Step::Busy(false),
            Step::MirrorBusy,
            Step::RestoreBusy,
            Step::Ask { games: 3, here: 2, again: false },
            Step::Ask { games: 3, here: 2, again: true },
            Step::Ask { games: 3, here: 0, again: true },
            Step::Said(NO_ROOM.into()),
            Step::Said(kept_sentence("1766822400000.old".as_ref())),
            done(2, 1),
            done(0, 3),
            mirror_done,
            restore_done,
        ];
        for lang in pocket_ui::i18n::Lang::ALL.iter().copied() {
            let _l = pocket_ui::i18n::for_this_thread(lang);
            for step in &steps {
                let ui = SaveBackupUi { step: step.clone(), ..Default::default() };
                let words = ui.words();
                assert!(!words.is_empty() && words.iter().all(|w| !w.trim().is_empty()), "{lang:?} {step:?}");
                if lang == pocket_ui::i18n::Lang::En {
                    assert!(words.iter().all(|w| !w.contains("phone")), "{words:?}");
                } else {
                    for r in ui.rows() {
                        assert_ne!(pocket_ui::i18n::tr(r), *r, "{lang:?} has no line for {r}");
                    }
                    let english: Vec<String> = {
                        let _e = pocket_ui::i18n::for_this_thread(pocket_ui::i18n::Lang::En);
                        ui.words()
                    };
                    for (said, line) in words.iter().zip(&english) {
                        assert_ne!(said, line, "{lang:?} has no line for {line}");
                    }
                }
            }
            if lang != pocket_ui::i18n::Lang::En {
                for line in [
                    SETTINGS_NAME, SETTINGS_LINE, ROW_MIRROR, ROW_STANDALONE, ROW_MIRROR_NOW, ROW_RESTORE_FOLDER,
                    MIRROR_ABOUT, STANDALONE_ABOUT, MIRROR_NOW_ABOUT, RESTORE_ABOUT, MIRROR_BUSY, RESTORE_BUSY,
                    MIRROR_OFF_NOTE, MIRROR_NO_ACCESS, MIRROR_UNAVAILABLE, MIRROR_NOT_FOUND, STARTUP_RESTORED,
                    MIRRORING_VAL, RESTORING_VAL, FOUND_VAL, "Internal storage", "Storage card (1234-ABCD)",
                    ABOUT, WRITING, CHOOSE_FILE, PLACING, FINISH_IMPORT, NOTHING_HERE, ASK_WHICH,
                    STOPPED, FAILED_WRITE, FAILED_READ, NO_ROOM, KEEP_HERE, USE_BACKUP, CHOOSE_AGAIN, GO_ON, CONTINUE_IMPORT,
                    FILE_GONE, WAITS, FINISHED, save_transfer::NOT_IMPORTED, save_import::PENDING, save_import::MISSING,
                    pocket_ui::save_copy::SAVES_IN_USE,
                    "2 of the 3 games in this backup already have saves here.",
                    "Mirrored saves for 1 game to pocket-ui/.",
                    "Updated pocket-ui/ mirror folder.",
                    "Your pocket-ui/ folder is already up to date.",
                    "Protected standalone saves for 1 emulator app.",
                    mirror::EARLIER_KEPT,
                    "Kept 2 newer or conflicting files in pocket-ui/ untouched.",
                    "Some files could not be mirrored. Check storage space and permissions.",
                    "Restored saves for 1 game from pocket-ui/.",
                    "Kept 2 newer or conflicting files on this device untouched.",
                    "Some files in pocket-ui/ could not be restored. Existing saves were kept.",
                    "Everything from pocket-ui/ is already on this device.",
                    "The mirror folder path is a symlink and was refused for safety.",
                    "Could not open the pocket-ui/ mirror folder. Check that the storage is available.",
                    "No pocket-ui/ folder was found on that storage.",
                    "No saves or settings were found in pocket-ui/.",
                    "This mirror folder was made by a newer pocket-ui. Update the app first.",
                    "The pocket-ui/ folder manifest could not be read.",
                ] {
                    assert_ne!(pocket_ui::i18n::tr(line), line, "{lang:?} has no line for {line}");
                }
            }
        }
    }

    /// A page that got the picked ZIP's list, as Android's answer brings it (`save_backup_event`).
    fn listed(files: &[(&str, &[u8])]) -> SaveBackupUi {
        let dated: std::collections::BTreeMap<&str, u64> = files.iter().map(|(n, _)| (*n, 1_700_000_000_000)).collect();
        let manifest = serde_json::json!({ "format": 1, "app": "pocket-ui", "files": dated }).to_string();
        let names = files.iter().map(|(n, _)| n.to_string()).chain([save_transfer::MANIFEST.to_string()]).collect();
        SaveBackupUi { listing: Some((Some(manifest), names)), step: Step::Busy(false), open: true, sel: 5, ..Default::default() }
    }

    /// What the Java side does with a plan: every file it takes lies unpacked beside the saves.
    fn unpacks(ui: &mut SaveBackupUi, plan: save_transfer::ImportPlan, files: &[(&str, &[u8])], data: &std::path::Path) {
        for take in &plan.take {
            put(&data.join(save_import::IMPORT_PART), &take.to, files.iter().find(|(n, _)| *n == take.entry).unwrap().1);
        }
        ui.unpacking = true;
        ui.plan = Some(plan);
    }

    fn put(data: &std::path::Path, name: &str, bytes: &[u8]) {
        let path = data.join(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, bytes).unwrap();
    }

    /// The saves here change while the ZIP is unpacked: nothing goes in on an answer that was given for others, and the page
    /// asks once more, also when no question was needed before and when the saves are gone by now.
    #[test]
    fn saves_that_changed_meanwhile_bring_the_question_back() {
        let srm = "saves/00000000000000aa/Zelda.srm";
        let zip: &[(&str, &[u8])] = &[(srm, b"the backup's")];
        let known = [save_transfer::Known { key: "00000000000000aa".into(), system: "gba".into(), file: "Zelda.gba".into(), title: "Zelda".into(), core: String::new() }];
        // Before: what lies here when the ZIP is listed. After: what lies here once it is unpacked.
        let cases: [(&str, Option<&[u8]>, Option<&[u8]>); 3] = [
            ("played for the first time meanwhile", None, Some(b"played")),
            ("played on meanwhile", Some(b"before"), Some(b"played")),
            ("deleted meanwhile", Some(b"before"), None),
        ];
        for (what, before, after) in cases {
            let dir = tempfile::tempdir().unwrap();
            let data = dir.path();
            let now = |bytes: Option<&[u8]>| match bytes {
                Some(b) => put(data, srm, b),
                None => {
                    let _ = std::fs::remove_file(data.join(srm));
                }
            };
            now(before);
            let mut ui = listed(zip);
            let plan = match ui.read(data, &known, false).unwrap() {
                Some(plan) => plan,
                None => {
                    assert_eq!(ui.step, Step::Ask { games: 1, here: 1, again: false }, "{what}");
                    ui.backup.take().unwrap().plan(true)
                }
            };
            unpacks(&mut ui, plan, zip, data);
            now(after);

            assert_eq!(ui.put_in(data, &known), None, "{what}: an end is said before the player was asked again");
            let here = usize::from(after.is_some());
            assert_eq!(ui.step, Step::Ask { games: 1, here, again: true }, "{what}");
            assert!(ui.importing() && !ui.unpacking && ui.sel == 0, "{what}: no game starts, and the page can be left");
            assert_eq!(std::fs::read(data.join(srm)).ok().as_deref(), after, "{what}: the save here isn't the player's any more");
            assert!(!data.join(save_import::IMPORT_PART).exists(), "{what}: the unpacked copy stays behind");
            let first = ui.words()[0].clone();
            assert_eq!(first, if here == 0 { GO_ON } else { CHOOSE_AGAIN }, "{what}");
            // Keep is an answer only where there is something to keep.
            assert_eq!(ui.rows().contains(&KEEP_HERE), here == 1, "{what}");

            // The new answer counts for what lies here now.
            assert_eq!(ui.press(Button::Down, A, B), Press::Nothing);
            if here == 0 {
                assert_eq!(ui.press(A, A, B), Press::Cancel, "{what}");
                ui.sel = 0;
            }
            assert_eq!(ui.press(A, A, B), Press::Answer(true), "{what}");
            let plan = ui.backup.take().unwrap().plan(true);
            unpacks(&mut ui, plan, zip, data);
            let said = ui.put_in(data, &known).expect(what);
            assert!(said.starts_with(&import_sentence(&save_transfer::ImportPlan::counted(1, 0))), "{what}: {said}");
            assert_eq!(std::fs::read(data.join(srm)).unwrap(), b"the backup's", "{what}");
            assert!(!save_import::unfinished(data), "{what}");
        }
    }

    #[test]
    fn no_game_starts_while_a_backup_or_mirror_restore_is_put_in_place() {
        let launch = include_str!("app_launch.rs");
        let queue = &launch[launch.find("fn queue_launch(").unwrap()..];
        let guard = queue.find("if self.save_backup.importing() {").expect("queue_launch refuses during an import");
        assert!(guard < queue.find("if let Some(run) = &self.running").unwrap(), "before anything is prepared");
        let mut ui = SaveBackupUi { step: Step::Busy(false), unpacking: true, ..Default::default() };
        assert_eq!(ui.press(B, A, B), Press::Refuse);
        let mut restoring = SaveBackupUi { step: Step::RestoreBusy, ..Default::default() };
        assert_eq!(restoring.press(B, A, B), Press::Refuse);
        for (step, unpacking, importing) in [
            (Step::Busy(false), false, true),
            (Step::Ask { games: 2, here: 1, again: false }, false, true),
            (Step::Ask { games: 2, here: 0, again: true }, false, true),
            (Step::Busy(false), true, true),
            (Step::RestoreBusy, false, true),
            (Step::MirrorBusy, false, false),
            (Step::Busy(true), false, false),
            (Step::Rest, false, false),
            (Step::Said(STOPPED.into()), false, false),
        ] {
            assert_eq!(SaveBackupUi { step: step.clone(), unpacking, ..Default::default() }.importing(), importing, "{step:?}");
        }
    }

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
