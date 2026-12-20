//! Part of the pocket-ui binary: the pause menu's Pixel Path page (`pocket_ui::pixel_path`, `pixel_path_page`).
//!
//! The page asks pocket-core for a report every `pixel_path::REFRESH_MS` from a thread of its own, which also waits for
//! the answer and reads it; the UI thread only gets a new report when something in it changed, and paints. When the
//! page is closed (B, Continue, Quit, the menu going away) the page drops and the thread ends with its next round:
//! nothing is asked, read or drawn for Pixel Path then.
//!
//! A standalone emulator's game (ARMSX2, Dolphin, Azahar) has no report: its stages come from the emulator's settings
//! files (`pocket_ui::pixel_standalone`), read on a thread when the pause menu opens (and once a while after the game
//! started). The menu lists Pixel Path for such a game only when the last reading found something; RetroArch and the
//! other emulators have none to read, so it isn't listed for them (the log says why).

use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use pocket_ui::control;
use pocket_ui::gfx::{mix, Canvas};
use pocket_ui::pad::Button;
use pocket_ui::pixel_path::{self, Grade, Known, Report};
use pocket_ui::pixel_path_page::{Action, PixelPathPage};
use pocket_ui::pixel_standalone::{self, Screen, Setup};
use pocket_ui::standalone;
use pocket_ui::palette::pal;
use pocket_ui::text::Face;

use super::{App, MainItem, Page, UserEvent, CANCEL, CONFIRM, NU_BTN_PAD, NU_PAD, NU_SMALL};

/// How long the reader waits for pocket-core's answer before it asks again.
const ANSWER_WITHIN: Duration = Duration::from_millis(400);

/// How much darker the game's picture is behind the Pixel Path page than behind the rest of the pause menu (225):
/// its small grey text over a bright game frame was hard to read. A little, not a black page.
pub(crate) const PAGE_FADE: u8 = 236;

/// The emulator's name as people know it, for the log.
fn emulator_name(id: &str) -> String {
    match id {
        "retroarch" => "RetroArch".into(),
        "armsx2" => "ARMSX2".into(),
        "dolphin" | "dolphin-sa" => "Dolphin".into(),
        "azahar" => "Azahar".into(),
        "ppsspp" | "ppsspp-sa" => "PPSSPP".into(),
        "flycast" | "flycast-sa" => "Flycast".into(),
        "nodosumi" => "Nodosumi".into(),
        "duckstation" | "duckstation-sa" => "DuckStation".into(),
        "melonds" | "melonds-sa" => "melonDS".into(),
        "mupen64plus" | "mupen64plus-sa" => "Mupen64Plus".into(),
        "" => "its emulator".into(),
        other => {
            let mut c = other.trim_end_matches("-sa").chars();
            c.next().map_or(String::new(), |f| f.to_uppercase().chain(c).collect())
        }
    }
}

/// Starts the reader: `pixelpath <seq>` on pocket-core's command FIFO, then the answer for this game and number.
fn start_reader(page: &PixelPathPage, proxy: winit::event_loop::EventLoopProxy<UserEvent>, rom: PathBuf) {
    let alive = page.alive.clone();
    let spawned = std::thread::Builder::new().name("pixel-path".into()).spawn(move || {
        let file = Path::new(pixel_path::FILE);
        let mut seq = 0u32;
        let mut last: Option<Report> = None;
        while alive.load(Ordering::Relaxed) {
            let round = Instant::now();
            seq = seq.wrapping_add(1);
            if control::pocket_core(&format!("{} {seq}", pixel_path::COMMAND)) {
                // pocket-core answers between frames, or within 30 ms while paused.
                while alive.load(Ordering::Relaxed) && round.elapsed() < ANSWER_WITHIN {
                    if let Some(r) = Report::read(file, &rom, seq) {
                        // Only what changed reaches the UI thread: a paused game's numbers stay the same.
                        if !last.as_ref().is_some_and(|l| l.same_as(&r)) {
                            last = Some(r.clone());
                            if proxy.send_event(UserEvent::PixelPath(Box::new(r))).is_err() {
                                return;
                            }
                        }
                        break;
                    }
                    std::thread::sleep(Duration::from_millis(5));
                }
            }
            let until = round + Duration::from_millis(pixel_path::REFRESH_MS);
            while alive.load(Ordering::Relaxed) && Instant::now() < until {
                std::thread::sleep(Duration::from_millis(25));
            }
        }
    });
    if let Err(e) = spawned {
        eprintln!("pixel path: can't start the reader: {e}");
    }
}

