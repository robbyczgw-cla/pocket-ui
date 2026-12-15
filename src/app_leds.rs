//! Part of the pocket-ui binary: the App's side of `pocket_ui::leds`. Settings > LEDs (the lights around the sticks),
//! and the game's own colour while a game runs. The choice, the scripts and the first start are in `src/leds.rs`.

use pocket_ui::gfx::Canvas;
use pocket_ui::leds::{self, Config, Hue, Job, Leds, Mode, LEVELS};
use pocket_ui::pad::Button;
use pocket_ui::palette::*;
use pocket_ui::text::Face;
use pocket_ui::touch::Area;

use super::{stripe, App, SettingsPage, CANCEL, CONFIRM, NU_BTN_PAD, NU_PAD, NU_SMALL};

/// Which game's colour is current: a cover read for an earlier game is dropped (Brick).
#[cfg(feature = "brick")]
static GAME_TURN: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// The main colour of the cover at `path` as 0xRRGGBB; None when there is no cover or it cannot be read.
#[cfg(feature = "brick")]
fn cover_colour(path: &std::path::Path) -> Option<u32> {
    let img = pocket_ui::image::load_image(path)?;
    pocket_ui::media::cover_colors(&img.px).map(|(main, _)| main)
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Row {
    Mode,
    Colour,
    Brightness,
}

impl Row {
    fn label(self) -> &'static str {
        match self {
            Row::Mode => "Lights",
            Row::Colour => "Colour",
            Row::Brightness => "Brightness",
        }
    }
}

/// Colour and brightness only mean something for one colour; the battery colours are ROCKNIX's own and always full.
fn rows(c: &Config) -> &'static [Row] {
    match c.mode {
        Mode::Colour | Mode::Custom => &[Row::Mode, Row::Colour, Row::Brightness],
        Mode::Off | Mode::Battery => &[Row::Mode],
    }
}

impl App {
    pub(crate) fn open_leds(&mut self) -> Option<SettingsPage> {
        #[cfg(feature = "brick")]
        {
            self.brick.detail = false;
        }
        Some(SettingsPage::Leds(0))
    }

    /// Whether a held Left/Right may step row `sel` again and again: a colour or a level, and Lights where it has three
    /// modes or more (Off and Colour alone would flicker). The Brick's page has rows of its own.
    pub(crate) fn leds_repeats_sideways(&self, sel: usize) -> bool {
        #[cfg(feature = "brick")]
        if pocket_ui::device::brick() {
            return self.brick_lights_repeats_sideways(sel);
        }
        let rows = rows(&self.leds);
        match rows.get(sel.min(rows.len() - 1)) {
            Some(Row::Mode) => Leds::system().kind().modes().len() >= 3,
            Some(Row::Colour | Row::Brightness) => true,
            None => false,
        }
    }

    /// A key on the page. The choice is saved at once and handed to ROCKNIX's scripts on a thread of its own.
    pub(crate) fn leds_input(&mut self, sel: usize, b: Button) -> Option<SettingsPage> {
        #[cfg(feature = "brick")]
        if pocket_ui::device::brick() {
            return self.brick_lights_input(sel, b);
        }
        let rows = rows(&self.leds);
        let sel = sel.min(rows.len() - 1);
        let step = match b {
            Button::Up => return Some(SettingsPage::Leds((sel + rows.len() - 1) % rows.len())),
            Button::Down => return Some(SettingsPage::Leds((sel + 1) % rows.len())),
            Button::Left => -1,
            Button::Right => 1,
            b if b == CONFIRM => 1,
            b if b == CANCEL => return Some(SettingsPage::List(super::settings_row("LEDs"))),
            _ => return Some(SettingsPage::Leds(sel)),
        };
        let before = self.leds;
        match rows[sel] {
            // The H700 has no battery colours for its sticks (`leds::Kind::modes`).
            Row::Mode => self.leds.step_mode_in(Leds::system().kind().modes(), step),
            Row::Colour => self.leds.step_hue(step),
            // A goes round (a button has no "back"); left and right stop at the ends.
            Row::Brightness if b == CONFIRM && self.leds.level == LEVELS.len() - 1 => self.leds.level = 0,
            Row::Brightness => self.leds.step_level(step),
        }
        if self.leds != before {
            self.leds.save(&self.data_dir);
            leds::apply_in_background(Job::Choice(self.leds));
        }
        Some(SettingsPage::Leds(sel))
    }

