//! Part of the pocket-ui binary: the App's side of `pocket_ui::leds` and `pocket_ui::led_ambient`.
//! Settings > LEDs (the lights around the sticks), live shelf/in-game cover & console ambient glow,
//! and Desk charge candlelight. The choice, scripts, and first start are in `src/leds.rs`.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use pocket_ui::gfx::Canvas;
use pocket_ui::led_ambient::{
    self, AmbientInputs, AmbientState, CacheLookup, CoverColorCache, Decision, FocusTarget,
};
use pocket_ui::leds::{self, Config, DeskLight, Hue, Job, Leds, Mode, LEVELS};
use pocket_ui::pad::Button;
use pocket_ui::palette::*;
use pocket_ui::text::Face;
use pocket_ui::touch::Area;

use super::{stripe, App, Item, SettingsPage, UserEvent, CANCEL, CONFIRM, NU_BTN_PAD, NU_PAD, NU_SMALL};

/// Which game's colour is current: a cover read for an earlier game is dropped.
static GAME_TURN: AtomicU64 = AtomicU64::new(0);

/// App-side state for debounced shelf ambient lighting and bounded cover colour caching.
pub(crate) struct AmbientUi {
    state: AmbientState,
    cache: CoverColorCache,
    turn: u64,
    in_flight: Option<(u64, PathBuf)>,
    decoded: Arc<Mutex<Option<(u64, PathBuf, u64, Option<u32>)>>>,
    hw_present: Option<bool>,
}

impl Default for AmbientUi {
    fn default() -> Self {
        Self::new()
    }
}

impl AmbientUi {
    pub(crate) fn new() -> Self {
        Self {
            state: AmbientState::new(),
            cache: CoverColorCache::new(),
            turn: 0,
            in_flight: None,
            decoded: Arc::new(Mutex::new(None)),
            hw_present: None,
        }
    }

    pub(crate) fn force_refresh(&mut self) {
        self.state.force_refresh();
    }