/// Over the game is Pixel Path for the running game (the menu's values, saved or just changed).
fn over_game(s: &pocket_ui::options::GameSettings) -> bool {
    pocket_ui::options::setting(pocket_ui::over_game::KEY).is_some_and(|set| set.choices[s.index(set)].value == "pixel")
}

impl App {
    /// A on "Pixel Path" in the pause menu.
    pub(crate) fn open_pixel_path(&mut self) {
        let Some(run) = self.running.as_ref() else { return };
        let system_name = self.system_name(&run.system);
        let page = if run.hosted() {
            let p = PixelPathPage::new();
            start_reader(&p, self.proxy.clone(), run.path.clone());
            p
        } else if let Some(Ok(setup)) = pixel_standalone::cached(&run.path) {
            // Read when the menu opened (`pixel_item_at_open`); a newer reading still on its way updates the page.
            PixelPathPage::standalone(setup, &system_name, self.screen())
        } else {
            pocket_ui::ui_sound::refuse();
            return;
        };
        if let Some(menu) = self.menu.as_mut() {
            menu.pixel = Some(page);
            menu.page = Page::PixelPath;
        }
    }

    /// The panel as pocket-ui sees it: its window's size in front of the game, the output's refresh rate.
    fn screen(&self) -> Screen {
        let Some(w) = self.window.as_ref() else { return Screen::default() };
        let size = w.inner_size();
        let hz = w
            .current_monitor()
            .and_then(|m| m.refresh_rate_millihertz())
            .map_or(Screen::default().hz, |mhz| mhz as f64 / 1000.0);
        Screen { w: size.width, h: size.height, hz }
    }

    /// Whether the pause menu that opens now lists Pixel Path: always for pocket-core's games; for a standalone
    /// emulator's game when its settings could be read last time (a new reading starts on a thread now and moves the
    /// item in or out when it comes, `pixel_setup_event`); never for RetroArch and the other emulators.
    pub(crate) fn pixel_item_at_open(&self) -> bool {
        if !self.pixel_path {
            return false;
        }
        let Some(run) = self.running.as_ref() else { return false };
        if run.hosted() {
            return true;
        }
        if standalone::session().is_some_and(|s| s.rom == run.path) {
            let proxy = self.proxy.clone();
            let spawned = std::thread::Builder::new().name("pixel-setup".into()).spawn(move || {
                if let Some((rom, result)) = pixel_standalone::refresh(&Default::default()) {
                    let _ = proxy.send_event(UserEvent::PixelSetup(rom, Box::new(result)));
                }
            });
            if let Err(e) = spawned {
                eprintln!("pixel path: can't start the settings reader: {e}");
            }
            return pixel_standalone::listed(&run.path);
        }
        println!("pixel path: not listed for {}: pocket-ui doesn't read its settings", emulator_name(&run.emulator));
        false
    }

    /// A new reading of the running standalone game's settings: the menu lists Pixel Path or not, as it says, keeping
    /// the selected row; an open page shows the new values.
    pub(crate) fn pixel_setup_event(&mut self, rom: PathBuf, result: Result<Setup, String>) {
        if !self.running.as_ref().is_some_and(|r| r.path == rom) {
            return;
        }
        let listed = self.pixel_path && result.is_ok();
        let Some(menu) = self.menu.as_mut() else { return };
        let mut changed = false;
        if menu.pixel_item != listed && menu.page != Page::PixelPath {
            let item = menu.item();
            menu.pixel_item = listed;
            menu.sel = menu.items().iter().position(|i| *i == item).unwrap_or(0);
            changed = true;
        }
        if let (Some(page), Ok(setup)) = (menu.pixel.as_mut(), result) {
            changed |= page.receive_setup(setup);
        }
        if changed {
            self.request_redraw();
        }
    }