    /// A game starts: with the game's colour chosen, the lights take the colour of its system's stripe. On the Brick they take the
    /// main colour of the game's cover instead (the stripe when it has none), read on a thread of its own.
    #[cfg(not(feature = "brick"))]
    pub(crate) fn leds_game_started(&self, system: &str) {
        if matches!(self.leds.mode, Mode::Colour | Mode::Custom) && self.leds.hue == Hue::Game {
            leds::apply_in_background(Job::Direct(self.leds.level, leds::unpack(stripe(system))));
        }
    }

    #[cfg(feature = "brick")]
    pub(crate) fn leds_game_started(&self, system: &str, rom: &std::path::Path) {
        #[cfg(not(feature = "brick"))]
        let _ = rom;
        if matches!(self.leds.mode, Mode::Colour | Mode::Custom) && self.leds.hue == Hue::Game {
            let custom = self.leds.mode == Mode::Custom;
            #[cfg(feature = "brick")]
            if pocket_ui::device::brick() {
                let (level, fallback) = (self.leds.level, stripe(system));
                let cover = pocket_ui::covers::active_cover_path(&self.data_dir, system, rom);
                let turn = GAME_TURN.fetch_add(1, std::sync::atomic::Ordering::SeqCst) + 1;
                std::thread::spawn(move || {
                    let rgb = cover_colour(&cover).unwrap_or(fallback);
                    // The game may have ended while the cover was read: the menu colour is already back.
                    if GAME_TURN.load(std::sync::atomic::Ordering::SeqCst) == turn {
                        let job = if custom { Job::DirectCustom(level, leds::unpack(rgb)) } else { Job::Direct(level, leds::unpack(rgb)) };
                        leds::apply_in_background(job);
                    }
                });
                return;
            }
            leds::apply_in_background(Job::Direct(self.leds.level, leds::unpack(stripe(system))));
        }
    }

    /// The game ended: back to the menu colour.
    pub(crate) fn leds_game_ended(&self) {
        #[cfg(feature = "brick")]
        GAME_TURN.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        if matches!(self.leds.mode, Mode::Colour | Mode::Custom) && self.leds.hue == Hue::Game {
            #[cfg(feature = "brick")]
            let job = if self.leds.mode == Mode::Custom {
                Job::DirectCustom(self.leds.level, Hue::Game.rgb())
            } else {
                Job::Direct(self.leds.level, Hue::Game.rgb())
            };
            #[cfg(not(feature = "brick"))]
            let job = Job::Direct(self.leds.level, Hue::Game.rgb());
            leds::apply_in_background(job);
        }
        // The Brick Pro: Off is put on again after a game. Its firmware's input daemon raises the brightness files again on a key
        // press (MinUI-Zero, read on the device); the zones' effects at 0 keep them dark, and this writes both once more.
        #[cfg(feature = "brick")]
        if self.leds.mode == Mode::Off && pocket_ui::brick_profile::board().is_some_and(|b| b.leds() && !b.each_light()) {
            leds::apply_in_background(Job::Choice(self.leds));
        }
    }

