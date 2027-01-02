//! Part of the pocket-ui binary: Settings › Help & tools › Organize multi-disc games.
//! Runs the non-destructive multi-disc scan and atomic `.m3u` writer on a background thread,
//! shows a clear preview before writing anything, and triggers a library rescan once playlists are created.

use std::sync::atomic::{AtomicU64, Ordering};

use pocket_ui::gfx::Canvas;
use pocket_ui::multidisc::{self, DiscGroup, ScanPlan};
use pocket_ui::multidisc_page::{Action, Event, MultiDiscPage, Phase};
use pocket_ui::pad::Button;
use pocket_ui::palette::*;
use pocket_ui::text::Face;
use pocket_ui::touch::Area;

use super::{App, SettingsPage, UserEvent, CANCEL, CONFIRM, NU_BTN_PAD, NU_PAD, NU_SMALL};

/// The row name in Settings › Help & tools.
pub(crate) const SETTINGS_NAME: &str = pocket_ui::multidisc_page::ROW_NAME;
/// The description under the Settings row.
pub(crate) const SETTINGS_LINE: &str = pocket_ui::multidisc_page::ROW_HELP;

/// "Title: reason" for the first `max` sets the scan left as they are, the reason in the interface's language.
fn held_lines(plan: &ScanPlan, max: usize) -> Vec<String> {
    plan.held_back.iter().take(max).map(|h| format!("{}: {}", h.title, pocket_ui::i18n::tr(h.reason.text()))).collect()
}

static RUN_GEN: AtomicU64 = AtomicU64::new(0);

#[derive(Default)]
pub(crate) struct MultiDiscUi {
    page: Option<MultiDiscPage>,
}

impl App {
    pub(crate) fn open_multidisc(&mut self) -> Option<SettingsPage> {
        #[cfg(all(target_os = "android", feature = "handheld"))]
        self.android_read_folders_again();
        self.multidisc.page = Some(MultiDiscPage::new());
        self.multidisc_start_scan();
        Some(SettingsPage::MultiDisc)
    }

    fn multidisc_start_scan(&mut self) {
        let gen = RUN_GEN.fetch_add(1, Ordering::Relaxed) + 1;
        let (proxy, es_systems, data_dir) = (self.proxy.clone(), self.es_systems.clone(), self.data_dir.clone());
        let spawned = std::thread::Builder::new().name("multidisc-scan".into()).spawn(move || {
            let result = multidisc::scan_catalog(&es_systems, &data_dir);
            let _ = proxy.send_event(UserEvent::MultiDisc(gen, Event::Scanned(result)));
        });
        if let Err(e) = spawned {
            if let Some(page) = self.multidisc.page.as_mut() {
                page.event(Event::Scanned(Err(e.to_string())));
            }
        }
    }

    fn multidisc_start_apply(&mut self, plan: ScanPlan) {
        let gen = RUN_GEN.fetch_add(1, Ordering::Relaxed) + 1;
        let (proxy, data_dir) = (self.proxy.clone(), self.data_dir.clone());
        let spawned = std::thread::Builder::new().name("multidisc-apply".into()).spawn(move || {
            let result = multidisc::apply_plan(&plan, &data_dir);
            println!(
                "multidisc: created {} playlists across {} systems ({} skipped, {} failed)",
                result.created,
                result.systems,
                result.skipped_existing,
                result.failed.len()
            );
            let _ = proxy.send_event(UserEvent::MultiDisc(gen, Event::Applied(result)));
        });
        if let Err(e) = spawned {
            if let Some(page) = self.multidisc.page.as_mut() {
                page.event(Event::Scanned(Err(e.to_string())));
            }
        }
    }

    pub(crate) fn multidisc_input(&mut self, b: Button) -> Option<SettingsPage> {
        let back = Some(SettingsPage::List(super::settings_row(SETTINGS_NAME)));
        let Some(page) = self.multidisc.page.as_mut() else { return back };
        match page.press(b, CONFIRM, CANCEL) {
            Action::Nothing => {}
            Action::Close => {
                self.multidisc.page = None;
                return back;
            }
            Action::Rescan => self.multidisc_start_scan(),
            Action::Apply(plan) => self.multidisc_start_apply(plan),
        }
        Some(SettingsPage::MultiDisc)
    }

