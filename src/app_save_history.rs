//! Part of the pocket-ui binary: the App's side of `pocket_ui::save_history` and
//! `pocket_ui::save_history_page`. Opens from Older saves on the Details page, lists automatic older battery-save versions on a
//! background thread, and runs crash-safe restores serialized with Pocket Sync when enabled.

use std::path::{Path, PathBuf};

use pocket_ui::game_card::{CuratorRow, RowKind};
use pocket_ui::gfx::Canvas;
use pocket_ui::pad::Button;
use pocket_ui::palette::*;
use pocket_ui::save_history::{self, Entry, Limits, Reason};
use pocket_ui::save_history_page::{self as page, Action, FooterKind, SaveHistoryPage};
use pocket_ui::text::Face;
use pocket_ui::touch::Area;
use pocket_ui::type_scale;

use super::{App, Item, UserEvent, CANCEL, CONFIRM, NU_BTN_PAD, NU_PAD};

/// Restores of saves that were cut off, and who else writes saves meanwhile (Pocket Sync's lock).
pub(crate) struct PendingRestores {
    store: Option<std::sync::Arc<pocket_ui::pocket_sync::net::Store>>,
    cached: Option<std::sync::Arc<pocket_ui::pocket_sync::net::Store>>,
}

impl PendingRestores {
    /// Ok(true): one was finished or taken back. Err: one is still open, and its files are nobody's to read or write.
    /// `system`: what starts now, if something does. A PSP save that is still between two folders stops the PSP's games
    /// alone; Pocket Sync waits for it all the same.
    pub(crate) fn finish(self, system: Option<&str>) -> Result<bool, String> {
        let data = pocket_ui::moments::outside::data_dir();
        let swapped = pocket_ui::backup_saves::finish_swaps(&data)?;
        let slots = pocket_ui::backup_saves::psp::finish(&data, std::time::Duration::from_secs(2));
        let older = self.finish_older(slots.is_ok());
        match (older, slots) {
            (Err(why), _) => Err(why),
            (Ok(_), Err(why)) if system.is_none_or(|s| s == "psp") => Err(why),
            (Ok(done), Err(why)) => {
                eprintln!("backup: a PSP save waits: {why}");
                Ok(done)
            }
            (Ok(done), Ok(slot)) => Ok(done || slot || swapped),
        }
    }

    /// The restores of older saves (`save_history`). `rest_done`: nothing else keeps Pocket Sync from writing.
    fn finish_older(self, rest_done: bool) -> Result<bool, String> {
        let hroot = save_history::default_root();
        let sroot = save_history::default_save_root();
        let stdir = pocket_ui::slots::states_dir();
        let paths = match save_history::pending_restore_paths(&hroot) {
            Ok(Some(paths)) => paths,
            Ok(None) => {
                if let Some(store) = self.store.as_ref().or(self.cached.as_ref()) {
                    store.set_restore_blocked(!rest_done);
                }
                return Ok(false);
            }
            Err(e) => {
                if let Some(store) = self.store.as_ref().or(self.cached.as_ref()) {
                    store.set_restore_blocked(true);
                }
                return Err(e);
            }
        };
        let refs: Vec<&Path> = paths.iter().map(PathBuf::as_path).collect();
        let mut hold_targets: Vec<&Path> = vec![sroot.as_path(), stdir.as_path()];
        hold_targets.extend(refs.iter().copied());
        #[cfg(all(target_os = "linux", not(target_os = "emscripten")))]
        let hold = pocket_ui::sync::hold_for_restore(&hold_targets, true)?;
        let journal_pending = || save_history::pending_restore_paths(&hroot).map_or(true, |p| p.is_some());
        let outcome = if let Some(store) = &self.store {
            store.run_local_restore(
                &refs,
                || "open sync conflict on pending restore".to_string(),
                |e| e,
                journal_pending,
                |commit| save_history::recover_pending_restore_with_hook(&hroot, &sroot, &stdir, commit),
            )
        } else if let Some(store) = &self.cached {
            store.run_under_lock(journal_pending, || {
                save_history::recover_pending_restore(&hroot, &sroot, &stdir)
            })
        } else {
            save_history::recover_pending_restore(&hroot, &sroot, &stdir)
        };
        #[cfg(all(target_os = "linux", not(target_os = "emscripten")))]
        hold.finish(journal_pending());
        outcome
    }
}

