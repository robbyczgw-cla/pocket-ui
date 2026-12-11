//! "Older saves": the sheet opened from a game's card (More → Older saves) that lists automatic
//! older versions of the game's in-game battery save and restores a chosen one after two A presses.
//! Pure state machine and row formatting; painting and worker threads live in `app_save_history.rs`.

use std::path::PathBuf;

use crate::pad::Button;
use crate::save_history::{Entry, RestoreError};

/// Target game and save paths currently open in the Older saves sheet.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Target {
    pub system: String,
    pub game_name: String,
    pub rom_path: PathBuf,
    pub rom_stem: String,
    pub sram_path: PathBuf,
    pub rtc_path: Option<PathBuf>,
}

/// The ending of the battery save pocket-core writes for `system` (`.srm`, `.sav` for NDS); None for systems it doesn't
/// host or whose cores keep their own saves (`no_states`: ScummVM, PICO-8, TIC-80).
pub fn save_ext_for(system: &str) -> Option<&'static str> {
    if crate::hostsys::HANDHELD_CORES.iter().any(|(s, _)| *s == system) {
        return Some("srm");
    }
    let host = crate::hostsys::find(system)?;
    if host.no_states.is_some() {
        return None;
    }
    Some(host.save_ext)
}

/// Resolve the battery-save target for a game card, matching `pocket-core`'s exact save path
/// (`POCKET_CORE_SAVE_DIR/<system>` on Brick/dArkOS, beside the ROM on ROCKNIX, using
/// `hostsys::HostSystem::save_ext` so NDS maps to `.sav` and other systems to `.srm`).
/// Returns `None` for non-hosted systems (standalone emulators, ports) and systems whose cores
/// manage their own save storage (`no_states`: ScummVM, PICO-8, TIC-80).
pub fn target_for_game(system: &str, game_name: &str, rom_path: &std::path::Path) -> Option<Target> {
    target_for_game_patched(system, game_name, rom_path, &[])
}

/// Like [`target_for_game`], isolating battery-save history under the active soft patch's deterministic key.
pub fn target_for_game_patched(system: &str, game_name: &str, rom_path: &std::path::Path, patches: &[PathBuf]) -> Option<Target> {
    let save_ext = save_ext_for(system)?;
    rom_path.file_stem()?.to_str()?;
    let rom_stem = crate::softpatch::save_stem(rom_path, patches);
    let save_dir = {
        #[cfg(not(target_os = "android"))]
        let own = std::env::var_os("POCKET_CORE_SAVE_DIR").filter(|s| !s.is_empty()).map(|d| PathBuf::from(d).join(system));
        #[cfg(target_os = "android")]
        let own: Option<PathBuf> = None;
        own.or_else(|| rom_path.parent().map(PathBuf::from))?
    };
    let sram_path = save_dir.join(format!("{rom_stem}.{save_ext}"));
    let save_root = crate::save_history::default_save_root();
    if !crate::save_history::is_under_save_root(&save_root, &sram_path) {
        return None;
    }
    let rtc_path = Some(save_dir.join(format!("{rom_stem}.rtc")));
    Some(Target {
        system: system.to_string(),
        game_name: game_name.to_string(),
        rom_path: rom_path.to_path_buf(),
        rom_stem,
        sram_path,
        rtc_path,
    })
}

/// One row shown in the list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VersionRow {
    pub id: String,
    /// "In-game save" or "Before restore".
    pub label: &'static str,
    /// Local date and time, e.g. "29 Nov 2026, 08:15".
    pub when: String,
    /// Human-readable size, e.g. "32 KB".
    pub size: String,
}

/// What a button press asks the App to do.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Action {
    Nothing,
    Close,
    /// Restore the history entry with this `id` (on a worker thread).
    Restore { entry_id: String },
}

/// State of the Older saves sheet for one game.
#[derive(Clone, Debug)]
pub struct SaveHistoryPage {
    pub target: Target,
    pub entries: Vec<Entry>,
    pub sel: usize,
    /// Armed second-A confirmation for `entries[i]`.
    pub confirm: Option<usize>,
    /// True while the initial list is being read on a background thread.
    pub loading: bool,
    /// True while a restore is running on a background thread.
    pub busy: bool,
    /// Outcome of the last restore attempt: `(message, is_error)`.
    pub message: Option<(String, bool)>,
}