    fn system_name(&self, system: &str) -> String {
        self.systems
            .iter()
            .find(|s| pocket_ui::region_pairs::same_shelf(&s.name, &system))
            .map_or_else(|| system.to_uppercase(), |s| s.fullname.clone())
    }

    pub(crate) fn pixel_path_input(&mut self, b: Button) {
        let Some(menu) = self.menu.as_mut() else { return };
        let Some(p) = menu.pixel.as_mut() else {
            menu.page = Page::Main;
            return;
        };
        // Y: Pixel Path over the game, on or off (pocket-core games only).
        if b == Button::West && !p.about {
            let setting = pocket_ui::options::setting(pocket_ui::over_game::KEY);
            match (menu.settings.as_mut(), setting, p.standalone.is_none()) {
                (Some(s), Some(setting), true) => {
                    let value = p.toggle_over_game(setting.choices[s.index(setting)].value);
                    // As a change in Options: applied at once and kept at once.
                    control::pocket_core(&format!("set {} {value}", pocket_ui::over_game::KEY));
                    s.values.insert(setting.key.to_string(), value);
                    s.keep();
                }
                _ => pocket_ui::ui_sound::refuse(),
            }
            return;
        }
        // Nothing to explain until pocket-core has answered.
        if b == CONFIRM && p.report.is_none() && p.standalone.is_none() {
            pocket_ui::ui_sound::refuse();
            return;
        }
        if let Action::Close = p.press(b, CONFIRM, CANCEL) {
            menu.pixel = None;
            menu.page = Page::Main;
            menu.sel = menu.items().iter().position(|i| *i == MainItem::PixelPath).unwrap_or(0);
        }
    }

    pub(crate) fn pixel_path_event(&mut self, r: Report) {
        let changed = self
            .menu
            .as_mut()
            .filter(|m| m.page == Page::PixelPath)
            .and_then(|m| m.pixel.as_mut())
            .is_some_and(|p| p.receive(r));
        if changed {
            self.request_redraw();
        }
    }

    /// `--snapshot pixel-path:<gba|snes|patched|n64|runahead|compromised|pal|bluetooth|armsx2|dolphin|azahar|reading>[:<stage>[:about]]`;
    /// armsx2, dolphin and azahar read the sample settings of `testdata/pixel-path` (`pixel_standalone::demo`).
    pub(crate) fn pixel_path_snapshot(&mut self, case: &str, sel: usize, about: bool) -> Option<()> {
        let mut p = match case {
            "armsx2" | "dolphin" | "azahar" => {
                let (setup, console) = pixel_standalone::demo(case)?;
                PixelPathPage::standalone(setup, console, Screen::default())
            }
            "reading" => PixelPathPage::new(),
            _ => {
                let (r, _) = pixel_path::demo(case)?;
                let mut p = PixelPathPage::new();
                p.receive(r);
                p
            }
        };
        p.alive.store(false, Ordering::Relaxed);
        p.sel = sel.min(pixel_path::Kind::ALL.len() - 1);
        p.about = about;
        p.known = pixel_path::demo(case).map(|(_, k)| k);
        if let Some(menu) = self.menu.as_mut() {
            menu.pixel = Some(p);
            menu.page = Page::PixelPath;
        }
        Some(())
    }