impl App {
    /// Resolve a game's physical folder system ID (matching `app_launch::queue_launch` via `own_id`,
    /// so a Genesis game on a merged Mega Drive shelf uses `"genesis"` for saves and states).
    fn own_system_for_history(&self, shelf_system: &str, path: &Path) -> String {
        self.systems
            .iter()
            .find(|s| pocket_ui::region_pairs::same_shelf(&s.name, shelf_system))
            .map(|s| s.own_id(path).to_string())
            .unwrap_or_else(|| shelf_system.to_string())
    }

    /// Card row (and More-sheet entry) for automatic older battery saves.
    /// Shown for hosted `pocket-core` systems on Linux/Brick outside Kids Mode (even when empty).
    pub(crate) fn card_save_history_row(&self, system: &str, path: &Path) -> Option<CuratorRow> {
        if cfg!(target_os = "android") || self.kids_live() {
            return None;
        }
        let own = self.own_system_for_history(system, path);
        let patches = pocket_ui::softpatch::active_patches(&self.data_dir, path);
        page::target_for_game_patched(&own, "", path, &patches)?;
        Some(CuratorRow {
            kind: RowKind::OlderSaves,
            title: "Older saves".into(),
            line: "Restore an earlier in-game save".into(),
        })
    }

    pub(crate) fn save_history_over_card(&self) -> bool {
        self.running.is_none() && self.settings_page.is_none() && self.save_history_page.is_some()
    }

    pub(crate) fn save_history_mark(&self) -> Option<(usize, Option<usize>, bool, bool, usize, bool)> {
        let p = self.save_history_page.as_ref()?;
        Some((p.sel, p.confirm, p.loading, p.busy, p.entries.len(), p.message.is_some()))
    }

    /// Open the Older saves sheet for the currently open game card and load entries off the UI thread.
    pub(crate) fn open_save_history_for_card(&mut self) {
        let Some((system, name, path)) = self.card.as_ref().map(|o| (o.system.clone(), o.name.clone(), o.path.clone())) else {
            return;
        };
        let own = self.own_system_for_history(&system, &path);
        let patches = pocket_ui::softpatch::active_patches(&self.data_dir, &path);
        let Some(target) = page::target_for_game_patched(&own, &name, &path, &patches) else { return };
        let sram_path = target.sram_path.clone();
        self.save_history_page = Some(SaveHistoryPage::loading(target));
        let proxy = self.proxy.clone();
        std::thread::spawn(move || {
            let _ = save_history::drain_spools();
            let entries = save_history::list_entries(
                &save_history::default_root(),
                &save_history::default_save_root(),
                &sram_path,
            );
            let _ = proxy.send_event(UserEvent::SaveHistoryLoaded { sram_path, entries });
        });
    }

    pub(crate) fn save_history_loaded(&mut self, sram_path: PathBuf, entries: Vec<Entry>) {
        if let Some(p) = self.save_history_page.as_mut().filter(|p| p.target.sram_path == sram_path) {
            p.loaded(entries);
        }
    }

    /// Recover any pending interrupted restore journal, pausing overlapping Syncthing folders and
    /// serializing through Pocket Sync's `Store` lock whenever a store exists (and booking version
    /// vectors whenever Pocket Sync is enabled). Used at both startup and pre-launch.
    pub(crate) fn recover_pending_save_history(&mut self) -> Result<bool, String> {
        self.pending_restores().finish(None)
    }

    /// The same for a thread of its own (a start's preparation).
    pub(crate) fn pending_restores(&mut self) -> PendingRestores {
        PendingRestores { store: self.pocket_sync_store(), cached: self.pocket_sync_cached_store() }
    }