    pub(crate) fn multidisc_event(&mut self, gen: u64, e: Event) {
        if gen != RUN_GEN.load(Ordering::Relaxed) {
            return;
        }
        let created = match &e {
            Event::Applied(res) => res.created,
            Event::Scanned(_) => 0,
        };
        if let Some(page) = self.multidisc.page.as_mut() {
            page.event(e);
        }
        if created > 0 {
            self.library_rescan("multi-disc");
        }
    }

    pub(crate) fn multidisc_animating(&self) -> bool {
        self.settings_page == Some(SettingsPage::MultiDisc)
            && self.multidisc.page.as_ref().is_some_and(MultiDiscPage::animating)
    }

    pub(crate) fn multidisc_mark(&self) -> Option<(u8, usize, usize)> {
        self.multidisc.page.as_ref().map(MultiDiscPage::mark)
    }

    /// `--snapshot multidisc[:empty|:readonly|:held|:done]`: renders the organizer with sample data.
    pub(crate) fn multidisc_snapshot(&mut self, state: &str) -> bool {
        let Some(rest) = state.strip_prefix("multidisc") else { return false };
        let mode = rest.trim_start_matches(':');
        if mode == "charging" {
            pocket_ui::status_corner::force_battery(pocket_ui::status_corner::Battery { percent: 29, charging: true });
        }
        let mut page = MultiDiscPage::new();
        match mode {
            "empty" => page.event(Event::Scanned(Ok(ScanPlan::default()))),
            "readonly" => page.event(Event::Scanned(Ok(ScanPlan {
                groups: Vec::new(),
                systems_affected: 0,
                existing_m3u_skipped: 0,
                read_only_folders: 2,
                read_only_candidates: 3,
                held_back: Vec::new(),
            }))),
            "done" => page.event(Event::Applied(multidisc::ApplyResult {
                created: 4,
                systems: 3,
                skipped_existing: 0,
                failed: Vec::new(),
            })),
            "held" => page.event(Event::Scanned(Ok(ScanPlan { held_back: multidisc::demo_held_back(), ..ScanPlan::default() }))),
            "heldlist" => page.event(Event::Scanned(Ok(ScanPlan { held_back: multidisc::demo_held_back(), ..multidisc::demo_plan() }))),
            _ => page.event(Event::Scanned(Ok(multidisc::demo_plan()))),
        }
        self.multidisc.page = Some(page);
        self.settings_page = Some(SettingsPage::MultiDisc);
        true
    }

    pub(crate) fn paint_multidisc(&mut self, c: &mut Canvas) {
        let Some(page) = self.multidisc.page.take() else { return };
        self.paint_multidisc_page(c, &page);
        self.multidisc.page = Some(page);
    }