    /// `--snapshot menu:ps2[:<row>]:pixel=<armsx2|missing>`: a PS2 game's pause menu with Pixel Path switched on and
    /// ARMSX2's settings read from `testdata/pixel-path/armsx2` (listed, and selected) or from a folder without them
    /// (not listed: the log says why), the way `pixel_item_at_open` decides.
    pub(crate) fn pixel_menu_snapshot(&mut self, state: &str) {
        let Some(case) = state.split(':').find_map(|p| p.strip_prefix("pixel=")) else { return };
        let result = match case {
            "armsx2" => pixel_standalone::demo("armsx2").map(|(s, _)| s).ok_or_else(|| "no sample settings".to_string()),
            _ => {
                let nowhere = std::env::temp_dir().join("pocketui-snapshot-no-armsx2");
                let files = pocket_ui::emu_settings::Files { system_cfg: nowhere.join("system.cfg"), root: nowhere };
                pixel_standalone::read(standalone::Emu::Armsx2, "ps2", Path::new("game.chd"), None, &files)
            }
        };
        if let Err(why) = &result {
            println!("pixel path: not listed for ARMSX2: {why}");
        }
        if let Some(m) = self.menu.as_mut() {
            m.pixel_item = result.is_ok();
            if let Some(i) = m.items().iter().position(|i| *i == MainItem::PixelPath) {
                m.sel = i;
            }
        }
    }

    /// What pocket-ui adds to pocket-core's report: the system's name, the cheats switched on.
    fn pixel_known(&self) -> Known {
        if let Some(k) = self.menu.as_ref().and_then(|m| m.pixel.as_ref()).and_then(|p| p.known.clone()) {
            return k;
        }
        let system_name = self.running.as_ref().map(|r| self.system_name(&r.system)).unwrap_or_default();
        let cheats = self.menu.as_ref().and_then(|m| m.cheats.as_ref()).map_or(0, |c| c.enabled());
        Known { system_name, cheats }
    }

