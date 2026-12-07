//! Part of the pocket-ui binary: Settings → System → About's rows, "Report a problem" and "Open EmulationStation…",
//! and the sheet that says where the report went (`pocket_ui::report`). A on the row writes the zip on a thread of its
//! own (the Settings row only opens the page, the question of SELECT + START held writes at once); the sheet says "Writing the report…" until it is done, then the file's name, where it is, and what was left
//! out, or why it could not be written.

use std::sync::{Arc, Mutex};

use pocket_ui::gfx::Canvas;
use pocket_ui::pad::Button;
use pocket_ui::palette::*;
use pocket_ui::report::{self, Failure, GameName, Saved};
use pocket_ui::text::Face;
use pocket_ui::touch::Area;

use super::{app_rescue, App, SettingsPage, UserEvent, CANCEL, CONFIRM, NU_PAD, NU_PILL, NU_SMALL};

/// About's rows, in order.
const ROW_LIST: [&str; 2] = [report::ROW, "Open EmulationStation\u{2026}"];
/// Android's handheld view: the report as one text, through Android's share sheet or the clipboard, as the Mobile view sends
/// it (`report_phone`). Most Android players start in this view; until 0.8.3 it had no way to send a report at all.
const ANDROID_ROWS: [&str; 2] = ["Share the report", "Copy the report"];
/// EmulationStation is absent on the TrimUI Brick; its About page keeps the report row.
fn rows() -> &'static [&'static str] {
    // Android's handheld view: the report goes to Android's share sheet or clipboard (`android_report`), not a card's folder;
    // EmulationStation is ROCKNIX's.
    if pocket_ui::device::android_profile() {
        return &ANDROID_ROWS;
    }
    let brick = { #[cfg(feature = "brick")] { pocket_ui::device::brick() } #[cfg(not(feature = "brick"))] { false } };
    if brick { &ROW_LIST[..1] } else { &ROW_LIST }
}
/// Under "Open EmulationStation…" while it is selected.
const ES_HELP: &str = "ROCKNIX's own menu, after a warning. Restart the Pocket to come back.";

/// What the sheet over the About page shows.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Sheet {
    Writing,
    Saved(Saved),
    Failed(Failure),
    /// Android: what became of the shared or copied report (`report_phone::SHARED` and the others).
    Said(&'static str),
}

/// The About page's state: the selected row, the sheet, and where the thread leaves its result.
#[derive(Default)]
pub(crate) struct AboutUi {
    sel: usize,
    sheet: Option<Sheet>,
    done: Arc<Mutex<Option<Result<Saved, Failure>>>>,
    /// Android's result (`android_report`), with the run it belongs to: only the latest run's answer is shown.
    said: Arc<Mutex<Option<(u64, &'static str)>>>,
    run: u64,
    /// The Settings row B goes back to: About, or "Report a problem" when that row opened the page.
    back_to: Option<&'static str>,
}

fn back_row(back_to: Option<&str>) -> usize {
    super::settings_row(back_to.unwrap_or("About"))
}

impl App {
    /// The report is being written on its thread: the sheet says "Writing…" and its OK comes when it is done (the
    /// navigation explorer's `@busy`, so it judges a key on the page as it settles, not on the sheet changing by itself).
    pub(crate) fn about_report_writing(&self) -> bool {
        matches!(self.about.sheet, Some(Sheet::Writing))
    }

    /// The About page's selected row and whether its sheet is up (`App::feedback_view`).
    pub(crate) fn about_mark(&self) -> (usize, bool) {
        (self.about.sel, self.about.sheet.is_some())
    }

    /// From the Settings list: the first row, no sheet, no result of an earlier visit.
    pub(crate) fn open_about(&mut self) -> Option<SettingsPage> {
        self.about.sel = 0;
        self.about.sheet = None;
        self.about.back_to = None;
        self.about.done.lock().map(|mut d| d.take()).ok();
        // An answer from an earlier visit stays out.
        self.about.said.lock().map(|mut d| d.take()).ok();
        Some(SettingsPage::About)
    }

    /// The "Report a problem" row: About with that row selected, and B goes back to the row, not to About's. Nothing is
    /// written until A is pressed there: a file in the games share from a stray press (the monkey test's) is no help to anyone.
    pub(crate) fn open_report(&mut self) -> Option<SettingsPage> {
        let page = self.open_about();
        self.about.back_to = Some(report::ROW);
        page
    }

    /// Help & tools › Last restart: the code in words, in a notice (the row shows only while there is one).
    pub(crate) fn say_last_restart(&mut self) {
        if let Some(r) = pocket_ui::restart_code::shown(pocket_ui::recents::now_secs()) {
            self.warn(last_restart_text(&r));
        }
    }

    /// The row of the Settings list B returns to from About.
    fn about_back_row(&self) -> usize {
        back_row(self.about.back_to)
    }

    pub(crate) fn about_input(&mut self, b: Button) -> Option<SettingsPage> {
        if let Some(sheet) = &self.about.sheet {
            // A or B closes the result; while writing, B hides the sheet (the zip is still written).
            if b == CANCEL || (b == CONFIRM && *sheet != Sheet::Writing) {
                self.about.sheet = None;
            }
            return Some(SettingsPage::About);
        }
        match b {
            // No rows (Android): only B, back.
            b if rows().is_empty() && b != CANCEL => {}
            Button::Up => self.about.sel = (self.about.sel + rows().len() - 1) % rows().len(),
            Button::Down => self.about.sel = (self.about.sel + 1) % rows().len(),
            b if b == CONFIRM && pocket_ui::device::android_profile() => self.android_report(self.about.sel == 0),
            b if b == CONFIRM && self.about.sel == 0 => self.write_report(),
            // "Open EmulationStation…", behind the warning (`app_rescue`).
            b if b == CONFIRM => self.open_leave(pocket_ui::rescue::DialogKind::OpenEs),
            b if b == CANCEL => return Some(SettingsPage::List(self.about_back_row())),
            _ => {}
        }
        Some(SettingsPage::About)
    }

    /// Writes the report on a thread; the result comes back through `done` and a redraw.
    pub(crate) fn write_report(&mut self) {
        // The library's names, for taking them out of the logs: a copy, made once per press.
        let mut games: Vec<GameName> = self.systems.iter().flat_map(|s| s.games.iter().map(|g| GameName { system: s.name.clone(), name: g.name.clone(), path: g.path.clone() })).collect();
        games.extend(self.recents.list.iter().map(|r| GameName { system: r.system.clone(), name: r.name.clone(), path: r.path.clone() }));
        let src = report::Sources::system(&self.data_dir, std::path::Path::new(super::host_bin()));
        let (done, proxy) = (self.about.done.clone(), self.proxy.clone());
        self.about.sheet = Some(Sheet::Writing);
        let spawned = std::thread::Builder::new().name("report".into()).spawn(move || {
            pocket_ui::web::lower_priority();
            let now = pocket_ui::recents::now_secs();
            let result = report::write(&src, &games, now, &report::Stamp::at(now as i64));
            match &result {
                Ok(s) => println!("report: wrote {} ({} bytes)", s.path.display(), s.bytes),
                Err(e) => println!("report: not written: {e:?}"),
            }
            if let Ok(mut d) = done.lock() {
                *d = Some(result);
            }
            let _ = proxy.send_event(UserEvent::SettingsValues);
        });
        if let Err(e) = spawned {
            self.about.sheet = Some(Sheet::Failed(Failure::Other(e.to_string())));
        }
    }

    /// Android's handheld view: the report as the Mobile view builds it (`report_phone::build`: the device, the systems, the end
    /// of the log, names taken out), handed to Android's share sheet (`share`) or clipboard on a thread of its own.
    pub(crate) fn android_report(&mut self, share: bool) {
        use pocket_ui::report_phone as phone;
        let mut games: Vec<GameName> = self.systems.iter().flat_map(|s| s.games.iter().map(|g| GameName { system: s.name.clone(), name: g.name.clone(), path: g.path.clone() })).collect();
        games.extend(self.recents.list.iter().map(|r| GameName { system: r.system.clone(), name: r.name.clone(), path: r.path.clone() }));
        let systems: Vec<phone::SystemLine> = self.systems.iter().filter(|s| !s.games.is_empty())
            .map(|s| phone::SystemLine { system: s.name.clone(), games: s.games.len(), core: String::new() }).collect();
        let settings = vec![
            ("Look".to_string(), format!("{:?}", self.theme)),
            ("Language".to_string(), pocket_ui::i18n::current().name().to_string()),
            ("View".to_string(), "Handheld".to_string()),
        ];
        self.about.run += 1;
        let (said, proxy, run) = (self.about.said.clone(), self.proxy.clone(), self.about.run);
        self.about.sheet = Some(Sheet::Writing);
        let spawned = std::thread::Builder::new().name("report".into()).spawn(move || {
            let facts = phone::Facts { device: bridge("deviceReport", &[]), settings, systems, downloads: Vec::new(), downloads_unknown: true, log: bridge("recentLog", &[]) };
            let text = phone::build(&facts, &games);
            let title = pocket_ui::i18n::tr("Share the report");
            let outcome = bridge(if share { "shareReport" } else { "copyReport" }, &[&text, &title]);
            println!("report: {} bytes, {}: {outcome}", text.len(), if share { "share" } else { "copy" });
            if let Ok(mut d) = said.lock() {
                *d = Some((run, match (outcome.as_str(), share) {
                    ("ok", true) => phone::SHARED,
                    ("ok", false) => phone::COPIED,
                    (_, true) => phone::NO_SHARE,
                    (_, false) => phone::NO_COPY,
                }));
            }
            let _ = proxy.send_event(UserEvent::SettingsValues);
        });
        if spawned.is_err() {
            self.about.sheet = Some(Sheet::Said(phone::FAILED));
        }
    }

    /// The rows under the About page's facts, from `y`, the explanation of the selected one, the hints, and the sheet.
    pub(crate) fn paint_about_rows(&mut self, c: &mut Canvas, y: i32, row: i32, font: u32) {
        // A result that came in since the last frame.
        if let Some((run, said)) = self.about.said.lock().ok().and_then(|mut d| d.take()) {
            if run == self.about.run {
                self.about.sheet = Some(Sheet::Said(said));
            }
        }
        if let Some(result) = self.about.done.lock().ok().and_then(|mut d| d.take()) {
            self.about.sheet = Some(match result {
                Ok(s) => Sheet::Saved(s),
                Err(f) => Sheet::Failed(f),
            });
        }
        let (pad, right) = (NU_PAD, c.w - NU_PAD);
        for (i, label) in rows().iter().enumerate() {
            let ry = y + i as i32 * row;
            app_rescue::paint_row(c, &mut self.text, (pad, ry, right - pad, row), font, label, i == self.about.sel);
            self.hits.row(Area::new(pad, ry, right - pad, row), i);
        }
        self.hits.list(self.about.sel, rows().len(), 0.0, row as f32);
        // What the selected row does: the Settings family's footer, beside the hint pill and above it where it needs more
        // lines (`kit::footer`); the handheld stands in the room left above that.
        let hints: &[(&str, &str)] = if rows().is_empty() { &[("B", "Back")] } else { &[("A", "Choose"), ("B", "Back")] };
        let help = if rows().is_empty() { "" } else if pocket_ui::device::android_profile() { pocket_ui::report_phone::ABOUT } else if self.about.sel == 0 { report::ROW_HELP }
            else if { #[cfg(feature = "brick")] { pocket_ui::darkos::host() } #[cfg(not(feature = "brick"))] { false } } { pocket_ui::rescue::BACK_ROW_HELP } else { ES_HELP };
        // As many lines as the room under the two rows leaves (the last cut with "…"), at most three.
        let rows_end = y + rows().len() as i32 * row;
        let step = pocket_ui::type_scale::line(NU_SMALL, 10);
        let lines = (((pocket_ui::kit::footer_baseline(c.h) - rows_end - 8) / step) + 1).clamp(1, 3) as usize;
        let foot = pocket_ui::kit::footer(c, &mut self.text, &mut self.hits, hints, help, lines, pal().quiet);
        // The handheld in the room left above the footer (`ui_art::this_device`; on an Android device we have no picture of,
        // pocket-ui's mark): twice its pixels where that fits, once where only that does, none on a page with no room left.
        let art = pocket_ui::ui_art::this_device().or_else(|| pocket_ui::device::android_profile().then_some(pocket_ui::ui_art::Art::Logo));
        let below = y + rows().len() as i32 * row + 12;
        let free = foot - 8 - below;
        if let Some((art, k)) = art.and_then(|art| [2, 1].into_iter().find(|k| pocket_ui::ui_art::size(art, *k).1 <= free).map(|k| (art, k))) {
            let (aw, ah) = pocket_ui::ui_art::size(art, k);
            pocket_ui::ui_art::paint(c, art, (c.w - aw) / 2, below + (free - ah) / 2, k);
        }
        if let Some(sheet) = self.about.sheet.clone() {
            self.paint_report_sheet(c, &sheet);
        }
    }

    /// The sheet over the dimmed page, in the manner of the dialog before EmulationStation (`app_rescue::paint_dialog`).
    fn paint_report_sheet(&mut self, c: &mut Canvas, sheet: &Sheet) {
        self.hits.clear();
        c.shade_rect(0, 0, c.w, c.h, pal().void, 215);
        pocket_ui::text::boxes::covered();
        let compact = (740..900).contains(&c.h) && c.w * 3 == c.h * 4;
        let screen_h = c.h;
        let scale = |px| if compact { px * screen_h / 960 } else { px };
        let w = if compact { c.w * 13 / 16 } else { 980 };
        let (row, font) = (pocket_ui::type_scale::row(scale(66), 36), 36u32);
        let x = (c.w - w) / 2;
        let inset = scale(48);
        let inner = w - 2 * inset;
        let (title, paragraphs): (&str, Vec<(String, u32)>) = match sheet {
            Sheet::Writing => (report::WRITING, vec![]),
            Sheet::Saved(s) => (report::SAVED_TITLE, vec![(s.name.clone(), pal().chalk), (s.where_text().into(), pal().text), (report::ATTACH.into(), pal().text), (report::LEFT_OUT.into(), pal().quiet)]),
            Sheet::Failed(f) => (report::FAILED_TITLE, vec![(f.message(), pal().text)]),
            Sheet::Said(said) => (report::ROW, vec![(pocket_ui::i18n::tr(said), pal().text), (pocket_ui::i18n::tr(pocket_ui::report_phone::LEFT_OUT), pal().quiet)]),
        };
        let gap = scale(14);
        let fixed = inset + scale(58) + scale(26) + scale(16) + row + scale(36);
        let max_h = if compact {
            pocket_ui::kit::hint_bar_top(c.h) - 2 * scale(NU_PAD)
        } else {
            c.h - NU_PILL - 2 * NU_PAD - 24
        };
        // Fit all the saved-report paragraphs together, including the description of what is left out.
        let small = if compact {
            [NU_SMALL, 28, 26, 24, 22].into_iter().find(|&px| {
                let step = pocket_ui::type_scale::line(px, scale(12));
                paragraphs.iter().map(|(p, _)| {
                    self.text.wrap_prose(Face::Body, px, p, inner).len() as i32 * step + gap
                }).sum::<i32>() <= max_h - fixed
            }).unwrap_or(22)
        } else {
            NU_SMALL
        };
        let line_h = pocket_ui::type_scale::line(small, scale(12));
        let mut left_h = max_h - fixed;
        let mut wrapped: Vec<(Vec<String>, u32)> = Vec::new();
        for (p, colour) in &paragraphs {
            let fit = ((left_h - gap) / line_h).max(0) as usize;
            if fit == 0 {
                break;
            }
            let lines = self.text.wrap_prose_at_most(Face::Body, small, p, inner, fit);
            left_h -= lines.len() as i32 * line_h + gap;
            wrapped.push((lines, *colour));
        }
        let body_h: i32 = wrapped.iter().map(|(l, _)| l.len() as i32 * line_h + gap).sum();
        let h = fixed + body_h;
        let bottom = if compact { pocket_ui::kit::hint_bar_top(c.h) } else { c.h - NU_PILL - NU_PAD };
        let y = ((bottom - h) / 2).max(scale(NU_PAD));
        c.rect(x, y, w, h, pal().void);
        c.frame(x, y, w, h, 1, if pal().t > 0 { pal().pick(VOID, 0xd6d0c4) } else { pal().pill });
        let left = x + inset;
        let mut ty = y + inset + scale(46);
        let title = self.text.fit(Face::Title, 50, title, inner);
        self.text.draw(c, Face::Title, 50, left, ty, pal().chalk, &title);
        ty += scale(26);
        for (lines, colour) in &wrapped {
            for line in lines {
                ty += line_h;
                self.text.draw(c, Face::Body, small, left, ty, *colour, line);
            }
            ty += gap;
        }
        ty += scale(16);
        let hints: &[(&str, &str)] = if *sheet == Sheet::Writing {
            &[("B", "Hide")]
        } else {
            app_rescue::paint_row(c, &mut self.text, (left, ty, inner, row), font, "OK", true);
            self.hits.row(Area::new(left, ty, inner, row), 0);
            self.hits.list(0, 1, 0.0, row as f32);
            &[("A", "OK"), ("B", "Back")]
        };
        // The page's own hints go: only the sheet's are left to read and to touch.
        c.rect(0, pocket_ui::kit::hint_bar_top(c.h) - 12, c.w, c.h - pocket_ui::kit::hint_bar_top(c.h) + 12, pal().void);
        self.nu_hints(c, hints);
    }

    /// `--snapshot report[:writing|:saved|:saved-card|:saved-flash|:full|:readonly|:es]`: Settings → System → About with "Report a problem"
    /// selected (`es`: Open EmulationStation… selected), and the sheet while writing, after it was saved, or with the
    /// card full or read-only. Nothing is written.
    pub(crate) fn report_snapshot(&mut self, state: &str) -> bool {
        let Some(rest) = state.strip_prefix("report") else { return false };
        if !(rest.is_empty() || rest.starts_with(':')) {
            return false;
        }
        self.settings_page = Some(SettingsPage::About);
        self.about = AboutUi::default();
        let name = report::file_name(&report::Stamp { year: 2026, month: 10, day: 26, hour: 16, min: 5, sec: 7 });
        self.about.sheet = match rest.trim_start_matches(':') {
            "writing" => Some(Sheet::Writing),
            "saved" | "saved-card" | "saved-flash" => Some(Sheet::Saved(Saved { path: std::path::Path::new(report::DEFAULT_DIR).join(&name), name, bytes: 180_000,
                on_card: rest == ":saved-card", on_flash: rest == ":saved-flash" })),
            "full" => Some(Sheet::Failed(Failure::Full)),
            "readonly" => Some(Sheet::Failed(Failure::ReadOnly)),
            "es" => {
                self.about.sel = 1;
                None
            }
            _ => None,
        };
        true
    }
}

/// "Last restart D140AK: the device shut down unexpectedly on 2026-12-06 (version 0.9.0). …": the notice of the row.
pub(crate) fn last_restart_text(r: &pocket_ui::restart_code::Restart) -> String {
    format!(
        "Last restart {}: {} on {} (version {}). Share this code when you report a problem or ask in chat.",
        r.code(),
        r.cause.words(),
        &pocket_ui::crash::timestamp(r.at)[..10],
        r.version
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn b_goes_back_to_the_row_that_opened_the_page() {
        let (about, report_row) = (back_row(None), back_row(Some(report::ROW)));
        assert!(matches!(super::super::SETTINGS[about].1, super::super::Opens::About));
        assert!(matches!(super::super::SETTINGS[report_row].1, super::super::Opens::Report), "Report a problem, not About");
        assert_ne!(about, report_row);
    }
}

/// An Activity method's answer on Android (`PocketBase`: deviceReport, recentLog, shareReport, copyReport; `HandheldActivity`:
/// restartView for `app_rescue`); elsewhere (the
/// Linux build in Android's profile, tests) there is none.
pub(crate) fn bridge(name: &str, args: &[&str]) -> String {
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

#[cfg(test)]
mod android_report_tests {
    /// Android's handheld view is where most Android players start; until 0.8.3 its Report a problem row was hidden and the
    /// page had no rows, so a player there could send no report at all (the welcome page even pointed to it). The row is
    /// shown now and its page shares or copies the report as the Mobile view does; the rescue's Report goes the same way.
    #[test]
    fn android_s_handheld_view_can_send_a_report() {
        assert!(!pocket_ui::device::ANDROID_HIDES.contains(&"report"), "Settings › Help & tools › Report a problem is shown on Android");
        assert_eq!(super::ANDROID_ROWS, ["Share the report", "Copy the report"]);
        let src = include_str!("app_report.rs");
        let rows = &src[src.find("fn rows()").unwrap()..];
        assert!(rows[..rows.find("\n}\n").unwrap()].contains("return &ANDROID_ROWS;"), "the page's rows on Android");
        assert!(src.contains("b if b == CONFIRM && pocket_ui::device::android_profile() => self.android_report(self.about.sel == 0),"));
        for call in ["\"shareReport\"", "\"copyReport\"", "\"deviceReport\"", "\"recentLog\""] {
            assert!(src.contains(call), "the Activity's {call}");
        }
        let rescue = include_str!("app_rescue.rs");
        assert!(rescue.contains("if pocket_ui::device::android_profile() { self.android_report(true) } else { self.write_report() }"), "SELECT + START's Report on Android");
        // The Activity behind the handheld view has them (HandheldActivity extends PocketBase).
        let java = include_str!("../android/java/xyz/pocketui/app/PocketActivity.java");
        for m in ["public String shareReport(", "public String copyReport(", "public String recentLog(", "public String deviceReport("] {
            assert!(java.contains(m), "PocketBase has {m}");
        }
    }
}