impl SaveHistoryPage {
    /// Start in the loading state while the background worker reads the game's history manifest.
    pub fn loading(target: Target) -> Self {
        Self {
            target,
            entries: Vec::new(),
            sel: 0,
            confirm: None,
            loading: true,
            busy: false,
            message: None,
        }
    }

    /// Build a ready page directly (used by unit tests and visual snapshots).
    pub fn ready(target: Target, entries: Vec<Entry>) -> Self {
        Self {
            target,
            entries,
            sel: 0,
            confirm: None,
            loading: false,
            busy: false,
            message: None,
        }
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Populate entries once the background loader finishes.
    pub fn loaded(&mut self, entries: Vec<Entry>) {
        self.loading = false;
        self.entries = entries;
        self.sel = self.sel.min(self.entries.len().saturating_sub(1));
        self.confirm = None;
    }

    /// Format visible rows, newest first (matching `entries`).
    pub fn rows(&self) -> Vec<VersionRow> {
        self.entries
            .iter()
            .map(|e| VersionRow {
                id: e.id.clone(),
                label: e.reason.label(),
                when: crate::sync_conflicts::when(e.ts),
                size: crate::ports::size_label(e.bytes),
            })
            .collect()
    }

    /// Handle a D-pad or face-button press.
    pub fn press(&mut self, b: Button, confirm: Button, cancel: Button) -> Action {
        if self.busy {
            return Action::Nothing;
        }
        let n = self.entries.len();
        if b == Button::Up && n > 0 {
            self.sel = (self.sel + n - 1) % n;
            self.confirm = None;
            self.message = None;
        } else if b == Button::Down && n > 0 {
            self.sel = (self.sel + 1) % n;
            self.confirm = None;
            self.message = None;
        } else if b == cancel {
            if self.confirm.take().is_some() {
                return Action::Nothing;
            }
            return Action::Close;
        } else if b == confirm && !self.loading && n > 0 {
            if self.confirm == Some(self.sel) {
                self.confirm = None;
                self.busy = true;
                self.message = None;
                return Action::Restore { entry_id: self.entries[self.sel].id.clone() };
            }
            self.confirm = Some(self.sel);
            self.message = None;
        }
        Action::Nothing
    }

    /// Touch tap on row `i`: first tap selects (and arms if already selected); tapping the armed row restores.
    pub fn tap_row(&mut self, i: usize) -> Action {
        if self.busy || self.loading || i >= self.entries.len() {
            return Action::Nothing;
        }
        if self.sel != i {
            self.sel = i;
            self.confirm = None;
            self.message = None;
            return Action::Nothing;
        }
        if self.confirm == Some(i) {
            self.confirm = None;
            self.busy = true;
            self.message = None;
            return Action::Restore { entry_id: self.entries[i].id.clone() };
        }
        self.confirm = Some(i);
        self.message = None;
        Action::Nothing
    }

    /// Apply the worker's restore outcome and refreshed history list.
    pub fn restored(&mut self, result: Result<String, String>, refreshed: Option<Vec<Entry>>) {
        self.busy = false;
        self.confirm = None;
        if let Some(entries) = refreshed {
            self.entries = entries;
            self.sel = 0;
        }
        match result {
            Ok(msg) => self.message = Some((msg, false)),
            Err(msg) => self.message = Some((msg, true)),
        }
    }

    /// Footer guidance text and whether to style it as a warning/confirm emphasis.
    pub fn footer(&self) -> (FooterKind, String) {
        if self.busy {
            return (FooterKind::Muted, "Restoring…".into());
        }
        if let Some((msg, is_err)) = &self.message {
            return (if *is_err { FooterKind::Alert } else { FooterKind::Success }, msg.clone());
        }
        if self.confirm == Some(self.sel) && !self.entries.is_empty() {
            return (
                FooterKind::Confirm,
                "Press A again to restore this save. Your current save is backed up here first, and the next start loads from this save.".into(),
            );
        }
        if !self.entries.is_empty() {
            return (
                FooterKind::Muted,
                "Press A to restore the selected save. Your current save is kept here first.".into(),
            );
        }
        (FooterKind::Muted, String::new())
    }

    /// Bottom hint bar items for the current state.
    pub fn hints(&self) -> Vec<(&'static str, &'static str)> {
        if self.busy {
            Vec::new()
        } else if self.confirm.is_some() {
            vec![("B", "Cancel"), ("A", "Restore now")]
        } else if self.loading || self.entries.is_empty() {
            vec![("B", "Back")]
        } else {
            vec![("B", "Back"), ("A", "Restore")]
        }
    }

    /// Short, calm empty-state heading and body.
    pub fn empty_copy(&self) -> (&'static str, &'static str) {
        if self.loading {
            ("Loading…", "Checking saved versions for this game.")
        } else {
            (
                "No older saves yet",
                "Older in-game saves are kept here automatically when a game overwrites them.",
            )
        }
    }
}

/// Visual tone for the footer message under the list.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FooterKind {
    Muted,
    Confirm,
    Success,
    Alert,
}