    pub(crate) fn save_history_input(&mut self, b: Button) {
        let Some(p) = self.save_history_page.as_mut() else { return };
        match p.press(b, CONFIRM, CANCEL) {
            Action::Nothing => {}
            Action::Close => self.save_history_page = None,
            Action::Restore { entry_id } => {
                let target = p.target.clone();
                let proxy = self.proxy.clone();
                let pockets = self.pocket_sync_store();
                let cached_pockets = self.pocket_sync_cached_store();
                // Mirror `app_launch`'s twin detection (case-folded on FAT32/exFAT, including exFAT
                // upcase collisions like `σ` vs `ς`): when another installed game in the same
                // system shares `<rom_stem>`, refuse restore with `SharedName` before touching any
                // save or state file so neither a twin's shared auto-state (ROCKNIX) nor a twin's
                // shared central battery save (dArkOS/Brick) can be clobbered.
                let same_stem = |p: &Path| p != target.rom_path && pocket_ui::frozen::stem_matches(p, &target.rom_path, true);
                let own_sys: &str = &target.system;
                let shown_games: Vec<PathBuf> = self
                    .systems
                    .iter()
                    .filter(|s| pocket_ui::region_pairs::same_shelf(&s.name, own_sys))
                    .flat_map(|s| s.games.iter().filter(move |g| s.own_id(&g.path) == own_sys))
                    .filter(|g| same_stem(&g.path))
                    .map(|g| g.path.clone())
                    .collect();
                let hidden_games: Vec<PathBuf> = self
                    .library
                    .hidden_games()
                    .filter(|p| same_stem(p))
                    .map(Path::to_path_buf)
                    .collect();
                let es_systems = self.es_systems.clone();
                std::thread::spawn(move || {
                    let history_root = save_history::default_root();
                    let save_root = save_history::default_save_root();
                    let states_dir = pocket_ui::slots::states_dir();
                    let now = save_history::now_secs();
                    let limits = Limits::default();
                    let has_twin = {
                        let system_dirs: Vec<PathBuf> = pocket_ui::library::read_sources(&es_systems)
                            .into_iter()
                            .filter(|(id, _)| id == &target.system)
                            .map(|(_, dir)| dir)
                            .collect();
                        let in_system = |p: &Path| system_dirs.is_empty() || system_dirs.iter().any(|d| p.starts_with(d));
                        let ci = save_history::path_may_be_case_insensitive(&states_dir)
                            || save_history::path_may_be_case_insensitive(&save_root)
                            || target.sram_path.parent().is_some_and(save_history::path_may_be_case_insensitive);
                        save_history::has_shared_stem_twin(
                            &target.rom_path,
                            shown_games.iter().map(PathBuf::as_path),
                            hidden_games.iter().map(PathBuf::as_path),
                            in_system,
                            ci,
                        )
                    };
                    if has_twin {
                        let _ = proxy.send_event(UserEvent::SaveHistoryRestored {
                            sram_path: target.sram_path,
                            rom_path: target.rom_path,
                            result: Err(page::restore_error_message(&save_history::RestoreError::SharedName)),
                            refreshed: None,
                        });
                        return;
                    }
                    let journal_pending = || save_history::pending_restore_paths(&history_root).map_or(true, |p| p.is_some());
                    let run_restore = || {
                        save_history::restore_battery(
                            &history_root,
                            &save_root,
                            &states_dir,
                            &target.system,
                            &target.rom_stem,
                            &target.sram_path,
                            target.rtc_path.as_deref(),
                            &entry_id,
                            now,
                            limits,
                        )
                    };
                    let pending_before = save_history::pending_restore_paths(&history_root);
                    let mut hold_targets: Vec<&Path> = vec![
                        save_root.as_path(),
                        states_dir.as_path(),
                        target.sram_path.as_path(),
                    ];
                    if let Some(rtc) = target.rtc_path.as_deref() {
                        hold_targets.push(rtc);
                    }
                    if let Ok(Some(pending)) = &pending_before {
                        hold_targets.extend(pending.iter().map(PathBuf::as_path));
                    }
                    let had_pending = !matches!(&pending_before, Ok(None));
                    #[cfg(all(target_os = "linux", not(target_os = "emscripten")))]
                    let hold = pocket_ui::sync::hold_for_restore(&hold_targets, had_pending);
                    #[cfg(not(all(target_os = "linux", not(target_os = "emscripten"))))]
                    let hold: Result<(), String> = Ok(());
                    let res = match hold {
                        Err(e) => Err(save_history::RestoreError::Io(e)),
                        Ok(hold) => {
                            // First recover any prior interrupted restore journal in its own Pocket Sync
                            // transaction so its version-vector booking commits even if the new restore fails.
                            let pre_recover: Result<(), save_history::RestoreError> = match pending_before {
                                Err(e) => Err(save_history::RestoreError::PartialCommit(e)),
                                Ok(None) => Ok(()),
                                Ok(Some(pending)) => {
                                    let pending_refs: Vec<&Path> = pending.iter().map(PathBuf::as_path).collect();
                                    let do_recover = || {
                                        save_history::recover_pending_restore(&history_root, &save_root, &states_dir)
                                            .map(|_| ())
                                            .map_err(save_history::RestoreError::PartialCommit)
                                    };
                                    if let Some(store) = &pockets {
                                        store.run_local_restore(
                                            &pending_refs,
                                            || save_history::RestoreError::OpenConflict,
                                            save_history::RestoreError::PartialCommit,
                                            journal_pending,
                                            |commit| {
                                                save_history::recover_pending_restore_with_hook(&history_root, &save_root, &states_dir, commit)
                                                    .map(|_| ())
                                                    .map_err(save_history::RestoreError::PartialCommit)
                                            },
                                        )
                                    } else if let Some(store) = &cached_pockets {
                                        store.run_under_lock(journal_pending, do_recover)
                                    } else {
                                        do_recover()
                                    }
                                }
                            };
                            let res = match pre_recover {
                                Err(e) => Err(e),
                                Ok(()) => {
                                    let mut sync_paths: Vec<&Path> = vec![target.sram_path.as_path()];
                                    if let Some(rtc) = target.rtc_path.as_deref() {
                                        sync_paths.push(rtc);
                                    }
                                    #[cfg(all(target_os = "linux", not(target_os = "emscripten")))]
                                    pocket_ui::sync::refresh_saves_ignore();
                                    if let Some(store) = &pockets {
                                        store.run_local_restore(
                                            &sync_paths,
                                            || save_history::RestoreError::OpenConflict,
                                            save_history::RestoreError::PartialCommit,
                                            journal_pending,
                                            |commit| {
                                                save_history::restore_battery_with_hook(
                                                    &history_root,
                                                    &save_root,
                                                    &states_dir,
                                                    &target.system,
                                                    &target.rom_stem,
                                                    &target.sram_path,
                                                    target.rtc_path.as_deref(),
                                                    &entry_id,
                                                    now,
                                                    limits,
                                                    commit,
                                                )
                                            },
                                        )
                                    } else if let Some(store) = &cached_pockets {
                                        store.run_under_lock(journal_pending, run_restore)
                                    } else {
                                        run_restore()
                                    }
                                }
                            };
                            #[cfg(all(target_os = "linux", not(target_os = "emscripten")))]
                            hold.finish(journal_pending());
                            res
                        }
                    };
                    let outcome: Result<String, String> = match res {
                        Ok(restored) => Ok(page::restored_message(restored.before_id.is_some())),
                        Err(e) => Err(page::restore_error_message(&e)),
                    };
                    let refreshed = if outcome.is_ok() {
                        Some(save_history::list_entries(&history_root, &save_root, &target.sram_path))
                    } else {
                        None
                    };
                    let _ = proxy.send_event(UserEvent::SaveHistoryRestored {
                        sram_path: target.sram_path,
                        rom_path: target.rom_path,
                        result: outcome,
                        refreshed,
                    });
                });
            }
        }
    }