    fn paint_multidisc_page(&mut self, c: &mut Canvas, page: &MultiDiscPage) {
        c.clear(pal().void);
        self.sheet_header_sizes(c, "Multi-disc games", &[50, 46, 42, 38, 34, 30]);
        let top = pocket_ui::kit::header_bottom(c.h) + 12;
        let bottom = pocket_ui::kit::hint_bar_top(c.h) - 16;
        let dots = ".".repeat(1 + (self.started.elapsed().as_millis() / 400 % 3) as usize);
        let left = NU_PAD + NU_BTN_PAD;
        let base = top + 60 + pocket_ui::type_scale::grow(37);

        match &page.phase {
            Phase::Scanning => {
                let head = format!("Looking for multi-disc games{dots}");
                pocket_ui::kit::empty_state(c, &mut self.text, None, (left, c.w - 2 * left), top + 8, base, bottom, &head, "");
                self.nu_hints(c, &[("B", "Back")]);
            }
            Phase::Applying { .. } => {
                let head = format!("Creating .m3u playlists{dots}");
                pocket_ui::kit::empty_state(c, &mut self.text, None, (left, c.w - 2 * left), top + 8, base, bottom, &head, "");
                self.nu_hints(c, &[("B", "Back")]);
            }
            Phase::Failed(err) => {
                pocket_ui::kit::empty_state(
                    c,
                    &mut self.text,
                    Some(pocket_ui::ui_art::Art::Search),
                    (left, c.w - 2 * left),
                    top + 8,
                    base,
                    bottom,
                    "Could not scan ROM folders",
                    err,
                );
                self.nu_hints(c, &[("B", "Back"), ("X", "Look again")]);
            }
            Phase::Done(res) => {
                let mut line = multidisc::created_summary(res.created, res.systems);
                if !res.failed.is_empty() {
                    line.push(' ');
                    line.push_str(&format!("{} could not be written.", res.failed.len()));
                }
                pocket_ui::kit::empty_state(
                    c,
                    &mut self.text,
                    None,
                    (left, c.w - 2 * left),
                    top + 8,
                    base,
                    bottom,
                    "Multi-disc games organized",
                    &line,
                );
                self.nu_hints(c, &[("A", "Done"), ("B", "Back")]);
            }
            Phase::Preview(plan) if plan.groups.is_empty() => {
                let held = held_lines(plan, 2);
                for l in &held {
                    self.text.keep_as_is(l);
                }
                let (head, line) = if plan.read_only_folders > 0 {
                    (
                        "Folders are read-only",
                        "Allow All files access in Android settings so pocket-ui can create .m3u playlists next to your discs.",
                    )
                } else if !held.is_empty() {
                    ("Some sets were left as they are", held[0].as_str())
                } else {
                    (
                        "All multi-disc games are organized",
                        "No loose multi-disc sets were found. Games with an existing .m3u playlist are already grouped.",
                    )
                };
                pocket_ui::kit::empty_state(
                    c,
                    &mut self.text,
                    Some(pocket_ui::ui_art::Art::Search),
                    (left, c.w - 2 * left),
                    top + 8,
                    base,
                    bottom,
                    head,
                    line,
                );
                self.nu_hints(c, &[("B", "Back"), ("X", "Look again")]);
            }
            Phase::Preview(plan) => {
                self.paint_multidisc_preview(c, page, plan, top, bottom);
            }
        }
    }

    fn paint_multidisc_preview(&mut self, c: &mut Canvas, page: &MultiDiscPage, plan: &ScanPlan, top: i32, bottom: i32) {
        let pad = NU_PAD;
        let right = c.w - pad;
        let left = pad + NU_BTN_PAD;
        let width = right - NU_BTN_PAD - left;

        // Summary banner above the preview list.
        let summary = multidisc::preview_summary(plan.groups.len(), plan.systems_affected);
        let summary_fit = self.text.fit(Face::Body, NU_SMALL, &summary, width);
        let summary_y = top + pocket_ui::type_scale::line(NU_SMALL, 4);
        self.text.draw(c, Face::Body, NU_SMALL, left, summary_y, pal().amber, &summary_fit);

        let list_top = summary_y + 20;
        let details_h = (c.h * 3 / 10).clamp(196, 260);
        let list_bottom = (bottom - details_h).max(list_top + 60);
        let row = pocket_ui::type_scale::row(58, 34);
        let font = 34u32;

        let total = plan.groups.len();
        let visible = (((list_bottom - list_top) / row) as usize).max(2);
        let first = super::window_start(page.sel, visible, total);
        if total > visible {
            let track = visible as i32 * row;
            pocket_ui::kit::scrollbar(c, list_top, track, first, visible, total);
        }

        for i in first..(first + visible).min(total) {
            let y = list_top + (i - first) as i32 * row;
            self.hits.row(Area::new(pad, y, right - pad, row), i);
            let base = y + row / 2 + pocket_ui::type_scale::mid(font);
            let selected = i == page.sel;
            if selected {
                pocket_ui::kit::selection(c, pad, y, right - pad, row);
            }
            let g = &plan.groups[i];
            self.text.keep_as_is(&g.title);
            let right_text = format!("{} · {} discs", g.system_name, g.discs.len());
            let right_w = self.text.width(Face::Body, font, &right_text) + 32;
            let name = self.text.fit(Face::Body, font, &g.title, (right - pad - 2 * NU_BTN_PAD - right_w).max(80));
            self.text.draw(c, Face::Body, font, left, base, if selected { pal().ink } else { pal().text }, &name);
            self.text.draw_right(
                c,
                Face::Body,
                font,
                right - NU_BTN_PAD,
                base,
                if selected { pal().ink } else { pal().dust },
                &right_text,
            );
        }
        self.hits.list(page.sel, total, 0.0, row as f32);

        if let Some(g) = page.selected() {
            self.paint_multidisc_details(c, g, plan, list_bottom + 10, bottom);
        }
        self.nu_hints(c, &[("B", "Back"), ("A", "Create .m3u"), ("X", "Look again")]);
    }