    /// Rows in the style of the Sync page: name, and at the right the value (with arrows on the selected row).
    pub(crate) fn paint_leds(&mut self, c: &mut Canvas, sel: usize) {
        #[cfg(feature = "brick")]
        if pocket_ui::device::brick() {
            return self.paint_brick_lights(c, sel);
        }
        c.clear(pal().void);
        let (pad, row, font) = (NU_PAD, pocket_ui::type_scale::row(66, 36), 36u32);
        self.sheet_header(c, "LEDs");
        let (top, right) = (pocket_ui::kit::header_bottom(c.h) + 12, c.w - pad);
        let cfg = self.leds;
        let rows = rows(&cfg);
        let sel = sel.min(rows.len() - 1);
        for (i, r) in rows.iter().enumerate() {
            let y = top + i as i32 * row;
            self.hits.row(Area::new(pad, y, right - pad, row), i);
            let base = y + row / 2 + pocket_ui::type_scale::mid(font);
            let name = r.label();
            if i == sel {
                pocket_ui::kit::selection(c, pad, y, right - pad, row);
                self.text.draw(c, Face::Body, font, pad + NU_BTN_PAD, base, pal().ink, name);
            } else {
                self.text.draw(c, Face::Body, font, pad + NU_BTN_PAD, base, pal().text, name);
            }
            let value = match r {
                Row::Mode => match cfg.mode {
                    Mode::Custom => Mode::Colour.label().to_string(),
                    other => other.label().to_string(),
                },
                Row::Colour => cfg.hue.label().to_string(),
                Row::Brightness => cfg.brightness_label(),
            };
            let value = if i == sel { format!("‹ {value} ›") } else { value };
            let vx = right - NU_BTN_PAD;
            pocket_ui::kit::row_value(c, &mut self.text, font, vx, base, &value, i == sel);
            let vw = self.text.width(Face::Body, font, &value);
            // Left of the value: a dot in the colour, or four pips for the brightness.
            match r {
                Row::Colour => {
                    let d = 28;
                    let (cr, cg, cb) = cfg.hue.rgb();
                    c.round_rect(vx - vw - 20 - d, base - d + 4, d, d, d / 2, (cr as u32) << 16 | (cg as u32) << 8 | cb as u32);
                }
                Row::Brightness => {
                    let (pw, ph, gap) = (14, 28, 8);
                    let mut x = vx - vw - 20 - (LEVELS.len() as i32 * (pw + gap) - gap);
                    for n in 0..LEVELS.len() {
                        let lit = n <= cfg.level;
                        c.round_rect(x, base - ph + 4, pw, ph, 4, if !lit { pal().pick(0x4a4a4a, 0xcfc8ba) } else if i == sel { pal().ink } else { pal().text });
                        x += pw + gap;
                    }
                }
                Row::Mode => {}
            }
        }
        self.hits.list(sel, rows.len(), 0.0, row as f32);

        // What the selected row does, and a word when this machine has no such lights.
        let desc = match rows[sel] {
            Row::Mode => cfg.mode.blurb(),
            Row::Colour => cfg.hue.blurb(),
            Row::Brightness => "How bright both sticks glow.",
        };
        let (left, mut y) = (pad + NU_BTN_PAD, top + rows.len() as i32 * row + 44);
        for line in self.text.wrap_prose(Face::Body, NU_SMALL, desc, c.w - 4 * pad) {
            self.text.draw(c, Face::Body, NU_SMALL, left, y, pal().text, &line);
            y += pocket_ui::type_scale::line(NU_SMALL, 12);
        }
        if !Leds::system().present() {
            // The Spanish note is wider than one line in Retro/Large. Keep its starting point and wrap into
            // the free room below the description, as the description itself does.
            for (i, line) in self.text.wrap_prose(Face::Body, NU_SMALL,
                "No lights around the sticks found on this machine.", c.w - left - pad - NU_BTN_PAD).iter().enumerate() {
                self.text.draw(c, Face::Body, NU_SMALL, left,
                    y + 14 + i as i32 * pocket_ui::type_scale::line(NU_SMALL, 12), pal().dust, line);
            }
        }
        self.nu_hints(c, &[("B", "Back"), ("A", "Next"), ("< >", "Change")]);
    }

    /// `leds:<mode>:<row>[:<keys>]` for the screenshots: `off`, `colour` (blue), `colour-game`, `battery`; the row to select; then
    /// keys pressed on the page (`u d l r a b`), e.g. `b` for the way back to the Settings list.
    pub(crate) fn leds_snapshot(&mut self, state: &str) -> bool {
        let Some(rest) = state.strip_prefix("leds") else { return false };
        let mut parts = rest.trim_start_matches(':').split(':');
        let mode = parts.next().unwrap_or_default();
        let row: usize = parts.next().and_then(|r| r.parse().ok()).unwrap_or(0);
        self.leds = match mode {
            "colour" => Config {
                mode: Mode::Colour,
                ..Config::default()
            },
            "game" => Config {
                mode: Mode::Colour,
                hue: Hue::Game,
                level: 2,
                ..Config::default()
            },
            "rose" => Config {
                mode: Mode::Colour,
                hue: Hue::Rose,
                level: 3,
                ..Config::default()
            },
            "battery" => Config {
                mode: Mode::Battery,
                ..Config::default()
            },
            "custom" | "custom-detail" => Config {
                mode: Mode::Custom,
                ..Config::default()
            },
            _ => Config::default(),
        };
        #[cfg(feature = "brick")]
        let supports_custom = pocket_ui::device::brick() && pocket_ui::brick_profile::board().is_none_or(|b| b.each_light());
        #[cfg(not(feature = "brick"))]
        let supports_custom = false;
        self.leds.normalize_for_board(supports_custom, false);
        #[cfg(feature = "brick")]
        {
            self.brick.detail = supports_custom && mode == "custom-detail";
        }
        let mut page = SettingsPage::Leds(row);
        for key in parts.next().unwrap_or_default().chars() {
            let b = match key {
                'u' => Button::Up,
                'd' => Button::Down,
                'l' => Button::Left,
                'r' => Button::Right,
                'a' => CONFIRM,
                'b' => CANCEL,
                _ => continue,
            };
            page = match page {
                SettingsPage::Leds(sel) => self.leds_input(sel, b).unwrap_or(page),
                other => other,
            };
        }
        self.settings_page = Some(page);
        true
    }
}