    fn hw_present(&mut self) -> bool {
        #[cfg(any(target_os = "android", target_os = "emscripten"))]
        {
            return false;
        }
        #[cfg(not(any(target_os = "android", target_os = "emscripten")))]
        {
            *self.hw_present.get_or_insert_with(|| Leds::system().present())
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Row {
    Mode,
    Colour,
    Brightness,
    DeskCandle,
}

impl Row {
    fn label(self) -> &'static str {
        match self {
            Row::Mode => "Lights",
            Row::Colour => "Colour",
            Row::Brightness => "Brightness",
            Row::DeskCandle => "Desk charge light",
        }
    }
}

/// Colour and brightness only mean something for one colour; Desk charge light shows whenever lights are not Off.
fn rows(c: &Config) -> &'static [Row] {
    match c.mode {
        Mode::Colour | Mode::Custom => &[Row::Mode, Row::Colour, Row::Brightness, Row::DeskCandle],
        Mode::Battery => &[Row::Mode, Row::DeskCandle],
        Mode::Off => &[Row::Mode],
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

    /// Whether a held Left/Right may step row `sel` again and again: a colour, level, Desk charge light, and Lights
    /// where it has three modes or more (Off and Colour alone would flicker). The Brick's page has rows of its own.
    pub(crate) fn leds_repeats_sideways(&self, sel: usize) -> bool {
        #[cfg(feature = "brick")]
        if pocket_ui::device::brick() {
            return self.brick_lights_repeats_sideways(sel);
        }
        let rows = rows(&self.leds);
        match rows.get(sel.min(rows.len() - 1)) {
            Some(Row::Mode) => Leds::system().kind().modes().len() >= 3,
            Some(Row::Colour | Row::Brightness | Row::DeskCandle) => true,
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
            Row::DeskCandle => self.leds.step_desk_light(step),
        }
        if self.leds != before {
            self.leds.save(&self.data_dir);
            self.ambient_leds.force_refresh();
            leds::apply_in_background(Job::Choice(self.leds));
        }
        Some(SettingsPage::Leds(sel))
    }

    /// A game starts: with Cover & console chosen, the lights take the main colour of the game's cover
    /// (falling back to the console's stripe colour) across Brick, Brick Pro, H700, SM8250, and RK3576.
    /// Reuses `Cabinet::colors` / `CoverColorCache` first (zero disk I/O), falling back to a bounded 128x128
    /// background decode on cache misses.
    pub(crate) fn leds_game_started(&mut self, system: &str, rom: &Path) {
        if !(matches!(self.leds.mode, Mode::Colour | Mode::Custom) && self.leds.hue == Hue::Game) {
            return;
        }
        if !self.ambient_leds.hw_present() {
            return;
        }
        let level = self.leds.level;
        let custom = self.leds.mode == Mode::Custom;
        let stripe_rgb = leds::unpack(stripe(system));
        let cover_path = match self.cabinet.cached_cover_file(rom) {
            Some(Some(p)) => Some(p.to_path_buf()),
            Some(None) => None,
            None => Some(pocket_ui::covers::active_cover_path(&self.data_dir, system, rom)),
        };
        let turn = GAME_TURN.fetch_add(1, Ordering::SeqCst) + 1;
        let Some(cover) = cover_path else {
            let rgb = leds::calm_ambient(stripe_rgb, None);
            leds::apply_in_background(Job::Ambient { level, rgb, custom, glide: false });
            return;
        };
        let art_rev = self.cabinet.art_rev();
        let cab_color = self.cabinet.cached_cover_color(&cover);
        match led_ambient::resolve_cached_cover_color(cab_color, &mut self.ambient_leds.cache, &cover, art_rev) {
            CacheLookup::Hit(Some(rgb_u32)) => {
                let rgb = leds::calm_ambient(leds::unpack(rgb_u32), Some(stripe_rgb));
                leds::apply_in_background(Job::Ambient { level, rgb, custom, glide: false });
            }
            CacheLookup::Hit(None) => {
                let rgb = leds::calm_ambient(stripe_rgb, None);
                leds::apply_in_background(Job::Ambient { level, rgb, custom, glide: false });
            }
            CacheLookup::Miss => {
                let medium = Some(pocket_ui::media::Medium::of(system).game());
                std::thread::spawn(move || {
                    let rgb = match led_ambient::extract_cover_color_bounded(&cover, medium) {
                        Some(c) => leds::calm_ambient(leds::unpack(c), Some(stripe_rgb)),
                        None => leds::calm_ambient(stripe_rgb, None),
                    };
                    // Drop stale results if the game ended or another game started while decoding.
                    if GAME_TURN.load(Ordering::SeqCst) == turn {
                        leds::apply_in_background(Job::Ambient { level, rgb, custom, glide: false });
                    }
                });
            }
        }
    }

    /// The game ended: restore shelf ambient colour (or warm fallback), and re-apply Brick Pro Off guard.
    pub(crate) fn leds_game_ended(&mut self) {
        GAME_TURN.fetch_add(1, Ordering::SeqCst);
        self.ambient_leds.force_refresh();
        if matches!(self.leds.mode, Mode::Colour | Mode::Custom) && self.leds.hue == Hue::Game {
            if self.ambient_leds.hw_present() {
                leds::apply_in_background(Job::Ambient {
                    level: self.leds.level,
                    rgb: leds::calm_ambient(Hue::Game.rgb(), None),
                    custom: self.leds.mode == Mode::Custom,
                    glide: false,
                });
            }
        }
        // The Brick Pro: Off is put on again after a game. Its firmware's input daemon raises the brightness files again on a key
        // press; the zones' effects at 0 keep them dark, and this writes both once more.
        #[cfg(feature = "brick")]
        if self.leds.mode == Mode::Off && pocket_ui::brick_profile::board().is_some_and(|b| b.leds() && !b.each_light()) {
            leds::apply_in_background(Job::Choice(self.leds));
        }
    }

    /// Immediate notification when Desk charge mode is entered or exited so candlelight starts or stops at once.
    pub(crate) fn leds_desk_charge_changed(&mut self, now: Instant) {
        #[cfg(feature = "brick")]
        {
            let _ = self.brick_leds_tick(now);
        }
        let _ = self.leds_ambient_tick(now);
    }

    /// Pure RAM resolution of the currently focused shelf, cabinet, card, or switcher target (zero disk I/O).
    fn ambient_focus_target(&self) -> Option<FocusTarget> {
        if let Some(open) = self.card.as_ref() {
            return Some(self.ambient_game_target(&open.system, &open.path));
        }
        if let Some(sw) = self.switcher.as_ref() {
            if let Some(e) = sw.entries.get(sw.sel) {
                return Some(self.ambient_game_target(&e.system, &e.path));
            }
        }
        if self.menu.is_some() || self.settings_page.is_some() || self.setup.is_some() {
            return None;
        }
        let item = self.items.get(self.sel).copied()?;
        if let Some((sys, _, rom)) = self.card_game(item) {
            return Some(self.ambient_game_target(&sys, &rom));
        }
        match item {
            Item::System(i) => self.systems.get(i).map(|sys| FocusTarget::Console {
                system: sys.name.clone(),
                stripe_rgb: leds::unpack(stripe(&sys.name)),
            }),
            _ => Some(FocusTarget::Neutral),
        }
    }

    fn ambient_game_target(&self, system: &str, rom: &Path) -> FocusTarget {
        let cover_path = match self.cabinet.cached_cover_file(rom) {
            Some(Some(p)) => Some(p.to_path_buf()),
            Some(None) => None,
            None => Some(pocket_ui::covers::active_cover_path(&self.data_dir, system, rom)),
        };
        FocusTarget::Game {
            system: system.to_string(),
            stripe_rgb: leds::unpack(stripe(system)),
            cover_path,
        }
    }

    /// Evaluates the central ambient & Desk charge candlelight state machine (`led_ambient::AmbientState`).
    /// Performs zero disk I/O and zero blocking work on the UI thread; returns the next wake instant when
    /// waiting on a 250 ms shelf debounce or a 4-second Linux candlelight step.
    pub(crate) fn leds_ambient_tick(&mut self, now: Instant) -> Option<Instant> {
        #[cfg(any(target_os = "android", target_os = "emscripten"))]
        {
            let _ = now;
            return None;
        }
        #[cfg(not(any(target_os = "android", target_os = "emscripten")))]
        {
            // Drain any finished bounded 128x128 background cover decode.
            if let Ok(mut slot) = self.ambient_leds.decoded.lock() {
                if let Some((done_turn, path, rev, color)) = slot.take() {
                    self.ambient_leds.cache.insert(path.clone(), rev, color);
                    if self.ambient_leds.in_flight.as_ref().is_some_and(|(t, _)| *t == done_turn) {
                        self.ambient_leds.in_flight = None;
                    }
                    if self.ambient_leds.state.focused_cover_path() == Some(path.as_path()) {
                        self.ambient_leds.state.force_refresh();
                    }
                }
            }

            let target = self.ambient_focus_target();
            self.ambient_leds.state.set_focus(target, now);

            let art_rev = self.cabinet.art_rev();
            let cover_lookup = self.ambient_leds.state.focused_cover_path().map(|cover_path| {
                let cab_color = self.cabinet.cached_cover_color(cover_path);
                led_ambient::resolve_cached_cover_color(cab_color, &mut self.ambient_leds.cache, cover_path, art_rev)
            });

            #[cfg(feature = "brick")]
            let (fn_leds_off, native_breath) = (self.brick.slider_overlay.leds_off, pocket_ui::device::brick());
            #[cfg(not(feature = "brick"))]
            let (fn_leds_off, native_breath) = (false, false);

            let inputs = AmbientInputs {
                cfg: self.leds,
                fn_leds_off,
                screen_dark: self.sleep.state() != pocket_ui::sleep::State::Awake,
                desk_charge_active: self.desk_dock.is_active(),
                game_running: self.running.is_some(),
                scrolling: self.held.is_some(),
                native_breath,
            };

            let out = self.ambient_leds.state.tick(now, inputs, cover_lookup);

            if !self.ambient_leds.hw_present() {
                return out.wake_at;
            }

            if out.needs_cover_decode {
                if let Some(cover_path) = self.ambient_leds.state.focused_cover_path().map(Path::to_path_buf) {
                    let already = self
                        .ambient_leds
                        .in_flight
                        .as_ref()
                        .is_some_and(|(_, p)| *p == cover_path);
                    if !already {
                        self.ambient_leds.turn = self.ambient_leds.turn.wrapping_add(1);
                        let turn = self.ambient_leds.turn;
                        self.ambient_leds.in_flight = Some((turn, cover_path.clone()));
                        let decoded = Arc::clone(&self.ambient_leds.decoded);
                        let proxy = self.proxy.clone();
                        let medium = match self.ambient_focus_target() {
                            Some(FocusTarget::Game { ref system, .. }) => Some(pocket_ui::media::Medium::of(system).game()),
                            _ => None,
                        };
                        std::thread::spawn(move || {
                            let color = led_ambient::extract_cover_color_bounded(&cover_path, medium);
                            if let Ok(mut slot) = decoded.lock() {
                                *slot = Some((turn, cover_path, art_rev, color));
                            }
                            let _ = proxy.send_event(UserEvent::AmbientCoverReady);
                        });
                    }
                }
            }

            // On Brick, `brick_leds_tick` owns FN blackout, sleep, Desk charge hardware breath, and saved restore.
            // `leds_ambient_tick` only emits `Job::Ambient` when `AmbientState` yields `Decision::SetRgb`.
            if native_breath {
                if let Decision::SetRgb { rgb, custom, glide } = out.decision {
                    leds::apply_in_background(Job::Ambient {
                        level: self.leds.level,
                        rgb,
                        custom,
                        glide,
                    });
                }
            } else {
                match out.decision {
                    Decision::Idle => {}
                    Decision::Off => leds::apply_in_background(Job::Dark),
                    Decision::SetRgb { rgb, custom, glide } => leds::apply_in_background(Job::Ambient {
                        level: self.leds.level,
                        rgb,
                        custom,
                        glide,
                    }),
                    Decision::Candlelight { step, .. } => leds::apply_in_background(Job::Candlelight { step }),
                    Decision::RestoreSaved => leds::apply_in_background(Job::Choice(self.leds)),
                }
            }

            out.wake_at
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
                Row::DeskCandle => cfg.desk_light.label().to_string(),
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
                Row::Mode | Row::DeskCandle => {}
            }
        }
        self.hits.list(sel, rows.len(), 0.0, row as f32);

        // What the selected row does, and a word when this machine has no such lights.
        let desc = match rows[sel] {
            Row::Mode => cfg.mode.blurb(),
            Row::Colour => cfg.hue.blurb(),
            Row::Brightness => "How bright both sticks glow.",
            Row::DeskCandle => cfg.desk_light.blurb(),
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

    /// `leds:<mode>:<row>[:<keys>]` for the screenshots: `off`, `colour` (blue), `game`, `candle`, `candle-off`,
    /// `rose`, `battery`, `custom`, `custom-detail`; the row to select; then keys pressed on the page (`u d l r a b`).
    pub(crate) fn leds_snapshot(&mut self, state: &str) -> bool {
        let Some(rest) = state.strip_prefix("leds") else { return false };
        let mut parts = rest.trim_start_matches(':').split(':');
        let mode = parts.next().unwrap_or_default();
        let default_row = match mode {
            "candle" | "candle-off" => 3,
            "game" => 1,
            _ => 0,
        };
        let row: usize = parts.next().and_then(|r| r.parse().ok()).unwrap_or(default_row);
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
            "candle" => Config {
                mode: Mode::Colour,
                hue: Hue::Game,
                level: 2,
                desk_light: DeskLight::Candlelight,
                ..Config::default()
            },
            "candle-off" => Config {
                mode: Mode::Colour,
                hue: Hue::Game,
                level: 2,
                desk_light: DeskLight::Off,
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
