//! Part of the pocket-ui binary: the App's side of `pocket_ui::perf_fan`, `pocket_ui::perf_fan_page` and
//! `pocket_ui::fan_curve`. Settings > Performance & fan, the readout thread behind it, and the fan:
//! - Smooth fan on (the default): the curve's thread (`fan_curve::spawn`, started at the first sync) gets a
//!   `fan_curve::Plan` whenever the moment changes: Fan outside games on the shelf, Games: fan (or a pocket-core game's
//!   own choice, or a PortMaster port's from its card, `app_port_perf`) in every game, the kernel's while asleep or
//!   powering off. pocket-core games are told to write their
//!   choice for it (`fan_curve::REQUEST_ENV`) instead of changing the trips.
//! - Smooth fan off: the trip profiles of `perf_fan::FanKeeper`, applied while no game runs and the Pocket is awake,
//!   the system's profile for every game, for sleep and when pocket-ui ends.

use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use pocket_ui::control;
use pocket_ui::fan_curve::{self, Plan};
use pocket_ui::gfx::Canvas;
use pocket_ui::pad::Button;
use pocket_ui::palette::*;
use pocket_ui::perf_fan::{outside_fan, FanKeeper, Moment, Prefs, Readout};
use pocket_ui::perf_fan_page::{rows, Action, Event, PerfFanPage};
use pocket_ui::power::{Fan, Performance};
use pocket_ui::text::Face;
use pocket_ui::touch::Area;

use super::{App, SettingsPage, UserEvent, CANCEL, CONFIRM, host_bin, NU_BTN_PAD, NU_PAD, NU_SMALL};

/// How often the open page reads the sensors.
const READ_EVERY: Duration = Duration::from_secs(1);

/// The name in the Settings list, to come back to.
pub(crate) const SETTINGS_NAME: &str = "Performance & fan";

/// What the App keeps: the choices, the fan outside games, and the open page.
pub(crate) struct PerfFanUi {
    prefs: Prefs,
    keeper: FanKeeper,
    /// `pocket-core --restore-system` runs under way (`restore_system_then_fan`): until they end the fan stays the
    /// system's, so the shelf's profile is noted on top of the system's trips and not of a killed game's.
    settling: u32,
    page: Option<PerfFanPage>,
    /// False while the Pocket sleeps: the readout thread neither reads nor wakes the UI then.
    awake: Arc<AtomicBool>,
    /// Smooth fan's thread, from the first sync with it on.
    curve: Option<fan_curve::Handle>,
    /// Games started, so the curve tells a new game from the last (`Plan::game_id`).
    games: u64,
    launching: bool,
}

impl PerfFanUi {
    pub fn load(data_dir: &Path) -> PerfFanUi {
        let prefs = Prefs::load(data_dir);
        // What the PS2, GameCube, Wii and 3DS games without a choice of their own run with (`emu_settings`).
        pocket_ui::emu_settings::set_default_performance(prefs.games_performance);
        // Whether Quick settings get a Fan row and a working Performance row: found once, on a thread.
        pocket_ui::quick_profiles::spawn_probe(fan_curve::sysfs_root());
        PerfFanUi {
            prefs,
            keeper: FanKeeper::system(),
            settling: 0,
            page: None,
            awake: Arc::new(AtomicBool::new(true)),
            curve: None,
            games: 0,
            launching: false,
        }
    }

    /// Smooth fan's plan for now; its thread starts with the first (not in snapshots or on a desktop).
    fn curve_set(&mut self, plan: Plan) {
        if self.curve.is_none() && cfg!(target_os = "linux") && plan.on {
            self.curve = Some(fan_curve::spawn(fan_curve::Paths::system()));
        }
        if let Some(c) = &self.curve {
            c.set(plan);
        }
    }

    /// The kernel's fan again, and only then on: before the trip profiles of Smooth fan off take over, and at the end.
    fn curve_release(&mut self) {
        if let Some(c) = &self.curve {
            c.release_and_wait(Duration::from_secs(1));
        }
    }
}