    pub(crate) fn save_history_restored(
        &mut self,
        sram_path: PathBuf,
        rom_path: PathBuf,
        result: Result<String, String>,
        refreshed: Option<Vec<Entry>>,
    ) {
        let ok = result.is_ok();
        if let Some(p) = self.save_history_page.as_mut().filter(|p| p.target.sram_path == sram_path) {
            p.restored(result, refreshed);
        }
        if ok {
            // A restore parks the game's moments: who made the newest one may have changed (`h700_gba`).
            pocket_ui::h700_gba::preload();
            // Clear this game's frozen mark so any untouched twin-shared auto-state is skipped on
            // the next launch (booting the restored battery save), and refresh Continue/Sync.
            if let Some(r) = self.recents.list.iter_mut().find(|r| r.path == rom_path) {
                if r.frozen.take().is_some() {
                    self.recents.save();
                }
            }
            self.frozen_refresh();
            self.sync_after_game(&rom_path);
            self.pocket_sync_after_game();
        }
    }

    pub(crate) fn paint_save_history(&mut self, c: &mut Canvas) {
        let Some(p) = self.save_history_page.take() else { return };
        c.clear(pal().void);
        let pad = NU_PAD;
        let (left, right) = (pad + NU_BTN_PAD, c.w - pad - NU_BTN_PAD);
        self.status_pill(c);
        self.text.draw(c, Face::Title, 50, left, pad + 58, pal().chalk, "Older saves");
        let top = pocket_ui::kit::header_bottom(c.h) + 20;
        let mut y = top + 34 + type_scale::grow(37);
        let title = self.text.fit(Face::Title, 37, &p.target.game_name, right - left);
        self.text.draw(c, Face::Title, 37, left, y, pal().dust, &title);
        y += 28 + type_scale::grow(28);

        if p.loading || p.entries.is_empty() {
            let (head, body) = p.empty_copy();
            y += 40 + type_scale::grow(37);
            self.text.draw(c, Face::Title, 37, left, y, pal().text, head);
            y += 44 + type_scale::grow(28);
            let bottom = pocket_ui::kit::hint_bar_top(c.h) - 24;
            let _ = self.text.paragraph(c, Face::Body, 28, (left, y), right - left, type_scale::line(28, 10), bottom, pal().dust, body);
        } else {
            let rows = p.rows();
            let row_h = type_scale::row(76, 34);
            let footer_h = type_scale::line(26, 8) * 3 + 36;
            let list_bottom = pocket_ui::kit::hint_bar_top(c.h) - 16 - footer_h;
            let visible = (((list_bottom - y) / row_h) as usize).max(2);
            let first = super::window_start(p.sel, visible, rows.len());
            if rows.len() > visible {
                pocket_ui::kit::scrollbar(c, y, visible as i32 * row_h, first, visible, rows.len());
            }

            // Column positions measured from translated strings so DE and Large text never collide.
            let x0 = NU_PAD;
            let size_w = rows.iter().map(|r| self.text.width(Face::Body, 26, &r.size)).max().unwrap_or(0);
            let when_w = rows.iter().map(|r| self.text.width(Face::Body, 26, &r.when)).max().unwrap_or(0);
            let when_right = right - size_w - 28;
            let label_max = (when_right - when_w - 24 - left).max(120);

            for (idx, r) in rows.iter().enumerate().skip(first).take(visible) {
                let ry = y + (idx - first) as i32 * row_h;
                self.hits.row(Area::new(x0, ry, c.w - 2 * x0, row_h), idx);
                let base = ry + row_h / 2 + type_scale::base(11, 34);
                let selected = idx == p.sel;
                if selected {
                    pocket_ui::retro::select(c, x0, ry + 5, c.w - 2 * x0, row_h - 10, (row_h - 10) / 2, pal().select);
                }
                let (fg, dim) = if selected { (pal().ink, pal().ink) } else { (pal().text, pal().dust) };
                let label = self.text.fit(Face::Title, 34, r.label, label_max);
                self.text.draw(c, Face::Title, 34, left, base + 1, fg, &label);
                self.text.draw_right(c, Face::Body, 26, when_right, base, dim, &r.when);
                self.text.draw_right(c, Face::Body, 26, right, base, dim, &r.size);
            }
            self.hits.list(p.sel, rows.len(), 0.0, row_h as f32);

            let (kind, text) = p.footer();
            if !text.is_empty() {
                let fy = (y + rows.len().min(visible) as i32 * row_h + 32).min(list_bottom + 14) + type_scale::grow(26);
                let color = match kind {
                    FooterKind::Muted => pal().dust,
                    FooterKind::Confirm => pal().amber,
                    FooterKind::Success => pal().chalk,
                    FooterKind::Alert => pal().alert,
                };
                let bottom = pocket_ui::kit::hint_bar_top(c.h) - 16;
                let _ = self.text.paragraph(c, Face::Body, 26, (left, fy), right - left, type_scale::line(26, 8), bottom, color, &text);
            }
        }

        let hints = p.hints();
        self.nu_hints(c, &hints);
        self.save_history_page = Some(p);
    }