    /// The chain: a dot per stage on a thin line, its name, the facts and a line on what they mean, the grade at the
    /// right; the last seconds of play under it, the legend and the hints at the bottom. A opens a stage's paragraph.
    pub(crate) fn paint_pixel_path(&mut self, c: &mut Canvas) {
        let known = self.pixel_known();
        let Some(page) = self.menu.as_ref().and_then(|m| m.pixel.as_ref()) else {
            return;
        };
        let path = page.path(&known);
        let (sel, about, managed) = (page.sel, page.about, page.standalone.is_some());
        let pad = NU_PAD;
        self.status_pill(c);

        // Heading: "Pixel Path", then the overall grade with its dot.
        // The title in Title 50, as every page's (`sheet_header`); the grade beside it on its baseline.
        let head_base = pad + 58;
        let x = pad + NU_BTN_PAD;
        let w = self.text.draw(c, Face::Title, 50, x, head_base, pal().chalk, "Pixel Path");
        if let Some(p) = &path {
            let gx = x + w + 30;
            c.disc(gx + 8, head_base - 10, 8, p.overall.colour());
            let word = match (p.overall, p.partial) {
                (Grade::Unknown, _) => "Not graded",
                (_, true) => "Partly graded",
                (g, false) => g.name(),
            };
            // The grey of Not graded is a dot's colour; as text on black it would be too faint (2.9:1).
            let word_colour = if p.overall == Grade::Unknown { 0x9a978f } else { p.overall.colour() };
            self.text.draw(c, Face::Body, NU_SMALL, gx + 26, head_base, word_colour, word);
        }

        use pocket_ui::{kit, type_scale};
        let screen_h = c.h;
        let scale = |px| kit::chrome(px, screen_h);
        let native_brick = (740..900).contains(&c.h) && c.w * 3 == c.h * 4;
        let top = kit::header_bottom(c.h) + if native_brick { scale(14) } else { 14 };
        let right = c.w - pad;
        // On the Brick, reserve a line each for the live figures and the legend, then share the remaining room.
        let legend_base = kit::hint_bar_top(c.h) - scale(12);
        let compact_live_base = legend_base - type_scale::line(24, scale(8));
        let full = 104 + type_scale::grow(28);
        let live_step = type_scale::line(28, 12);
        // At Normal the Brick's type floor still leaves room for a line under each stage value.
        let large = if native_brick { type_scale::get() != type_scale::TextSize::Normal } else { type_scale::grow(28) > 0 };
        let row = if native_brick {
            (compact_live_base - type_scale::line(28, scale(6)) - top) / 7
        } else {
            let row = full - ((1080 - c.h).max(0) + 6) / 7;
            if kit::short_screen(c.h) {
                let bottom = kit::hint_bar_top(c.h) - 8;
                row.min((bottom - top - 26 - type_scale::grow(28) - 40 - 12 - type_scale::px(28) as i32 / 3) / 7)
            } else if large {
                // Keep room for the last stage's grade word and the live line above the hint bar when Large grows taller.
                let max_live_base = kit::hint_bar_top(c.h) - 10 - type_scale::px(28) as i32 / 3;
                row.min((max_live_base - top - 36 - live_step) * 2 / 13)
            } else {
                row
            }
        };
        let tight = row < full && large;
        let cramped = !native_brick && row < 70;
        let tiny = cramped && row < 54;
        let (lift, line_dy) = if native_brick {
            (48 - row / 2, row / 2 - 2)
        } else if cramped {
            (0, 26i32.min(row - if tiny { 31 } else { 28 }))
        } else if tight {
            // Keep both lines inside the row so the last stage's grade word leaves clean room for the live line below.
            (((full - row) / 2).min(10), live_step.min(row / 2 + 1))
        } else {
            ((full - row) / 2, live_step - (full - row) / 2)
        };
        let name_w = path.as_ref().map_or(0, |p| p.stages.iter().map(|s| self.text.width(Face::Body, 28, s.kind.name()) + 24).max().unwrap_or(0));
        let (dot_x, name_x, value_x) = (pad + 34, pad + 74, pad + 74 + pocket_ui::type_scale::wide(162, 28).max(name_w));
        let Some(path) = path else {
            self.text.draw(c, Face::Body, 30, name_x, top + 60, 0x9a978f, "Reading the path…");
            self.nu_hints(c, &[("B", "Back")]);
            return;
        };
        // The selected stage's band first: the grade word under the stage above it reaches into it, and was painted over.
        if !about && sel < path.stages.len() {
            pocket_ui::retro::pill(c, pad, top + sel as i32 * row + 2, right - pad, row - 6, 24, 0x222225);
        }
        for (i, s) in path.stages.iter().enumerate() {
            let y0 = top + i as i32 * row;
            let cy = y0 + 34 - lift;
            let colour = s.grade.colour();
            // The line to the next stage, in this stage's colour, quieter than the dots.
            if i + 1 < path.stages.len() {
                c.rect(dot_x - 1, cy + 14, 3, row - 28, mix(colour, 0x000000, 150));
            }
            c.disc(dot_x, cy, 10, colour);
            if i == sel {
                c.ring(dot_x, cy, 17, 2, colour);
            }
            let base = cy + 11;
            self.text.draw(c, Face::Body, 28, name_x, base, 0xaaa79f, s.kind.name());
            // The grade at 26 and 24 px from the value: the longest German values still fit beside "Beeinträchtigt".
            // With larger text it goes under the stage's name instead, and the value gets the whole line: its colour is
            // the dot's, the word is there for those who can't tell colours apart.
            let grade_w = if large { 0 } else { self.text.width(Face::Body, 26, s.grade.name()) };
            if s.grade != Grade::Unknown {
                if large {
                    // The short rows have no value explanation beside this line: keep the whole grade there, one step smaller.
                    let (px, width) = if cramped { (if tiny { 16 } else { 18 }, right - NU_BTN_PAD - name_x) } else { (22, value_x - name_x - 16) };
                    let word = self.text.fit(Face::Body, px, s.grade.name(), width);
                    self.text.draw(c, Face::Body, px, name_x, base + line_dy, colour, &word);
                } else {
                    self.text.draw_right(c, Face::Body, 26, right - NU_BTN_PAD, base - 2, colour, s.grade.name());
                }
            }
            let (vpx, value) = self.text.fit_sizes(Face::Body, &[32, 29, 26], &s.value, right - NU_BTN_PAD - grade_w - if large { 0 } else { 24 } - value_x);
            self.text.draw(c, Face::Body, vpx, value_x, base, 0xffffff, &value);
            if !s.line.is_empty() && (!tight || i == sel) && !cramped {
                // Hanzi stand taller than capitals, and the line has no room to go down (it ran into the next row's value,
                // 24.11.2026): a line with them is a size smaller, where it is.
                let shown = self.text.translated(&s.line).to_string();
                let px = if self.text.cjk_rise(Face::Body, 28, &shown) > 0 { 26 } else { 28 };
                let line = self.text.fit(Face::Body, px, &s.line, right - NU_BTN_PAD - value_x);
                self.text.draw(c, Face::Body, px, value_x, base + line_dy, 0x9a978f, &line);
            }
        }

        // The last seconds of play (the game is paused behind the menu).
        // Cramped, the last stage's grade word stands under its name: the lines below start under it.
        let mut live_base = if native_brick {
            compact_live_base
        } else {
            let base = top + 7 * row + 26 + type_scale::grow(28) + if cramped { 12 + (60 - row).clamp(0, 8) } else { 0 };
            if large && !cramped {
                let last_grade = top + 6 * row + (45 - lift) + line_dy;
                base.max(last_grade + live_step)
            } else {
                base
            }
        };
        if cramped {
            if let Some(s) = path.stages.get(sel).filter(|s| !s.line.is_empty()) {
                let line = self.text.fit(Face::Body, 28, &s.line, right - NU_BTN_PAD - name_x);
                self.text.draw(c, Face::Body, 28, name_x, live_base, 0x9a978f, &line);
                live_base += 40;
            }
        }
        let live = path.live.clone().unwrap_or_else(|| match path.overall {
            Grade::Unknown => "Pixel Path follows games that pocket-core runs.".to_string(),
            _ => "Nothing measured yet: play a few seconds first.".to_string(),
        });
        // Too long (larger text, German): whole figures go from the end, not half of one ("· 0 Au…"); the stages
        // above say the same in full.
        let room = right - NU_BTN_PAD - name_x;
        let mut parts: Vec<&str> = live.split(" · ").collect();
        while parts.len() > 2 && self.text.width(Face::Body, 28, &parts.join(" · ")) > room {
            parts.pop();
        }
        let live = self.text.fit(Face::Body, 28, &parts.join(" · "), room);
        self.text.draw(c, Face::Body, 28, name_x, live_base, 0xcccccc, &live);

        let over = self.menu.as_ref().and_then(|m| m.settings.as_ref()).filter(|_| !managed).map(over_game);
        let hints: &[(&str, &str)] = match (about, over) {
            (true, _) => &[("B", "Close")],
            (false, Some(true)) => &[("B", "Back"), ("Y", "Hide from the game"), ("A", "Explain")],
            (false, Some(false)) => &[("B", "Back"), ("Y", "Show over the game"), ("A", "Explain")],
            (false, None) => &[("B", "Back"), ("A", "Explain")],
        };
        let hints_at = self.nu_hints(c, hints);
        // The legend has a line of its own on the Brick. Elsewhere it shares the hint bar's line.
        let mut lx = pad + NU_BTN_PAD;
        let (base, legend_right, gap, font) = if native_brick {
            let legend_right = right - NU_BTN_PAD;
            let gap = scale(20);
            let font = [24, 22, 20, 18].into_iter().find(|&px| {
                let words: i32 = Grade::SCALE.iter().map(|g| self.text.width(Face::Body, px, g.name())).sum();
                words + 4 * 22 + 3 * gap <= legend_right - lx
            }).unwrap_or(18);
            (legend_base, legend_right, gap, font)
        } else {
            (kit::hint_bar_mid(c.h) + type_scale::mid(24), hints_at - 24, 30, 24)
        };
        for g in Grade::SCALE {
            let w = self.text.width(Face::Body, font, g.name());
            if lx + 22 + w > legend_right {
                break;
            }
            c.disc(lx + 7, base - 8, 7, g.colour());
            self.text.draw(c, Face::Body, font, lx + 22, base, 0xaaa79f, g.name());
            lx += 22 + w + gap;
        }

        if about {
            self.paint_pixel_about(c, &path.stages[sel.min(path.stages.len() - 1)]);
        }
    }

