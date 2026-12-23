//! Part of the pocket-ui binary: Settings › Games › Import saves (`pocket_ui::card_save_import`
//! on Linux, `pocket_ui::android_save_import` on Android).
//!
//! Scans separate save folders (`saves/<system>/`, `Saves/<system>/`, `Saves/.../<core>/`,
//! `RetroArch/saves/`, `PSP/SAVEDATA`, and on Android battery saves beside ROMs too) on a
//! background thread, and copies missing saves safely without ever overwriting existing saves
//! or modifying originals.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use pocket_ui::android_save_import::{self, AndroidGame, AndroidSaveTarget};
use pocket_ui::android_save_mirror as mirror;
use pocket_ui::card_save_import::{self, ImportReport, ShelfGame};

use super::{App, UserEvent};

/// The row's name in Settings › Games.
pub(crate) const SETTINGS_NAME: &str = "Import saves";
/// The row's footer line in Settings › Games.
pub(crate) const SETTINGS_LINE: &str = "Copy saves from a separate saves folder next to your games. Originals stay untouched.";

/// Minimum interval between automatic background scans while browsing Settings › Games.
const SCAN_COOLDOWN: Duration = Duration::from_secs(10);

#[derive(Default)]
pub(crate) struct CardSaveImportUi {
    scanning: Arc<AtomicBool>,
    running: Arc<AtomicBool>,
    found: Option<usize>,
    last_scan: Option<Instant>,
}

fn android_app_files() -> PathBuf {
    #[cfg(target_os = "android")]
    {
        pocket_ui::platform::android::data_dir()
    }
    #[cfg(not(target_os = "android"))]
    {
        std::env::var_os("POCKETUI_ANDROID_FILES")
            .map(PathBuf::from)
            .unwrap_or_default()
    }
}

