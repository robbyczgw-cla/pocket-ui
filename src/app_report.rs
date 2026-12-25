//! Part of the pocket-ui binary: Settings → System → About's rows, "Report a problem" and "Open EmulationStation…",
//! and the sheet that says where the report went (`pocket_ui::report`). A on the row writes the zip on a thread of its
//! own (the Settings row only opens the page, the question of SELECT + START held writes at once); the sheet says "Writing the report…" until it is done, then the file's name, where it is, and what was left
//! out, or why it could not be written. Y on the saved report ("Download on phone", Wi-Fi handhelds outside Android) offers
//! that zip to a phone on the same Wi-Fi through a QR code for two minutes (`pocket_ui::report_share`); B ends it at once.

use std::sync::{Arc, Mutex};

use pocket_ui::gfx::Canvas;
use pocket_ui::pad::Button;
use pocket_ui::palette::*;
use pocket_ui::report::{self, Failure, GameName, Saved};
use pocket_ui::report_share::{self as share, Share};
use pocket_ui::text::Face;
use pocket_ui::touch::Area;

use super::{app_rescue, App, SettingsPage, UserEvent, CANCEL, CONFIRM, NU_PAD, NU_PILL, NU_SMALL};

/// About's rows, in order.
const ROW_LIST: [&str; 2] = [report::ROW, "Open EmulationStation\u{2026}"];
/// Android's handheld view: the report as one text, through Android's share sheet or the clipboard, as the Mobile view sends
/// it (`report_phone`). Most Android players start in this view; until 0.8.3 it had no way to send a report at all.
const ANDROID_ROWS: [&str; 2] = ["Share the report", "Copy the report"];
/// EmulationStation is absent on the TrimUI Brick, on BaseOS and on PaperPlaneOS; their About page keeps the report row.
fn rows() -> &'static [&'static str] {
    // Android's handheld view: the report goes to Android's share sheet or clipboard (`android_report`), not a card's folder;
    // EmulationStation is ROCKNIX's.
    if pocket_ui::device::android_profile() {
        return &ANDROID_ROWS;
    }
    rows_for(pocket_ui::card_host::here_or_brick())
}

/// The About page's rows: the report alone where there is no EmulationStation to open.
fn rows_for(no_es: bool) -> &'static [&'static str] {
    if no_es { &ROW_LIST[..1] } else { &ROW_LIST }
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
    /// "Download on phone": the QR code of the saved report's one-time address (`report_share`).
    Phone(Saved),
}