    /// A stage's paragraph, on a sheet over the darkened page.
    fn paint_pixel_about(&mut self, c: &mut Canvas, s: &pixel_path::Stage) {
        c.darken_rect(0, pocket_ui::kit::header_bottom(c.h), c.w, c.h - 2 * (pocket_ui::kit::header_bottom(c.h)), 170);
        // For the snapshot checks of Settings → Text size: the page under the sheet is darkened, not read.
        pocket_ui::text::boxes::covered();
        let w = c.w - 2 * (NU_PAD + 40);
        // The sheet fits between the clock pill and the hint pill: a long paragraph gets smaller type (30, 27, 24 px) and a
        // narrower margin before it is cut with "…" (1024x768 shows about ten lines of it).
        let room = c.h - 2 * (pocket_ui::kit::header_bottom(c.h) + 10);
        let inner = if c.h < 900 { 36 } else { 48 };
        let (g1, g2) = (pocket_ui::type_scale::grow(38), pocket_ui::type_scale::grow(28));
        let fixed = |font: u32| inner + 44 + 20 + 34 + 30 + inner - 10 + g1 + g2 + pocket_ui::type_scale::grow(font);
        let (mut font, mut lines) = (30u32, Vec::new());
        // In Large the biggest size that keeps the paragraph whole, a pixel at a time: with three steps a long one fell
        // from 30 to 24 and painted no larger than in Normal.
        let large = pocket_ui::type_scale::get() == pocket_ui::type_scale::TextSize::Large;
        let sizes: &[u32] = if large { &[30, 29, 28, 27, 26, 25, 24] } else { &[30, 27, 24] };
        for &f in sizes {
            font = f;
            lines = self.text.wrap_prose(Face::Body, f, &s.about, w - 2 * inner);
            let step = pocket_ui::type_scale::line(f, 12);
            if fixed(f) + lines.len() as i32 * step <= room {
                break;
            }
        }
        let step = pocket_ui::type_scale::line(font, 12);
        let max_lines = (((room - fixed(font)) / step).max(1) as usize).min(12);
        if lines.len() > max_lines {
            lines.truncate(max_lines);
            if let Some(last) = lines.last_mut() {
                *last = self.text.fit(Face::Body, font, &format!("{last}\u{2026}"), w - 2 * inner);
            }
        }
        let h = fixed(font) + lines.len() as i32 * step;
        let (x, y) = (NU_PAD + 40, ((c.h - h) / 2).max(pocket_ui::kit::header_bottom(c.h) + 10));
        pocket_ui::retro::window(c, x, y, w, h, 28, 0x1a1a1c);
        let colour = s.grade.colour();
        let base = y + inner + 30 + g1;
        c.disc(x + inner + 9, base - 11, 9, colour);
        self.text.draw(c, Face::Body, 38, x + inner + 32, base, 0xffffff, s.kind.name());
        if s.grade != Grade::Unknown {
            self.text.draw_right(c, Face::Body, 28, x + w - inner, base, colour, s.grade.name());
        }
        let (vpx, value) = self.text.fit_sizes(Face::Body, &[28, 25, 22], &s.value, w - 2 * inner);
        self.text.draw(c, Face::Body, vpx, x + inner, base + 50 + g2, 0xaaa79f, &value);
        let mut ly = base + 50 + g2 + 64 + pocket_ui::type_scale::grow(font);
        for l in &lines {
            self.text.draw(c, Face::Body, font, x + inner, ly, 0xd9d6ce, l);
            ly += step;
        }
    }
}