fn android_storage_root() -> PathBuf {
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
    pub(crate) fn card_save_import_inputs(&self) -> (PathBuf, Option<PathBuf>, Vec<ShelfGame>) {
        let systems = self.library_ui.pending.as_deref().unwrap_or(&self.systems);
        let mut games = Vec::new();
        for sys in systems {
            for game in &sys.games {
                games.push(ShelfGame {
                    system: sys.own_id(&game.path).to_string(),
                    path: game.path.clone(),
                });
            }
        }
        let roms_root = pocket_ui::library::all_systems(&self.es_systems)
            .ok()
            .and_then(|cat| pocket_ui::library::roms_root(&cat))
            .unwrap_or_else(|| PathBuf::from("/storage/roms"));
        let card_root = pocket_ui::library::games_card_root();
        (roms_root, card_root, games)
    }

    pub(crate) fn android_save_import_inputs(&self) -> (AndroidSaveTarget, Vec<AndroidGame>) {
        let app_files = android_app_files();
        let storage_root = android_storage_root();
        let prefs = mirror::Prefs::load(&self.data_dir);
        let targets = mirror::storage_targets(&storage_root);
        let mirror_dir = if prefs.enabled {
            targets
                .iter()
                .find(|t| t.id == prefs.volume)
                .or_else(|| targets.first())
                .map(|t| t.mirror_dir.clone())
        } else {
            None
        };
        let mut scan_roots: Vec<PathBuf> = targets.iter().map(|t| t.root.clone()).collect();
        if let Ok(cat) = pocket_ui::library::all_systems(&self.es_systems) {
            if let Some(rr) = pocket_ui::library::roms_root(&cat) {
                if !scan_roots.contains(&rr) {
                    scan_roots.push(rr.clone());
                }
                if let Some(par) = rr.parent() {
                    let pb = par.to_path_buf();
                    if par != Path::new("/") && !scan_roots.contains(&pb) {
                        scan_roots.push(pb);
                    }
                }
            }
        }
        let (_, _, shelf_games) = self.card_save_import_inputs();
        let games = android_save_import::build_android_games(&self.data_dir, &app_files, &shelf_games);
        let target = AndroidSaveTarget {
            app_files,
            view_data: self.data_dir.clone(),
            mirror_dir,
            scan_roots,
        };
        (target, games)
    }

    /// Lightweight background scan when Settings › Games is shown so the row displays how many
    /// extra saves are ready to copy.
    pub(crate) fn card_save_import_refresh(&mut self) {
        if pocket_ui::background_io::paused() {
            return;
        }
        if self.card_save_import.running.load(Ordering::SeqCst) {
            return;
        }
        if self.card_save_import.last_scan.is_some_and(|t| t.elapsed() < SCAN_COOLDOWN) {
            return;
        }
        if self.card_save_import.scanning.swap(true, Ordering::SeqCst) {
            return;
        }
        let scanning = self.card_save_import.scanning.clone();
        let proxy = self.proxy.clone();
        if pocket_ui::device::android_profile() {
            let (target, games) = self.android_save_import_inputs();
            let spawned = std::thread::Builder::new().name("android-save-scan".into()).spawn(move || {
                let found = pocket_ui::background_io::job(|| {
                    android_save_import::scan_with_picked(&target, &games).to_copy.len()
                });
                scanning.store(false, Ordering::SeqCst);
                if let Some(n) = found {
                    let _ = proxy.send_event(UserEvent::CardSaveScan(n));
                }
            });
            if spawned.is_err() {
                self.card_save_import.scanning.store(false, Ordering::SeqCst);
            }
            return;
        }
        let (roms_root, card_root, games) = self.card_save_import_inputs();
        let spawned = std::thread::Builder::new().name("card-save-scan".into()).spawn(move || {
            let found = pocket_ui::background_io::job(|| {
                card_save_import::scan(&roms_root, card_root.as_deref(), &games).to_copy.len()
            });
            scanning.store(false, Ordering::SeqCst);
            if let Some(n) = found {
                let _ = proxy.send_event(UserEvent::CardSaveScan(n));
            }
        });
        if spawned.is_err() {
            self.card_save_import.scanning.store(false, Ordering::SeqCst);
        }
    }

    /// One-button import triggered by pressing A on Settings › Games › Import saves.
    pub(crate) fn run_card_save_import(&mut self) {
        if self.card_save_import.running.swap(true, Ordering::SeqCst) {
            return;
        }
        let running = self.card_save_import.running.clone();
        let proxy = self.proxy.clone();
        if pocket_ui::device::android_profile() {
            let (target, games) = self.android_save_import_inputs();
            let spawned = std::thread::Builder::new().name("android-save-import".into()).spawn(move || {
                let plan = android_save_import::scan_with_picked(&target, &games);
                let rep = android_save_import::apply_with_default_reader(&plan, &target, &games);
                let report = ImportReport {
                    copied: rep.copied,
                    already_present: rep.already_present + rep.mirror_priority_kept,
                    failed: rep.failed,
                };
                running.store(false, Ordering::SeqCst);
                let _ = proxy.send_event(UserEvent::CardSaveImport(report));
            });
            if spawned.is_err() {
                self.card_save_import.running.store(false, Ordering::SeqCst);
            }
            return;
        }
        let (roms_root, card_root, games) = self.card_save_import_inputs();
        let spawned = std::thread::Builder::new().name("card-save-import".into()).spawn(move || {
            let report = card_save_import::import_from_card(&roms_root, card_root.as_deref(), &games);
            running.store(false, Ordering::SeqCst);
            let _ = proxy.send_event(UserEvent::CardSaveImport(report));
        });
        if spawned.is_err() {
            self.card_save_import.running.store(false, Ordering::SeqCst);
        }
    }

    pub(crate) fn card_save_scan_done(&mut self, found: usize) {
        self.card_save_import.found = Some(found);
        self.card_save_import.last_scan = Some(Instant::now());
    }

    pub(crate) fn card_save_import_done(&mut self, report: ImportReport) {
        self.card_save_import.found = Some(0);
        self.card_save_import.last_scan = Some(Instant::now());
        if report.copied > 0 {
            self.cases_look_changed();
        }
        if report.failed > 0 {
            self.warn(report.message());
        } else {
            self.toast = Some((report.message(), Instant::now()));
            self.toast_over_page = true;
            self.request_redraw();
        }
    }

    /// Right-hand value on the Settings › Games › Import saves row.
    pub(crate) fn card_save_import_list_value(&self) -> String {
        if self.card_save_import.running.load(Ordering::SeqCst) {
            "Copying".to_string()
        } else if let Some(n) = self.card_save_import.found.filter(|&n| n > 0) {
            format!("{n} found")
        } else {
            String::new()
        }
    }
}