    fn paint_multidisc_details(&mut self, c: &mut Canvas, g: &DiscGroup, plan: &ScanPlan, y0: i32, bottom: i32) {
        let some_read_only = plan.read_only_folders > 0;
        let left = NU_PAD + NU_BTN_PAD;
        let width = c.w - NU_PAD - NU_BTN_PAD - left;
        c.rect(left, y0, width, 2, pal().spine);
        let step = pocket_ui::type_scale::line(NU_SMALL, 10);
        let mut y = y0 + step + 10;
        // Fitting and wrapping consult the translator too. Preserve file names
        // before measuring them as well as when drawing the resulting lines.
        self.text.keep_as_is(&g.playlist_name);
        let playlist_line = self.text.fit(Face::Title, 32, &g.playlist_name, width);
        self.text.keep_as_is(&playlist_line);
        self.text.draw(c, Face::Title, 32, left, y, pal().chalk, &playlist_line);
        y += step + 4;

        let discs_text = g.discs.join(", ");
        self.text.keep_as_is(&discs_text);
        let wrapped = self.text.wrap_prose(Face::Body, NU_SMALL, &discs_text, width);
        let disc_lines = if wrapped.len() <= 2 {
            wrapped
        } else {
            let tail = wrapped[1..].join(" ");
            self.text.keep_as_is(&tail);
            vec![wrapped[0].clone(), self.text.fit(Face::Body, NU_SMALL, &tail, width)]
        };
        for line in disc_lines {
            if y > bottom - step {
                break;
            }
            self.text.keep_as_is(&line);
            self.text.draw(c, Face::Body, NU_SMALL, left, y, pal().text, &line);
            y += step;
        }
        let held = plan.held_back.len();
        // Lines that fit under the discs (the loop below draws while `y` is above `bottom`), at most two.
        let room = (0..2).filter(|k| y + k * step <= bottom).count();
        let note = if held > 0 {
            // Sets the scan left alone are named with their reason, never dropped from view without a word.
            let count = if held == 1 { pocket_ui::i18n::tr("1 more set was left as it is.") } else { pocket_ui::i18n::tr(&format!("{held} more sets were left as they are.")) };
            let first = held_lines(plan, 1).remove(0);
            let full = format!("{count} {first}");
            // A whole sentence or none: where the reason doesn't fit, the count alone.
            if self.text.wrap_prose(Face::Body, NU_SMALL, &full, width).len() <= room { full } else { count }
        } else if some_read_only {
            "Your disc files stay where they are. Read-only folders were skipped.".to_string()
        } else {
            "Your disc files stay where they are. Existing .m3u playlists are untouched.".to_string()
        };
        if held > 0 {
            self.text.keep_as_is(&note);
        }
        for line in self.text.wrap_prose(Face::Body, NU_SMALL, &note, width).into_iter().take(room) {
            self.text.draw(c, Face::Body, NU_SMALL, left, y, pal().dust, &line);
            y += step;
        }
    }
}
