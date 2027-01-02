//! Part of the pocket-ui binary: Settings › System › Advanced › Import existing library
//! (`pocket_ui::migration` + `pocket_ui::android_save_import`).
//!
//! Runs the 100% read-only unified migration scan on a background thread on both Linux and
//! Android, shows what was discovered (games & covers ready in place, battery saves, favourites
//! & ratings, play log, BIOS files, existing `pocket-ui` card data, and untouched legacy save
//! states), and performs safe 1-button non-destructive import with progress and cancellation.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Instant;

use pocket_ui::android_save_import::{
    self, AndroidGame, AndroidMigrationPlan, AndroidSaveTarget, AndroidScanResult,
};
use pocket_ui::gfx::Canvas;
use pocket_ui::migration::{
    self, MigrationReport, MigrationSelection, MigrationSummary, ScanContext,
};
use pocket_ui::pad::Button;
use pocket_ui::palette::*;
use pocket_ui::text::Face;
use pocket_ui::touch::Area;

use super::{App, SettingsPage, UserEvent, CANCEL, CONFIRM, NU_BTN_PAD, NU_PAD, NU_SMALL};

pub(crate) const SETTINGS_NAME: &str = migration::SETTINGS_NAME;
pub(crate) const SETTINGS_LINE: &str = migration::SETTINGS_LINE;