/// User-facing text for a successful restore.
pub fn restored_message(had_before_backup: bool) -> String {
    if had_before_backup {
        "Restored. Your previous save is kept at the top of this list.".into()
    } else {
        "Restored. The next start loads from this save.".into()
    }
}

/// User-facing text for a restore failure. Only pre-commit failures claim nothing was changed;
/// post-journal failures report that recovery needs a retry or restart.
pub fn restore_error_message(err: &RestoreError) -> String {
    match err {
        RestoreError::OpenConflict => "There are two versions of this save. Choose one in Two versions first.".into(),
        RestoreError::SharedName => "Another game has this file name. Rename one before restoring.".into(),
        RestoreError::Damaged(_) => "This older save could not be read. Nothing was changed.".into(),
        RestoreError::BackupFailed(_) => "Your current save could not be backed up first. Nothing was changed.".into(),
        RestoreError::Io(_) => "Could not restore the save. Nothing was changed.".into(),
        RestoreError::PartialCommit(_) => "Restore did not finish cleanly. Restart or try again to finish recovery.".into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::save_history::Reason;

    const CONFIRM: Button = Button::East;
    const CANCEL: Button = Button::South;

    fn sample_target() -> Target {
        Target {
            system: "gba".into(),
            game_name: "Pokemon Emerald".into(),
            rom_path: PathBuf::from("/storage/roms/gba/Pokemon Emerald.gba"),
            rom_stem: "Pokemon Emerald".into(),
            sram_path: PathBuf::from("/storage/roms/gba/Pokemon Emerald.srm"),
            rtc_path: None,
        }
    }

    fn sample_entries() -> Vec<Entry> {
        vec![
            Entry {
                id: "1795852800-001".into(),
                ts: 1_795_852_800,
                reason: Reason::BeforeRestore,
                orig_name: "Pokemon Emerald.srm".into(),
                stored: "1795852800-001.srm".into(),
                rtc_name: None,
                rtc_stored: None,
                bytes: 128 * 1024,
                sha256: "a".repeat(64),
            },
            Entry {
                id: "1795849200-000".into(),
                ts: 1_795_849_200,
                reason: Reason::BeforeOverwrite,
                orig_name: "Pokemon Emerald.srm".into(),
                stored: "1795849200-000.srm".into(),
                rtc_name: None,
                rtc_stored: None,
                bytes: 128 * 1024,
                sha256: "b".repeat(64),
            },
        ]
    }

    #[test]
    fn target_for_game_matches_hosted_extensions_and_skips_standalone_or_no_states() {
        let gba = target_for_game("gba", "Zelda", std::path::Path::new("/storage/roms/gba/Zelda.gba")).unwrap();
        assert_eq!(gba.sram_path, PathBuf::from("/storage/roms/gba/Zelda.srm"));
        assert_eq!(gba.rtc_path, Some(PathBuf::from("/storage/roms/gba/Zelda.rtc")));

        let nds = target_for_game("nds", "Mario", std::path::Path::new("/storage/roms/nds/Mario.nds")).unwrap();
        assert_eq!(nds.sram_path, PathBuf::from("/storage/roms/nds/Mario.sav"));

        assert!(target_for_game("ps2", "Shadow", std::path::Path::new("/storage/roms/ps2/Shadow.chd")).is_none());
        assert!(target_for_game("scummvm", "Monkey", std::path::Path::new("/storage/roms/scummvm/Monkey.scummvm")).is_none());
        // Removable secondary ArkOS cards (`/storage/games-external`) and masked internal paths
        // outside `default_save_root()` do not get cross-card save history.
        assert!(target_for_game("gba", "Zelda", std::path::Path::new("/storage/games-external/gba/Zelda.gba")).is_none());
        assert!(target_for_game("gba", "Zelda", std::path::Path::new("/storage/games-internal/roms/gba/Zelda.gba")).is_none());
    }

    #[test]
    fn empty_state_is_clear_positive_and_closes_on_b() {
        let mut p = SaveHistoryPage::ready(sample_target(), Vec::new());
        assert!(p.is_empty());
        assert_eq!(p.empty_copy().0, "No older saves yet");
        assert_eq!(p.hints(), vec![("B", "Back")]);
        assert_eq!(p.press(CONFIRM, CONFIRM, CANCEL), Action::Nothing);
        assert_eq!(p.press(CANCEL, CONFIRM, CANCEL), Action::Close);
    }

    #[test]
    fn restore_requires_two_a_presses_and_b_or_move_cancels_arming() {
        let mut p = SaveHistoryPage::ready(sample_target(), sample_entries());
        assert_eq!(p.rows().len(), 2);
        assert_eq!(p.rows()[0].label, "Before restore");
        assert_eq!(p.rows()[1].label, "In-game save");
        assert_eq!(p.hints(), vec![("B", "Back"), ("A", "Restore")]);

        // Move to second entry and arm with first A.
        assert_eq!(p.press(Button::Down, CONFIRM, CANCEL), Action::Nothing);
        assert_eq!(p.sel, 1);
        assert_eq!(p.press(CONFIRM, CONFIRM, CANCEL), Action::Nothing);
        assert_eq!(p.confirm, Some(1));
        assert_eq!(p.footer().0, FooterKind::Confirm);
        assert_eq!(p.hints(), vec![("B", "Cancel"), ("A", "Restore now")]);

        // B while armed cancels confirmation without closing the sheet.
        assert_eq!(p.press(CANCEL, CONFIRM, CANCEL), Action::Nothing);
        assert_eq!(p.confirm, None);

        // Moving selection disarms too.
        assert_eq!(p.press(CONFIRM, CONFIRM, CANCEL), Action::Nothing);
        assert_eq!(p.confirm, Some(1));
        assert_eq!(p.press(Button::Up, CONFIRM, CANCEL), Action::Nothing);
        assert_eq!((p.sel, p.confirm), (0, None));

        // Two A presses on row 0 triggers Restore and enters busy state.
        assert_eq!(p.press(CONFIRM, CONFIRM, CANCEL), Action::Nothing);
        assert_eq!(
            p.press(CONFIRM, CONFIRM, CANCEL),
            Action::Restore { entry_id: "1795852800-001".into() }
        );
        assert!(p.busy);
        assert!(p.hints().is_empty());
        // Inputs ignored while busy.
        assert_eq!(p.press(CANCEL, CONFIRM, CANCEL), Action::Nothing);
        assert_eq!(p.press(CONFIRM, CONFIRM, CANCEL), Action::Nothing);

        // Completion clears busy, refreshes entries, and shows success.
        let refreshed = sample_entries();
        p.restored(Ok(restored_message(true)), Some(refreshed));
        assert!(!p.busy);
        assert_eq!(p.footer().0, FooterKind::Success);
        assert_eq!(p.press(CANCEL, CONFIRM, CANCEL), Action::Close);
    }

    #[test]
    fn failed_restore_shows_alert_and_keeps_list_interactive() {
        let mut p = SaveHistoryPage::ready(sample_target(), sample_entries());
        p.press(CONFIRM, CONFIRM, CANCEL);
        p.press(CONFIRM, CONFIRM, CANCEL);
        p.restored(Err(restore_error_message(&RestoreError::OpenConflict)), None);
        assert!(!p.busy);
        assert_eq!(p.footer().0, FooterKind::Alert);
        assert!(p.footer().1.contains("Two versions"));
        let partial = restore_error_message(&RestoreError::PartialCommit("disk error".into()));
        assert!(!partial.contains("Nothing was changed"), "partial commit must not falsely claim nothing changed: {partial}");
        assert_eq!(p.press(CANCEL, CONFIRM, CANCEL), Action::Close);
    }
}