/// The About page's state: the selected row, the sheet, and where the thread leaves its result.
#[derive(Default)]
pub(crate) struct AboutUi {
    sel: usize,
    sheet: Option<Sheet>,
    done: Arc<Mutex<Option<Result<(Saved, Vec<u8>), Failure>>>>,
    /// The saved zip's bytes, kept while its sheet is up: "Download on phone" offers exactly them and reads no file.
    zip: Option<Arc<[u8]>>,
    /// The download server while the QR code shows; dropping it stops it.
    share: Option<Share>,
    /// Why it could not start (no Wi-Fi, the socket refused).
    share_error: Option<share::StartError>,
    /// Snapshots: a made-up address, status and seconds left, no server.
    phone_demo: Option<(String, share::Status, u64)>,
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
        self.stop_phone_share();
        self.about.zip = None;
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
        if let Some(sheet) = self.about.sheet.clone() {
            match sheet {
                // B ends the download at once and goes back to the saved report; Y makes a new code once it closed.
                Sheet::Phone(saved) => {
                    if b == CANCEL {
                        self.stop_phone_share();
                        self.about.sheet = Some(Sheet::Saved(saved));
                    } else if b == Button::West && self.phone_closed() {
                        self.start_phone_share(saved);
                    }
                    return Some(SettingsPage::About);
                }
                Sheet::Saved(saved) if b == Button::West && self.phone_offered() => {
                    self.start_phone_share(saved);
                    return Some(SettingsPage::About);
                }
                _ => {}
            }
            // A or B closes the result; while writing, B hides the sheet (the zip is still written).
            if b == CANCEL || (b == CONFIRM && sheet != Sheet::Writing) {
                self.about.sheet = None;
                self.about.zip = None;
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
            let result = report::write_kept(&src, &games, now, &report::Stamp::at(now as i64));
            match &result {
                Ok((s, _)) => println!("report: wrote {} ({} bytes)", s.path.display(), s.bytes),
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
            self.stop_phone_share();
            self.about.sheet = Some(match result {
                Ok((s, bytes)) => {
                    self.about.zip = Some(bytes.into());
                    Sheet::Saved(s)
                }
                Err(f) => {
                    self.about.zip = None;
                    Sheet::Failed(f)
                }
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
        let _ = pocket_ui::kit::footer(c, &mut self.text, &mut self.hits, hints, help, lines, pal().quiet);
        // Reserve the tallest help across all rows on the page so the device illustration above the footer
        // never jumps or changes scale as selection moves between rows.
        let pill_x = c.w - NU_PAD - pocket_ui::kit::pill_width(&mut self.text, (c.w, c.h), hints);
        let all_helps: Vec<&str> = if rows().is_empty() {
            Vec::new()
        } else if pocket_ui::device::android_profile() {
            vec![pocket_ui::report_phone::ABOUT]
        } else {
            #[cfg(feature = "brick")]
            let second = if pocket_ui::darkos::host() { pocket_ui::rescue::BACK_ROW_HELP } else { ES_HELP };
            #[cfg(not(feature = "brick"))]
            let second = ES_HELP;
            vec![report::ROW_HELP, second]
        };
        let foot = pocket_ui::kit::footer_stable_top(&mut self.text, c.w, c.h, pill_x, lines, all_helps);
        // The handheld in the room left above the footer (`ui_art::this_device`; on an Android device we have no picture of,
        // pocket-ui's mark): twice its pixels where that fits, once where only that does, none on a page with no room left.
        let art = pocket_ui::ui_art::this_device().or_else(|| pocket_ui::device::android_profile().then_some(pocket_ui::ui_art::Art::Logo));
        let below = y + rows().len() as i32 * row + 12;
        let free = foot - 8 - below;
        if let Some((art, k)) = art.and_then(|art| [2, 1].into_iter().find(|k| pocket_ui::ui_art::size(art, *k).1 <= free).map(|k| (art, k))) {
            let (aw, ah) = pocket_ui::ui_art::size(art, k);
            pocket_ui::ui_art::paint(c, art, (c.w - aw) / 2, below + (free - ah) / 2, k);
        }
        match self.about.sheet.clone() {
            Some(Sheet::Phone(saved)) => self.paint_phone_sheet(c, &saved),
            Some(sheet) => self.paint_report_sheet(c, &sheet),
            None => {}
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
            Sheet::Phone(_) => return,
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
            if matches!(sheet, Sheet::Saved(_)) && self.phone_offered() {
                &[("A", "OK"), ("Y", share::TITLE), ("B", "Back")]
            } else {
                &[("A", "OK"), ("B", "Back")]
            }
        };
        // The page's own hints go: only the sheet's are left to read and to touch.
        c.rect(0, pocket_ui::kit::hint_bar_top(c.h) - 12, c.w, c.h - pocket_ui::kit::hint_bar_top(c.h) + 12, pal().void);
        self.nu_hints(c, hints);
    }

    /// Y on the saved report offers "Download on phone": a handheld with Wi-Fi, outside Android (which shares the report
    /// its own way), with the zip's bytes still kept.
    fn phone_offered(&self) -> bool {
        pocket_ui::phone_upload_page::offered() && (self.about.zip.is_some() || self.about.phone_demo.is_some())
    }

    /// The download's status (made up in a snapshot); None when it could not start.
    fn phone_status(&self) -> Option<(share::Status, u64)> {
        match (&self.about.phone_demo, &self.about.share) {
            (Some((_, st, left)), _) => Some((st.clone(), *left)),
            (None, Some(s)) => Some((s.status(), s.left().as_secs_f32().ceil() as u64)),
            _ => None,
        }
    }

    /// Nothing listens any more (closed by itself, or it could not start): Y makes a new code.
    fn phone_closed(&self) -> bool {
        self.phone_status().is_none_or(|(st, _)| st.closed.is_some())
    }

    /// Starts the download of the saved zip on the Wi-Fi with a new code; an earlier one stops first.
    fn start_phone_share(&mut self, saved: Saved) {
        self.stop_phone_share();
        self.about.phone_demo = None;
        let Some(zip) = self.about.zip.clone() else { return };
        let proxy = self.proxy.clone();
        let notify: Arc<dyn Fn() + Send + Sync> = Arc::new(move || {
            let _ = proxy.send_event(UserEvent::SettingsValues);
        });
        // From memory, never waits (`wifi::ip`).
        match Share::on_wifi(pocket_ui::wifi::ip().as_deref(), &saved.name, zip, notify) {
            Ok(s) => {
                println!("report: offered on the Wi-Fi for {} s", share::LIFETIME.as_secs());
                self.about.share = Some(s);
            }
            Err(e) => {
                println!("report: no download on the Wi-Fi: {e:?}");
                self.about.share_error = Some(e);
            }
        }
        self.about.sheet = Some(Sheet::Phone(saved));
    }

    /// Ends the download now (B, the page left, a new report): the socket closes and the code is gone.
    fn stop_phone_share(&mut self) {
        if let Some(mut s) = self.about.share.take() {
            s.stop();
            println!("report: download on the Wi-Fi ended");
        }
        self.about.share_error = None;
    }

    /// The About page is no longer shown (`UserEvent::SettingsValues` while another page is): a download still offered
    /// stops at once, the code with it.
    /// Stops a download that may no longer run ([`share_may_run`]): called after every button (`App::press`, HOME
    /// included), at the start of every frame and on the countdown's tick, so leaving the page ends it at once, by any way.
    pub(crate) fn guard_report_share(&mut self) {
        if self.about.share.is_none() || share_may_run(self.settings_page, self.about.sheet.as_ref()) {
            return;
        }
        self.stop_phone_share();
        if self.settings_page != Some(SettingsPage::About) {
            self.about.sheet = None;
            self.about.zip = None;
        }
    }

    /// The QR code page over the About page: the code and the address on the left and right, what the phone did and
    /// the time left, and the trusted Wi-Fi line at the bottom; without Wi-Fi, what to do instead.
    fn paint_phone_sheet(&mut self, c: &mut Canvas, saved: &Saved) {
        let px = |design: u32| pocket_ui::type_scale::px(design) as i32;
        self.hits.clear();
        c.rect(0, 0, c.w, c.h, pal().void);
        pocket_ui::text::boxes::covered();
        let width = c.w - 2 * MARGIN;
        let title = self.text.fit(Face::Title, 67, share::TITLE, width);
        self.text.draw(c, Face::Title, 67, MARGIN, 140, pal().chalk, &title);
        let bottom = pocket_ui::kit::hint_bar_top(c.h) - 20;
        let status = self.phone_status();
        let url = match (&self.about.phone_demo, &self.about.share) {
            (Some((url, _, _)), _) => Some(url.clone()),
            (None, Some(s)) => Some(s.url()),
            _ => None,
        };
        let (Some((st, left)), Some(url)) = (status, url) else {
            // It could not start: without Wi-Fi, the same empty view as Send from your phone's.
            let err = self.about.share_error.clone().unwrap_or(share::StartError::NoWifi);
            let head = match err {
                share::StartError::NoWifi | share::StartError::Gone | share::StartError::NotLan => err.message(),
                share::StartError::BadName | share::StartError::Socket(_) => share::FAILED,
            };
            let (line, art) = (share::NO_WIFI_HOW, (head != share::FAILED).then_some(pocket_ui::ui_art::Art::Offline));
            pocket_ui::kit::empty_state(c, &mut self.text, art, (MARGIN, width.min(900)), 170, 330, bottom, head, line);
            self.nu_hints(c, &[("Y", "Try again"), ("B", "Back")]);
            return;
        };
        // What to do, on up to two lines under the title.
        let l28 = px(28) + 8;
        let sub = self.text.wrap_prose_at_most(Face::Body, 28, share::SCAN, width, 2);
        for (i, l) in sub.iter().enumerate() {
            self.text.draw(c, Face::Body, 28, MARGIN, 192 + i as i32 * l28, pal().dust, l);
        }
        let top = 192 + (sub.len().max(1) as i32 - 1) * l28 + 36;
        // The trusted Wi-Fi line at the bottom, every line of it; the code as large as the room between.
        let l24 = px(24) + 8;
        let help = self.text.wrap_prose(Face::Body, 24, share::TRUSTED, width);
        let help_top = bottom - help.len() as i32 * l24;
        for (i, l) in help.iter().enumerate() {
            self.text.draw(c, Face::Body, 24, MARGIN, help_top + px(24) + i as i32 * l24, pal().chalk, l);
        }
        let q = (help_top - top - 24).min(c.w * 42 / 100).min(620);
        let closed = st.closed;
        if closed.is_none() {
            pocket_ui::kit::qr(c, MARGIN, top, q, &url, 4, true);
        } else {
            // No code that leads nowhere: an empty frame where it was.
            pocket_ui::retro::pill(c, MARGIN, top, q, q, 12, pal().keycap);
            pocket_ui::retro::pill(c, MARGIN + 4, top + 4, q - 8, q - 8, 10, pal().void);
        }
        let x = MARGIN + q + 56;
        let w = c.w - MARGIN - x;
        let limit = help_top - 12;
        let (head, line): (&str, String) = match closed {
            Some(share::Closed::Done) => (share::DOWNLOADED, share::DOWNLOADED_HOW.to_string()),
            Some(share::Closed::Slept) => (share::SLEPT, share::EXPIRED_HOW.to_string()),
            Some(share::Closed::Guessing) => (share::GUESSING, share::EXPIRED_HOW.to_string()),
            Some(share::Closed::Expired | share::Closed::Stopped) => (share::EXPIRED, share::EXPIRED_HOW.to_string()),
            None if st.sending => (share::SENDING, closes_in(left)),
            None if st.downloads > 0 => (share::DOWNLOADED, share::DOWNLOADED_HOW.to_string()),
            None => (share::WAITING, closes_in(left)),
        };
        let head = self.text.fit(Face::Title, 37, head, w);
        let mut y = top + px(37);
        self.text.draw(c, Face::Title, 37, x, y, pal().chalk, &head);
        y += 18;
        for l in self.text.wrap_prose_at_most(Face::Body, 24, &line, w, 3) {
            if y + l24 > limit {
                break;
            }
            y += l24;
            self.text.draw(c, Face::Body, 24, x, y, pal().dust, &l);
        }
        // The file's name, then the address to type where the room is left (smaller rather than cut).
        if closed.is_none() && y + 2 * l24 + 16 <= limit {
            y += 16 + l24;
            let name = self.text.fit(Face::Body, 24, &saved.name, w);
            self.text.draw(c, Face::Body, 24, x, y, pal().chalk, &name);
            if let Some((size, lines)) = [24, 21, 18].into_iter().find_map(|size| {
                let lines = url_lines(&mut self.text, size, &url, w);
                let step = px(size) + 8;
                (y + 16 + step * (lines.len() as i32 + 1) <= limit && lines.len() <= 4).then_some((size, lines))
            }) {
                let step = px(size) + 8;
                y += 16 + step;
                let label = self.text.fit(Face::Body, size, "Or type this address:", w);
                self.text.draw(c, Face::Body, size, x, y, pal().dust, &label);
                // The code in it is a secret for two minutes: on the screen as it is, in every record of what was painted
                // only as stars (`Text::draw_private`).
                let masked = masked_address(&url);
                let mut at = 0;
                for l in lines {
                    y += step;
                    let logged = masked.get(at..at + l.len()).unwrap_or("");
                    self.text.draw_private(c, Face::Body, size, x, y, pal().chalk, &l, logged);
                    at += l.len();
                }
            }
        }
        let hints: &[(&str, &str)] = if closed.is_some() { &[("Y", "New code"), ("B", "Back")] } else { &[("B", "Back")] };
        self.nu_hints(c, hints);
    }

    /// `--snapshot report[:writing|:saved|:saved-card|:saved-flash|:full|:readonly|:es|:phone|:phone-sending|:phone-done|:phone-expired|:phone-offline]`:
    /// Settings → System → About with "Report a problem" selected (`es`: Open EmulationStation… selected), and the sheet
    /// while writing, after it was saved, with the card full or read-only, or its "Download on phone" page with a
    /// made-up address. Nothing is written and nothing listens.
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
            "saved" | "saved-card" | "saved-flash" => {
                // The bytes "Download on phone" would offer: none here, only its hint shows.
                self.about.zip = Some(Arc::from(Vec::new()));
                Some(Sheet::Saved(Saved { path: std::path::Path::new(report::DEFAULT_DIR).join(&name), name, bytes: 180_000,
                    on_card: rest == ":saved-card", on_flash: rest == ":saved-flash" }))
            }
            "full" => Some(Sheet::Failed(Failure::Full)),
            "readonly" => Some(Sheet::Failed(Failure::ReadOnly)),
            "es" => {
                self.about.sel = 1;
                None
            }
            // Y on the saved report: the QR code waiting, sending, downloaded, expired, or without Wi-Fi.
            phone if phone.starts_with("phone") => {
                let saved = Saved { path: std::path::Path::new(report::DEFAULT_DIR).join(&name), name: name.clone(), bytes: 180_000, on_card: false, on_flash: false };
                let st = |downloads, sending, closed| share::Status { downloads, sending, closed };
                let url = format!("http://203.0.113.9:41234/k7m2qx9pa4hdw6tzc3nbrvl5ey/{name}");
                self.about.phone_demo = match phone {
                    "phone" => Some((url, st(0, false, None), 107)),
                    "phone-sending" => Some((url, st(0, true, None), 96)),
                    "phone-done" => Some((url, st(1, false, Some(share::Closed::Done)), 0)),
                    "phone-expired" => Some((url, st(0, false, Some(share::Closed::Expired)), 0)),
                    _ => {
                        self.about.share_error = Some(share::StartError::NoWifi);
                        None
                    }
                };
                Some(Sheet::Phone(saved))
            }
            _ => None,
        };
        true
    }
}

/// A download may run only while the About page shows its QR code: any other page (HOME, B out of Settings, another
/// page opened over it) or another sheet ends it.
pub(crate) fn share_may_run(page: Option<SettingsPage>, sheet: Option<&Sheet>) -> bool {
    page == Some(SettingsPage::About) && matches!(sheet, Some(Sheet::Phone(_)))
}

/// The address as it is shown (without `http://`), with its one-time code replaced by `*`: as long, so a line of the
/// shown address is the same stretch of this one.
fn masked_address(url: &str) -> String {
    let shown = url.strip_prefix("http://").unwrap_or(url);
    let Some(start) = shown.find('/').map(|i| i + 1) else { return shown.to_string() };
    let end = shown[start..].find('/').map_or(shown.len(), |i| start + i);
    shown.char_indices().map(|(i, ch)| if (start..end).contains(&i) { '*' } else { ch }).collect()
}

/// "Closes in 107 seconds": the time the code has left.
fn closes_in(secs: u64) -> String {
    if secs == 1 { "Closes in 1 second".to_string() } else { format!("Closes in {secs} seconds") }
}

/// The address in lines of at most `w` pixels, broken after a `/` where one fits, else where the line is full: it has no
/// spaces to wrap at, and a cut address can't be typed.
fn url_lines(text: &mut pocket_ui::text::Text, size: u32, url: &str, w: i32) -> Vec<String> {
    let shown = url.strip_prefix("http://").unwrap_or(url);
    let mut lines = Vec::new();
    let mut rest = shown;
    while !rest.is_empty() {
        let chars: Vec<(usize, char)> = rest.char_indices().collect();
        // The longest start of `rest` that fits.
        let mut fit = chars.len();
        while fit > 1 && text.width(Face::Body, size, &rest[..chars.get(fit).map_or(rest.len(), |c| c.0)]) > w {
            fit -= 1;
        }
        let end = chars.get(fit).map_or(rest.len(), |c| c.0);
        // Back to just after a slash, when that keeps at least half the line.
        let cut = if end < rest.len() { rest[..end].rfind('/').map(|i| i + 1).filter(|i| *i * 2 >= end).unwrap_or(end) } else { end };
        lines.push(rest[..cut].to_string());
        rest = &rest[cut..];
    }
    lines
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

    /// BaseOS on the H700 (and the Brick): no EmulationStation, so About offers the report alone; ROCKNIX keeps its row.
    #[test]
    fn about_offers_emulationstation_only_where_there_is_one() {
        assert_eq!(rows_for(true), [report::ROW]);
        assert!(rows_for(false).iter().any(|r| r.contains("EmulationStation")));
    }

    #[cfg(all(feature = "brick", target_os = "linux"))]
    #[test]
    fn rows_per_host() {
        crate::hosts::check_hosts(|h| {
            let menu = matches!(h, "darkos" | "linux");
            assert_eq!(rows()[0], report::ROW);
            assert_eq!(rows().iter().any(|r| r.contains("EmulationStation")), menu);
        });
    }

    #[test]
    fn the_download_runs_only_while_the_about_page_shows_its_code() {
        let saved = Saved { path: "/x/r.zip".into(), name: "r.zip".into(), bytes: 1, on_card: false, on_flash: false };
        let phone = Sheet::Phone(saved.clone());
        assert!(share_may_run(Some(SettingsPage::About), Some(&phone)));
        // HOME (no Settings page), B out to the list, another sheet, no sheet: it stops.
        assert!(!share_may_run(None, Some(&phone)), "HOME");
        assert!(!share_may_run(Some(SettingsPage::List(0)), Some(&phone)), "back in the list");
        assert!(!share_may_run(Some(SettingsPage::About), Some(&Sheet::Saved(saved))), "back on the saved report");
        assert!(!share_may_run(Some(SettingsPage::About), None));
    }

    #[test]
    fn the_address_is_recorded_with_its_code_masked_and_line_for_line() {
        let url = "http://203.0.113.9:41234/k7m2qx9pa4hdw6tzc3nbrvl5ey/report-2026-10-26-160507.zip";
        let masked = masked_address(url);
        assert_eq!(masked, format!("203.0.113.9:41234/{}/report-2026-10-26-160507.zip", "*".repeat(26)));
        assert_eq!(masked.len(), url.len() - "http://".len(), "the same stretch for each shown line");
        assert!(!masked.contains("k7m2"));
    }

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
        let java = include_str!("../android/java/xyz/pocketui/app/PocketBase.java");
        for m in ["public String shareReport(", "public String copyReport(", "public String recentLog(", "public String deviceReport("] {
            assert!(java.contains(m), "PocketBase has {m}");
        }
    }
}