impl App {
    pub(crate) fn open_perf_fan(&mut self) -> Option<SettingsPage> {
        let page = PerfFanPage::new(self.perf.prefs);
        let (alive, awake, proxy) = (page.alive.clone(), self.perf.awake.clone(), self.proxy.clone());
        // A handful of small sysfs files once a second, never on the UI thread, and not while the screen is dark.
        std::thread::spawn(move || {
            let (root, battery) = (fan_curve::sysfs_root(), pocket_ui::battery::dir());
            while alive.load(Ordering::Relaxed) {
                if awake.load(Ordering::Relaxed) {
                    let mut r = Readout::read(&root, &battery);
                    r.curve = fan_curve::Beat::now(Path::new(fan_curve::BEAT_FILE));
                    if proxy.send_event(UserEvent::PerfFan(Event::Readout(r))).is_err() {
                        return;
                    }
                }
                let until = Instant::now() + READ_EVERY;
                while alive.load(Ordering::Relaxed) && Instant::now() < until {
                    std::thread::sleep(Duration::from_millis(100));
                }
            }
        });
        self.perf.page = Some(page);
        Some(SettingsPage::PerfFan)
    }

    /// Whether a held Left/Right may step the page's selected row (`PerfFanPage::repeats_sideways`).
    pub(crate) fn perf_fan_repeats_sideways(&self) -> bool {
        self.perf.page.as_ref().is_some_and(|p| p.repeats_sideways())
    }

    pub(crate) fn perf_fan_input(&mut self, b: Button) -> Option<SettingsPage> {
        let back = Some(super::settings_back(SETTINGS_NAME));
        let Some(page) = self.perf.page.as_mut() else { return back };
        match page.press(b, CONFIRM, CANCEL) {
            Action::Nothing => {}
            Action::Close => {
                self.perf.page = None;
                return back;
            }
            Action::Save(prefs) => {
                if !prefs.save(&self.data_dir) {
                    pocket_ui::ui_sound::refuse();
                }
                // The fan outside games follows at once (`perf_fan_sync`); games read theirs when they start.
                self.perf_set_prefs(prefs);
                self.perf_fan_sync();
            }
        }
        Some(SettingsPage::PerfFan)
    }

    pub(crate) fn perf_fan_event(&mut self, e: Event) {
        match e {
            Event::Settled => {
                self.perf.settling = self.perf.settling.saturating_sub(1);
                self.perf_fan_sync();
            }
            e => {
                // The page was left another way than B: its thread stops with the next reading.
                if self.settings_page != Some(SettingsPage::PerfFan) {
                    if let Some(p) = self.perf.page.take() {
                        p.close();
                    }
                    return;
                }
                if let Some(p) = self.perf.page.as_mut() {
                    p.event(e);
                }
            }
        }
    }

    /// What pocket-ui is doing, for the fan outside games.
    fn perf_fan_moment(&self) -> Moment {
        Moment {
            in_game: self.running.is_some(),
            // A game playing on behind the dark screen (the power button's Screen off) keeps its fan.
            asleep: self.sleep.state() != pocket_ui::sleep::State::Awake && !self.sleep.dark_game(),
            settling: self.perf.settling > 0,
        }
    }