    /// `--snapshot save-history:<empty|list|confirm|more>`: visual snapshots of the Older saves sheet
    /// and the Game Card More sheet entry.
    pub(crate) fn save_history_snapshot(&mut self, state: &str) -> bool {
        let Some(what) = state.strip_prefix("save-history:") else { return false };
        let Some((s, g)) = self
            .systems
            .iter()
            .enumerate()
            .find(|(_, s)| pocket_ui::region_pairs::same_shelf(&s.name, "gba"))
            .and_then(|(i, s)| (!s.games.is_empty()).then_some((i, 0)))
        else {
            eprintln!("save-history:{what}: no gba game in the library");
            return true;
        };
        let (system, name, path) = (
            self.systems[s].name.clone(),
            self.systems[s].games[g].name.clone(),
            self.systems[s].games[g].path.clone(),
        );
        if what == "more" {
            self.cabinet.inline = true;
        }
        self.show_card(Item::Game(s, g), system.clone(), name.clone(), path.clone());
        if what == "more" {
            if let Some(open) = self.card.as_mut() {
                if !open.card.data.rows.iter().any(|r| r.kind == RowKind::OlderSaves) {
                    open.card.data.rows.push(CuratorRow {
                        kind: RowKind::OlderSaves,
                        title: "Older saves".into(),
                        line: "Restore an earlier in-game save".into(),
                    });
                }
                open.card.press(Button::Right);
                open.card.press(Button::East);
                open.card.press(Button::Up);
            }
            return true;
        }
        let target = page::target_for_game(&system, &name, &path).unwrap_or_else(|| page::Target {
            system: "gba".into(),
            game_name: name,
            rom_path: path.clone(),
            rom_stem: path.file_stem().and_then(|s| s.to_str()).unwrap_or("game").to_string(),
            sram_path: path.with_extension("srm"),
            rtc_path: Some(path.with_extension("rtc")),
        });
        let entries = if what == "empty" {
            Vec::new()
        } else {
            demo_entries(&target.rom_stem)
        };
        let mut p = SaveHistoryPage::ready(target, entries);
        if what == "confirm" && p.len() > 1 {
            p.press(Button::Down, CONFIRM, CANCEL);
            p.press(CONFIRM, CONFIRM, CANCEL);
        }
        self.save_history_page = Some(p);
        true
    }
}