#[derive(Debug)]
pub(crate) enum MigrationEvent {
    Scanned {
        turn: u64,
        summary: MigrationSummary,
        android_saves: Option<AndroidScanResult>,
    },
    Progress {
        turn: u64,
        done: usize,
        total: usize,
    },
    Done {
        turn: u64,
        report: MigrationReport,
    },
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) enum PageStep {
    #[default]
    Scanning,
    Ready,
    Importing { done: usize, total: usize },
    Done(String),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum MigrateRow {
    Saves,
    Favorites,
    PlayLog,
    Bios,
    Artwork,
    Settings,
    ImportNow,
}

#[derive(Default)]
pub(crate) struct MigrationUi {
    pub(crate) step: PageStep,
    pub(crate) summary: MigrationSummary,
    pub(crate) android_saves: Option<AndroidScanResult>,
    pub(crate) selection: MigrationSelection,
    pub(crate) sel: usize,
    turn: Arc<AtomicU64>,
    stop: Arc<AtomicBool>,
}

impl MigrationUi {
    pub(crate) fn rows(&self) -> Vec<MigrateRow> {
        if self.step != PageStep::Ready {
            return Vec::new();
        }
        let mut out = Vec::new();
        let save_count = self.total_saves_to_import();
        if save_count > 0 {
            out.push(MigrateRow::Saves);
        }
        if self.summary.has_favorites_or_details() {
            out.push(MigrateRow::Favorites);
        }
        if self.summary.played_games() > 0 {
            out.push(MigrateRow::PlayLog);
        }
        if !self.summary.bios_to_import.is_empty() {
            out.push(MigrateRow::Bios);
        }
        if let Some(card) = &self.summary.pocket_ui_card {
            if !card.artwork.is_empty() {
                out.push(MigrateRow::Artwork);
            }
            if !card.settings_files.is_empty() {
                out.push(MigrateRow::Settings);
            }
        }
        if !out.is_empty() {
            out.push(MigrateRow::ImportNow);
        }
        out
    }

    pub(crate) fn total_saves_to_import(&self) -> usize {
        if self.summary.android_save_mode || self.android_saves.is_some() {
            return self
                .android_saves
                .as_ref()
                .map_or(0, |a| a.to_copy.len());
        }
        self.summary.saves_to_import.to_copy.len()
            + self
                .summary
                .pocket_ui_card
                .as_ref()
                .map_or(0, |c| c.saves.len())
    }

    fn toggle_row(&mut self, row: MigrateRow) {
        match row {
            MigrateRow::Saves => self.selection.saves = !self.selection.saves,
            MigrateRow::Favorites => self.selection.favorites_and_ratings = !self.selection.favorites_and_ratings,
            MigrateRow::PlayLog => self.selection.pocket_ui_play_log = !self.selection.pocket_ui_play_log,
            MigrateRow::Bios => self.selection.bios = !self.selection.bios,
            MigrateRow::Artwork => self.selection.pocket_ui_artwork = !self.selection.pocket_ui_artwork,
            MigrateRow::Settings => self.selection.pocket_ui_settings = !self.selection.pocket_ui_settings,
            MigrateRow::ImportNow => {}
        }
    }

    fn row_label_and_value(&self, row: MigrateRow) -> (String, String) {
        let on_off = |b: bool| if b { "On" } else { "Off" }.to_string();
        match row {
            MigrateRow::Saves => {
                let n = self.total_saves_to_import();
                (format!("In-game saves ({n})"), on_off(self.selection.saves))
            }
            MigrateRow::Favorites => {
                let f = self.summary.favorites_to_add.len();
                let r = self.summary.ratings_to_add.len();
                let label = match (f, r) {
                    // Only what else is known of the games: hidden, a note, a status.
                    (0, 0) => "Favourites & ratings".to_string(),
                    (0, r) => format!("Ratings ({r})"),
                    (f, 0) => format!("Favourites ({f})"),
                    (f, r) => format!("Favourites ({f}) & ratings ({r})"),
                };
                (label, on_off(self.selection.favorites_and_ratings))
            }
            MigrateRow::PlayLog => (
                format!("Play history ({})", self.summary.played_games()),
                on_off(self.selection.pocket_ui_play_log),
            ),
            MigrateRow::Bios => (
                format!("Missing BIOS files ({})", self.summary.bios_to_import.len()),
                on_off(self.selection.bios),
            ),
            MigrateRow::Artwork => {
                let n = self
                    .summary
                    .pocket_ui_card
                    .as_ref()
                    .map_or(0, |c| c.artwork.len());
                (format!("Existing covers ({n})"), on_off(self.selection.pocket_ui_artwork))
            }
            MigrateRow::Settings => (
                "Existing pocket-ui settings".to_string(),
                on_off(self.selection.pocket_ui_settings),
            ),
            MigrateRow::ImportNow => (migration::IMPORT_BUTTON.to_string(), String::new()),
        }
    }
}

/// Starts the import's thread. Under the headless test driver a file `no-threads` in its folder stands for a system that has
/// none left.
fn spawn_import(work: impl FnOnce() + Send + 'static) -> std::io::Result<()> {
    if super::test_driver_dir().is_some_and(|dir| dir.join("no-threads").exists()) {
        return Err(std::io::ErrorKind::WouldBlock.into());
    }
    std::thread::Builder::new().name("migration-apply".into()).spawn(work).map(drop)
}

impl App {
    pub(crate) fn build_migration_context(&self) -> ScanContext {
        let (roms_root, card_root, games) = self.card_save_import_inputs();
        let bios_dir = pocket_ui::hostsys::bios_dir();
        let mut ctx = ScanContext::new(roms_root, card_root, self.data_dir.clone(), bios_dir, games);
        ctx.android_save_mode = pocket_ui::device::android_profile();
        ctx.gamelist_locations = pocket_ui::gamelist::Locations::device();
        ctx.existing_favorites = self.favorites.list.iter().map(|f| f.path.clone()).collect();
        ctx.existing_ratings = self
            .systems
            .iter()
            .flat_map(|s| s.games.iter())
            .filter_map(|g| {
                let r = self.library.get(&g.path).rating;
                (r > 0).then(|| (g.path.clone(), r))
            })
            .collect::<HashMap<PathBuf, u8>>();
        ctx.existing_recents = self
            .recents
            .list
            .iter()
            .map(|r| (r.path.clone(), r.last_played))
            .collect();
        // Also inspect any secondary mounted card/storage roots (including BaseOS's read-only
        // ROCKNIX slot-2 mount at `/run/pocket-rocknix-tf2` when present).
        if let Some(tf2) = pocket_ui::migration::rocknix_tf2_root() {
            if !ctx.extra_roots.contains(&tf2) {
                ctx.extra_roots.push(tf2);
            }
        }
        if std::env::var_os("POCKETUI_MOCK").is_none()
            || std::env::var_os("POCKETUI_CARD_IMPORT_SOURCES").is_some()
        {
            for root in pocket_ui::sd_import::candidates() {
                if !ctx.extra_roots.contains(&root) {
                    ctx.extra_roots.push(root);
                }
            }
        }
        ctx
    }

    pub(crate) fn start_first_start_migration_scan(&self) {
        let ctx = self.build_migration_context();
        let android = pocket_ui::device::android_profile();
        let android_inputs: Option<(AndroidSaveTarget, Vec<AndroidGame>)> =
            android.then(|| self.android_save_import_inputs());
        let proxy = self.proxy.clone();
        let _ = std::thread::Builder::new()
            .name("first-start-migrate-scan".into())
            .spawn(move || {
                let stop = AtomicBool::new(false);
                let summary = migration::scan(&ctx, &stop);
                let android = android_inputs.map(|(target, games)| {
                    let scan = android_save_import::scan_with_picked(&target, &games);
                    AndroidMigrationPlan { scan, target, games }
                });
                let _ = proxy.send_event(UserEvent::Setup(
                    pocket_ui::setup::SetupEvent::MigrationScanned { summary, android },
                ));
            });
    }

    pub(crate) fn open_migration_page(&mut self) -> Option<SettingsPage> {
        self.migration.stop.store(true, Ordering::SeqCst);
        let turn = self.migration.turn.fetch_add(1, Ordering::SeqCst) + 1;
        let stop = Arc::new(AtomicBool::new(false));
        self.migration.stop = stop.clone();
        self.migration.step = PageStep::Scanning;
        self.migration.sel = 0;
        self.migration.selection = MigrationSelection::default();
        self.migration.android_saves = None;

        let ctx = self.build_migration_context();
        let android = pocket_ui::device::android_profile();
        let android_inputs: Option<(AndroidSaveTarget, Vec<AndroidGame>)> =
            android.then(|| self.android_save_import_inputs());
        let proxy = self.proxy.clone();
        let _ = std::thread::Builder::new().name("migration-scan".into()).spawn(move || {
            let summary = migration::scan(&ctx, &stop);
            let android_saves = android_inputs
                .map(|(target, games)| android_save_import::scan_with_picked(&target, &games));
            let _ = proxy.send_event(UserEvent::Migration(MigrationEvent::Scanned {
                turn,
                summary,
                android_saves,
            }));
        });
        Some(SettingsPage::Migrate)
    }

    pub(crate) fn migration_event(&mut self, ev: MigrationEvent) {
        let cur = self.migration.turn.load(Ordering::SeqCst);
        match ev {
            MigrationEvent::Scanned { turn, summary, android_saves } if turn == cur => {
                self.migration.summary = summary;
                self.migration.android_saves = android_saves;
                self.migration.step = PageStep::Ready;
                let rows = self.migration.rows();
                self.migration.sel = rows.len().saturating_sub(1);
                self.request_redraw();
            }
            MigrationEvent::Progress { turn, done, total } if turn == cur => {
                self.migration.step = PageStep::Importing { done, total };
                self.request_redraw();
            }
            MigrationEvent::Done { turn, report } if turn == cur => {
                // Reload JSON-backed live state after non-destructive import.
                self.favorites = pocket_ui::favorites::Favorites::load(&self.data_dir);
                self.library = pocket_ui::library_meta::LibraryMeta::load(&self.data_dir);
                self.recents = pocket_ui::recents::Recents::load(&self.data_dir);
                self.recents.follow_library(&self.systems);
                if report.library_added > 0 {
                    // A game hidden on the other card leaves the lists here.
                    self.library_read_shown_again();
                    self.web_library_changed();
                }
                if report.changes_shelf() {
                    self.cases_look_changed();
                    self.cabinet.covers_changed();
                    self.curator.touch();
                    self.rebuild();
                }
                let line = report.summary_line();
                self.migration.step = PageStep::Done(line.clone());
                self.toast = Some((line, Instant::now()));
                self.toast_over_page = true;
                self.request_redraw();
            }
            _ => {}
        }
    }

    pub(crate) fn start_migration_apply(&mut self) {
        let turn = self.migration.turn.fetch_add(1, Ordering::SeqCst) + 1;
        let stop = Arc::new(AtomicBool::new(false));
        self.migration.stop = stop.clone();
        let mut summary = self.migration.summary.clone();
        let sel = self.migration.selection;
        let data_dir = self.data_dir.clone();
        let bios_dir = pocket_ui::hostsys::bios_dir();
        let android = pocket_ui::device::android_profile();
        if android {
            summary.android_save_mode = true;
        }
        let android_plan = self.migration.android_saves.clone();
        let android_inputs = android.then(|| self.android_save_import_inputs());
        let total = summary.selected_work_units(&sel)
            + if sel.saves {
                android_plan.as_ref().map_or(0, |a| a.to_copy.len())
            } else {
                0
            };
        self.migration.step = PageStep::Importing { done: 0, total };
        let proxy = self.proxy.clone();
        let started = spawn_import(move || {
            let mut report = migration::apply(
                &summary,
                &sel,
                &data_dir,
                &bios_dir,
                |done, tot| {
                    let _ = proxy.send_event(UserEvent::Migration(MigrationEvent::Progress {
                        turn,
                        done,
                        total: tot.max(total),
                    }));
                },
                &stop,
            );
            if sel.saves {
                if let (Some(plan), Some((target, games))) = (android_plan, android_inputs) {
                    android_save_import::import_into_report(&mut report, &plan, &target, &games, None, &stop);
                }
            }
            let _ = proxy.send_event(UserEvent::Migration(MigrationEvent::Done { turn, report }));
        });
        // Nobody would report back: the page is the player's again at once, with the reason.
        if let Err(e) = started {
            eprintln!("import: no thread for it: {e}");
            self.migration.step = PageStep::Ready;
            self.warn(pocket_ui::setup::IMPORT_NOT_STARTED);
        }
    }

    pub(crate) fn migration_input(&mut self, b: Button) -> Option<SettingsPage> {
        let back = Some(super::settings_back(SETTINGS_NAME));
        match self.migration.step {
            PageStep::Scanning | PageStep::Done(_) => {
                if b == CANCEL {
                    self.migration.stop.store(true, Ordering::SeqCst);
                    return back;
                }
            }
            PageStep::Importing { .. } => {
                if b == CANCEL {
                    self.migration.stop.store(true, Ordering::SeqCst);
                }
            }
            PageStep::Ready => {
                let rows = self.migration.rows();
                if b == CANCEL {
                    return back;
                }
                if !rows.is_empty() {
                    self.migration.sel = self.migration.sel.min(rows.len() - 1);
                    match b {
                        Button::Up => {
                            self.migration.sel = pocket_ui::wrap_step(self.migration.sel, rows.len(), true);
                        }
                        Button::Down => {
                            self.migration.sel = pocket_ui::wrap_step(self.migration.sel, rows.len(), false);
                        }
                        Button::Left | Button::Right => {
                            self.migration.toggle_row(rows[self.migration.sel]);
                        }
                        x if x == CONFIRM => {
                            let row = rows[self.migration.sel];
                            if row == MigrateRow::ImportNow {
                                self.start_migration_apply();
                            } else {
                                self.migration.toggle_row(row);
                            }
                        }
                        _ => {}
                    }
                }
            }
        }
        Some(SettingsPage::Migrate)
    }

    pub(crate) fn paint_migration_page(&mut self, c: &mut Canvas) {
        c.clear(pal().void);
        self.sheet_header(c, SETTINGS_NAME);
        let pad = NU_PAD;
        let left = pad + NU_BTN_PAD;
        let width = c.w - pad - NU_BTN_PAD - left;
        let mut y = pocket_ui::kit::header_bottom(c.h) + 20;
        let line_h = pocket_ui::type_scale::line(NU_SMALL, 10);

        for line in self.text.wrap_prose(Face::Body, NU_SMALL, migration::REASSURANCE, width).into_iter().take(2) {
            self.text.draw(c, Face::Body, NU_SMALL, left, y + 20, pal().dust, &line);
            y += line_h;
        }
        y += 8;

        match &self.migration.step {
            PageStep::Scanning => {
                self.text.draw(c, Face::Body, 32, left, y + 36, pal().chalk, "Scanning your folders…");
                self.nu_hints(c, &[("B", "Back")]);
            }
            PageStep::Importing { done, total } => {
                let msg = format!("Importing {done} of {total} items…");
                self.text.draw(c, Face::Title, 38, left, y + 36, pal().chalk, &msg);
                self.nu_hints(c, &[("B", "Stop")]);
            }
            PageStep::Done(msg) => {
                for line in self.text.wrap_prose(Face::Body, 30, msg, width).into_iter().take(4) {
                    self.text.draw(c, Face::Body, 30, left, y + 28, pal().chalk, &line);
                    y += pocket_ui::type_scale::line(30, 10);
                }
                self.nu_hints(c, &[("B", "Back")]);
            }
            PageStep::Ready => {
                let s = &self.migration.summary;
                let info = s.in_place_line();
                for line in self.text.wrap_prose(Face::Body, NU_SMALL, &info, width).into_iter().take(2) {
                    self.text.draw(c, Face::Body, NU_SMALL, left, y + 20, pal().text, &line);
                    y += line_h;
                }
                y += 10;

                let rows = self.migration.rows();
                let row_h = pocket_ui::type_scale::row(54, 30);
                let font = 30u32;
                let right = c.w - pad;
                if rows.is_empty() {
                    let msg = "Everything on this card is already ready in place.";
                    self.text.draw(c, Face::Body, 30, left, y + 28, pal().chalk, msg);
                    y += pocket_ui::type_scale::line(30, 12);
                } else {
                    for (i, r) in rows.iter().enumerate() {
                        let ry = y + i as i32 * row_h;
                        self.hits.row(Area::new(pad, ry, right - pad, row_h), i);
                        let selected = i == self.migration.sel;
                        if selected {
                            pocket_ui::kit::selection(c, pad, ry, right - pad, row_h);
                        }
                        let (name, value) = self.migration.row_label_and_value(*r);
                        let base = ry + row_h / 2 + pocket_ui::type_scale::mid(font);
                        let val_w = if value.is_empty() { 0 } else { self.text.width(Face::Body, font, &value) + 32 };
                        let fit = self.text.fit(Face::Body, font, &name, right - pad - 2 * NU_BTN_PAD - val_w);
                        self.text.draw(c, Face::Body, font, pad + NU_BTN_PAD, base, if selected { pal().ink } else { pal().text }, &fit);
                        if !value.is_empty() {
                            self.text.draw_right(c, Face::Body, font, right - NU_BTN_PAD, base, if selected { pal().ink } else { pal().dust }, &value);
                        }
                    }
                    self.hits.list(self.migration.sel, rows.len(), 0.0, row_h as f32);
                    y += rows.len() as i32 * row_h + 12;
                }

                if s.legacy_states.count > 0 {
                    let st_head = format!("{} old save states found, left untouched.", s.legacy_states.count);
                    let bottom = pocket_ui::kit::hint_bar_top(c.h) - 16;
                    if y + line_h <= bottom {
                        self.text.draw(c, Face::Body, NU_SMALL, left, y + 20, pal().dust, &st_head);
                        y += line_h;
                    }
                    for line in self.text.wrap_prose(Face::Body, NU_SMALL, migration::LEGACY_STATES_NOTE, width).into_iter().take(3) {
                        if y + line_h > bottom {
                            break;
                        }
                        self.text.draw(c, Face::Body, NU_SMALL, left, y + 20, pal().dust, &line);
                        y += line_h;
                    }
                }

                let mut hints = vec![("B", "Back")];
                if !rows.is_empty() {
                    hints.push(("A", "Select"));
                }
                self.nu_hints(c, &hints);
            }
        }
    }
}