    /// Puts the fan where it should be now. Called from `about_to_wait`, so it follows games, sleep and the page; does
    /// nothing (a comparison) while nothing changed.
    pub(crate) fn perf_fan_sync(&mut self) {
        if self.perf.launching { return; }
        // A change in Quick settings' Performance or Fan row (`app_quick_profiles`) first.
        self.quick_profiles_sync();
        let moment = self.perf_fan_moment();
        self.perf.awake.store(!moment.asleep, Ordering::Relaxed);
        // No fan (the H700 handhelds): no curve thread, no trip profiles, no sysfs writes.
        if !pocket_ui::device::current().has_fan() {
            return;
        }
        let prefs = self.perf.prefs;
        if prefs.smooth_fan {
            // The trip profiles are not used with the curve (the first sync also undoes a crashed run's).
            self.perf.keeper.sync(Fan::Auto);
            let game = match &self.running {
                None => fan_curve::Game::None,
                Some(r) if r.hosted() => fan_curve::Game::Hosted,
                Some(_) => fan_curve::Game::Other,
            };
            // A port's own choice (`app_port_perf`) instead of Games: fan; without one, Games: fan as it is now (Quick
            // settings may have changed it while the port runs).
            let (game_fan, own) = match self.port_perf.fan {
                Some((fan, true)) => (fan, true),
                _ => (prefs.games_fan, false),
            };
            let plan = Plan {
                on: !moment.asleep,
                settling: moment.settling,
                fan: if moment.in_game { game_fan } else { prefs.outside_fan },
                game,
                game_id: self.perf.games,
                own: moment.in_game && own,
            };
            self.perf.curve_set(plan);
        } else {
            // The curve hands back before a trip profile notes "the system's" trips (a lock and a flag when it isn't on).
            self.perf.curve_release();
            self.perf.keeper.sync(outside_fan(prefs.outside_fan, moment));
        }
    }

    /// A game (or PC streaming) is about to start. Smooth fan: the game's request of the last pocket-core game goes,
    /// the curve goes on. Otherwise the system's fan profile goes back first, so the game, or pocket-core noting its
    /// originals, finds the system's trips.
    pub(crate) fn perf_fan_before_game(&mut self) {
        self.perf.games += 1;
        if !pocket_ui::device::current().has_fan() {
            return;
        }
        if self.perf.prefs.smooth_fan {
            let _ = std::fs::remove_file(fan_curve::GAME_REQUEST_FILE);
        } else {
            self.perf.curve_release();
            self.perf.keeper.sync(Fan::Auto);
        }
    }