fn demo_entries(stem: &str) -> Vec<Entry> {
    let orig = format!("{stem}.srm");
    vec![
        Entry {
            id: "1795854600-003".into(),
            ts: 1_795_854_600,
            reason: Reason::BeforeRestore,
            orig_name: orig.clone(),
            stored: "1795854600-003.srm".into(),
            rtc_name: None,
            rtc_stored: None,
            bytes: 128 * 1024,
            sha256: "3".repeat(64),
        },
        Entry {
            id: "1795851000-002".into(),
            ts: 1_795_851_000,
            reason: Reason::Periodic,
            orig_name: orig.clone(),
            stored: "1795851000-002.srm".into(),
            rtc_name: None,
            rtc_stored: None,
            bytes: 128 * 1024,
            sha256: "2".repeat(64),
        },
        Entry {
            id: "1795843800-001".into(),
            ts: 1_795_843_800,
            reason: Reason::BeforeOverwrite,
            orig_name: orig.clone(),
            stored: "1795843800-001.srm".into(),
            rtc_name: None,
            rtc_stored: None,
            bytes: 128 * 1024,
            sha256: "1".repeat(64),
        },
        Entry {
            id: "1795761000-000".into(),
            ts: 1_795_761_000,
            reason: Reason::BeforeOverwrite,
            orig_name: orig,
            stored: "1795761000-000.srm".into(),
            rtc_name: None,
            rtc_stored: None,
            bytes: 128 * 1024,
            sha256: "0".repeat(64),
        },
    ]
}