    /// The launch worker owns the trip-profile transaction; the UI never waits for release/fsync.
    pub(crate) fn perf_fan_prepare_launch(&mut self) -> impl FnOnce(bool) -> FanKeeper + Send + 'static {
        self.perf.games += 1;
        self.perf.launching = true;
        let smooth = self.perf.prefs.smooth_fan;
        let curve = if smooth { None } else { self.perf.curve.take() };
        let mut keeper = std::mem::replace(&mut self.perf.keeper, FanKeeper::system());
        move |apply| {
            if apply && pocket_ui::device::current().has_fan() {
                if smooth {
                    // An old game's request is only a transient hint on tmpfs, never a saved preference.
                    std::fs::remove_file(fan_curve::GAME_REQUEST_FILE).ok();
                } else {
                    if let Some(c) = curve { c.release_and_wait(Duration::from_secs(1)); }
                    keeper.sync(Fan::Auto);
                }
            }
            keeper
        }
    }

    pub(crate) fn perf_fan_launch_ready(&mut self, keeper: Option<FanKeeper>) {
        if let Some(k) = keeper { self.perf.keeper = k; }
        self.perf.launching = false;
    }

    /// Settings → Performance & fan as saved, from memory (a port's defaults, `app_port_perf`).
    pub(crate) fn perf_prefs(&self) -> Prefs {
        self.perf.prefs
    }

    /// New choices (this page or Quick settings): in memory, and for the big systems' games without their own.
    pub(crate) fn perf_set_prefs(&mut self, prefs: Prefs) {
        self.perf.prefs = prefs;
        pocket_ui::emu_settings::set_default_performance(prefs.games_performance);
    }

    /// The environment for a pocket-core game: with Smooth fan it writes its fan choice for the curve.
    pub(crate) fn perf_fan_game_env(&self) -> Option<(&'static str, String)> {
        self.perf.prefs.smooth_fan.then(|| (fan_curve::REQUEST_ENV, fan_curve::GAME_REQUEST_FILE.to_string()))
    }

    /// pocket-ui ends: the system's fan control again (the launcher's clean-up does the same if we die).
    pub(crate) fn perf_fan_exit(&mut self) {
        self.perf.curve_release();
        self.perf.keeper.sync(Fan::Auto);
    }

    /// `pocket-core --restore-system` on a thread (after a pocket-core game, and at the start), with the fan outside
    /// games held at the system's profile until it is done.
    pub(crate) fn restore_system_then_fan(&mut self) {
        self.perf.settling += 1;
        let proxy = self.proxy.clone();
        control::restore_system_then(host_bin(), move || {
            let _ = proxy.send_event(UserEvent::PerfFan(Event::Settled));
        });
    }

    /// Where the page's selection and values stand: a change is what the menu sounds and haptics answer.
    pub(crate) fn perf_fan_row(&self) -> Option<(usize, Prefs)> {
        self.perf.page.as_ref().map(|p| (p.sel, p.prefs))
    }

    /// `--snapshot perf[:<row>][:waiting][:veryquiet]`: the page with made-up choices and readings (the shelf's fan on Cool;
    /// `veryquiet`: both fan rows on Very quiet, the readout on its curve).
    pub(crate) fn perf_fan_snapshot(&mut self, state: &str) -> bool {
        let Some(rest) = state.strip_prefix("perf") else { return false };
        let mut parts = rest.trim_start_matches(':').split(':');
        let row: usize = parts.next().and_then(|r| r.parse().ok()).unwrap_or(0);
        let flags: Vec<&str> = parts.collect();
        let waiting = flags.contains(&"waiting");
        let vq = flags.contains(&"veryquiet");
        let prefs = Prefs {
            games_performance: Performance::Performance,
            games_fan: if vq { Fan::VeryQuiet } else { Fan::Auto },
            outside_fan: if vq { Fan::VeryQuiet } else { Fan::Cool },
            smooth_fan: true,
        };
        let mut page = PerfFanPage::new(prefs);
        page.sel = row.min(rows().len() - 1);
        if !waiting {
            page.event(Event::Readout(Readout {
                fan_starts: Some(83_500),
                curve: Some(fan_curve::Beat {
                    driving: true,
                    mode: Some(fan_curve::Mode::Curve),
                    shape: Some(if vq { fan_curve::Shape::VeryQuiet } else { fan_curve::Shape::Cool }),
                    ema: Some(46_800),
                }),
                ..Readout::demo()
            }));
        }
        page.close();
        self.perf.prefs = prefs;
        self.perf.page = Some(page);
        self.settings_page = Some(SettingsPage::PerfFan);
        true
    }

    pub(crate) fn paint_perf_fan(&mut self, c: &mut Canvas) {
        let Some(page) = self.perf.page.take() else { return };
        self.paint_perf_fan_page(c, &page);
        self.perf.page = Some(page);
    }

    fn paint_perf_fan_page(&mut self, c: &mut Canvas, page: &PerfFanPage) {
        c.clear(pal().void);
        let (pad, row, font) = (NU_PAD, pocket_ui::type_scale::row(66, 36), 36u32);
        self.sheet_header(c, pocket_ui::perf_fan_page::title());
        let (top, right) = (pocket_ui::kit::header_bottom(c.h) + 12, c.w - pad);
        let rows = rows();
        // The readout's panel keeps its place above the hint bar even where the rows would leave no room for it (1280x720
        // in Large text: its last lines ran under the bar): the rows give up height, down to what their type needs; the
        // descriptions give way first (below).
        let (line_h, head) = (pocket_ui::type_scale::line(32, 16), 46 + pocket_ui::type_scale::grow(24));
        let lines = page.readout_lines();
        let hints_top = pocket_ui::kit::hint_bar_top(c.h);
        let panel_min = head + (lines.len() as i32 + 1) / 2 * line_h + 14;
        let row = row.min((hints_top - 22 - panel_min - 12 - 20 - top) / rows.len() as i32).max(pocket_ui::type_scale::px(font) as i32 + 16);
        for (i, r) in rows.iter().enumerate() {
            let y = top + i as i32 * row;
            self.hits.row(Area::new(pad, y, right - pad, row), i);
            let base = y + row / 2 + pocket_ui::type_scale::mid(font);
            let name = page.label(*r);
            let selected = i == page.sel;
            if selected {
                pocket_ui::kit::selection(c, pad, y, right - pad, row);
                self.text.draw(c, Face::Body, font, pad + NU_BTN_PAD, base, pal().ink, name);
            } else {
                self.text.draw(c, Face::Body, font, pad + NU_BTN_PAD, base, pal().text, name);
            }
            let value = page.value(*r);
            let changeable = selected && page.changeable();
            let shown = if changeable { format!("‹ {value} ›") } else { value.to_string() };
            let vx = right - NU_BTN_PAD;
            pocket_ui::kit::row_value(c, &mut self.text, font, vx, base, &shown, selected);
            // Read-only values have neither change arrows nor arrow touch targets.
            if changeable {
                let vw = self.text.width(Face::Body, font, &shown);
                let aw = self.text.width(Face::Body, font, "‹ ") + 24;
                self.hits.button(Area::new(vx - vw - 24, y, aw, row), Button::Left);
                self.hits.button(Area::new(vx - aw + 24, y, aw, row), Button::Right);
            }
        }
        self.hits.list(page.sel, rows.len(), 0.0, row as f32);

        // What the selected row is for and what its choice does, then which settings win.
        let (left, width) = (pad + NU_BTN_PAD, c.w - 2 * (pad + NU_BTN_PAD));
        let mut y = top + rows.len() as i32 * row + 44;
        let [what, choice] = page.describe(page.row());
        let desc_step = pocket_ui::type_scale::line(NU_SMALL, 12);
        let wrapped = [(what.as_str(), pal().dust), (choice.as_str(), pal().text)]
            .map(|(t, color)| (self.text.wrap_prose(Face::Body, NU_SMALL, t, width), color));
        // Where the descriptions would end, to place the readout.
        let y_full = y + wrapped.iter().map(|(l, _)| l.len() as i32 * desc_step + 6).sum::<i32>() + 14;
        // The readout, in a panel above the hints; the note takes the room left above it, whole or not at all.
        // Two lines side by side when the four under each other would reach into the hints (the Mini V1's 960 lines,
        // docs/DEVICES.md); on 1080 lines they never do, at every text size.
        let tall = head + lines.len() as i32 * line_h + 14;
        let cols = if (hints_top - 22 - tall).max(y_full + 12) + tall > hints_top { 2 } else { 1 };
        let panel_h = head + (lines.len() as i32 + cols - 1) / cols * line_h + 14;
        // The panel keeps its place above the hints; at Large text on 960 lines the descriptions are what gives way
        // (the second, about the choice, last: it says what the selected value does). Found by the size sweep 2026-10-29:
        // the panel's last line ran under the hints.
        let desc_room = ((hints_top - 22 - panel_h - 12 - y) / desc_step).max(0) as usize;
        // No room for any of it: its gaps go too, or they alone push the panel under the hints.
        let gaps = i32::from(desc_room > 0);
        if desc_room == 0 {
            y = top + rows.len() as i32 * row + 20;
        }
        let choice_lines = wrapped[1].0.len().min(desc_room);
        let rooms = [desc_room - choice_lines, choice_lines];
        for ((lines, color), room) in wrapped.iter().zip(rooms) {
            if lines.len() <= room {
                for line in lines {
                    self.text.draw(c, Face::Body, NU_SMALL, left, y, *color, line);
                    y += desc_step;
                }
            } else if room > 0 {
                let mut shown = lines[..room].to_vec();
                let last = shown.last_mut().unwrap();
                *last = self.text.fit(Face::Body, NU_SMALL, &format!("{last} …"), width);
                for line in &shown {
                    self.text.draw(c, Face::Body, NU_SMALL, left, y, *color, line);
                    y += desc_step;
                }
            }
            y += 6 * gaps;
        }
        y += 14 * gaps;
        let step = pocket_ui::type_scale::line(24, 8);
        // Whole where the room clear of the hints (the panel 12 px under it) holds it, else left out: it says which settings
        // win, and cut it reads as something else. With the flat hint bar a 1080-line screen at Medium had room for part of
        // it, and it ended in "…" (classic_profile, 18.11.2026).
        let room = ((hints_top - 8 - panel_h - 12 - y) / step).max(0) as usize;
        let note = self.text.wrap_prose(Face::Body, 24, pocket_ui::perf_fan_page::precedence_note(), width);
        if note.len() <= room {
            for line in note {
                self.text.draw(c, Face::Body, 24, left, y, pal().quiet, &line);
                y += step;
            }
        }
        let panel_y = (hints_top - 22 - panel_h).max(y + 12);
        pocket_ui::kit::panel(c, pad, panel_y, right - pad, panel_h);
        let (px, label_w) = (pad + NU_BTN_PAD, pocket_ui::type_scale::wide(210, 26));
        self.text.draw(c, Face::Body, 24, px, panel_y + 36, pal().dust, "Now");
        // Side by side (a 960-line screen), the short readings (Hottest, Battery draw) stand in the left column and
        // the long ones (the fan's, the CPU's) in the right one, which takes all the room the left one leaves; equal
        // halves cut both ("Little 1.80 · Big 1.29 · Prime 1…").
        let total = right - NU_BTN_PAD - px;
        // The widest label of each column, and where the right column starts.
        let labels = |app: &mut App, names: [&str; 2]| names.iter().map(|l| app.text.width(Face::Body, 26, l)).max().unwrap_or(0) + 24;
        let (lab_left, lab_right) = (labels(self, ["Hottest", "Battery draw"]), labels(self, ["Fan", "CPU"]));
        // A single column needs the same measured label room: the Brick's larger German label can exceed the design width.
        let label_w = label_w.max(lab_left).max(lab_right);
        let left_w = if cols > 1 {
            let value = ["Unknown", "99.9 °C", "99.9 W"].iter().map(|v| self.text.width(Face::Title, 32, v)).max().unwrap_or(0);
            lab_left + value + 36
        } else {
            total
        };
        let n = lines.len();
        for (i, (label, value)) in lines.into_iter().enumerate() {
            // One column: the four under each other. Two: Hottest and Battery draw (0, 3), then Fan and CPU (1, 2); without a
            // fan line Hottest and Battery draw left, CPU right.
            let place: &[(i32, i32)] = if n == 4 { &[(0, 0), (1, 0), (1, 1), (0, 1)] } else { &[(0, 0), (1, 0), (0, 1)] };
            let (col, row) = if cols > 1 { place[i.min(place.len() - 1)] } else { (0, i as i32) };
            let (cx, room, label_w) = match (cols > 1, col) {
                (false, _) => (px, total, label_w),
                (true, 0) => (px, left_w, lab_left),
                _ => (px + left_w, total - left_w, lab_right),
            };
            let ly = panel_y + head + 30 + row * line_h;
            self.text.draw(c, Face::Body, 26, cx, ly, pal().dust, label);
            // A long reading (the CPU's clocks beside the left column) takes a size or two smaller before it is cut: at the
            // Brick's millimetres on the 1240x1080 Classic its right column held "Little 1.80 · Big 1.29 · Prime 1…".
            let value_room = room - label_w - if cols > 1 { 12 } else { 0 };
            let value_px = [32, 28, 24].into_iter().find(|px| self.text.width(Face::Title, *px, &value) <= value_room).unwrap_or(24);
            let value = self.text.fit(Face::Title, value_px, &value, value_room);
            self.text.draw(c, Face::Title, value_px, cx + label_w, ly + 2, pal().chalk, &value);
        }

        // A fan row without a fan of the page's ("No fan", ROCKNIX's own) changes with no key: no key offered for it.
        let hints: &[(&str, &str)] = if page.changeable() { &[("B", "Back"), ("A", "Next"), ("< >", "Change")] } else { &[("B", "Back")] };
        self.nu_hints(c, hints);
    }
}
