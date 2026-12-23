//! Part of the pocket-ui binary: Settings > "Lights & buttons" on the Brick (docs/TRIMUI-BRICK-HW.md). One page with the lights
//! (off, colour, battery and charging), the F1 and F2 keys and the mute slider; "Each light" is one level down and sets the colour,
//! the effect and the brightness of the grips, the middle and the two F keys. Sensible defaults: dark lights, F1 quick save, F2
//! quick load, the slider mutes.

use pocket_ui::brick_hw::{Glow, LIGHT_NAMES};
use pocket_ui::gfx::Canvas;
use pocket_ui::leds::{self, Job, Mode, LEVELS};
use pocket_ui::pad::Button;
use pocket_ui::palette::*;
use pocket_ui::text::Face;
use pocket_ui::touch::Area;

use super::{App, SettingsPage, CANCEL, CONFIRM, NU_BTN_PAD, NU_PAD, NU_SMALL};

/// The page's title, and the name of its row in Settings > Controls on the Brick (`app_settings_groups::row_name`): row and page
/// carry the same words (the row said "LEDs" and opened "Lights & buttons").
pub(crate) const TITLE: &str = "Lights & buttons";

/// The short value of that row: "Lights off" while they are dark (the first start), else what the lights do (Battery, or the colour).
pub(crate) fn list_value(cfg: &leds::Config) -> &'static str {
    if pocket_ui::brick_profile::board().is_some_and(|b| b.fkeys() && !b.leds()) { return "F1 / F2"; }
    match cfg.mode {
        Mode::Off => "Lights off",
        _ => cfg.summary(),
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Row {
    Mode,
    Colour,
    Brightness,
    Each,
    DeskCandle,
    F1,
    F2,
    Slider,
    // one level down
    Light,
    LColour,
    LHue,
    LSat,
    LGlow,
    LSpeed,
    LBrightness,
}

impl Row {
    /// Whether a held Left/Right may step the row again and again: rows that walk a list of values (the mode, a colour,
    /// a level, Desk charge light, a key's action, the FN switch mode, which light). Custom LEDs opens a page.
    pub(crate) fn repeats_sideways(self) -> bool {
        match self {
            Row::Mode
            | Row::Colour
            | Row::Brightness
            | Row::DeskCandle
            | Row::F1
            | Row::F2
            | Row::Slider
            | Row::Light
            | Row::LColour
            | Row::LHue
            | Row::LSat
            | Row::LGlow
            | Row::LSpeed
            | Row::LBrightness => true,
            Row::Each => false,
        }
    }

    fn label(self) -> &'static str {
        match self {
            Row::Mode => "Lights",
            Row::Colour => "Colour",
            Row::Brightness => "Brightness",
            Row::Each => "Custom LEDs",
            Row::DeskCandle => "Desk charge light",
            Row::F1 => "F1 button",
            Row::F2 => "F2 button",
            Row::Slider => "FN switch",
            Row::Light => "Light",
            Row::LColour => "Colour",
            Row::LHue => "Hue",
            Row::LSat => "Saturation",
            Row::LGlow => "Effect",
            Row::LSpeed => "Speed",
            Row::LBrightness => "Brightness",
        }
    }
}

/// Colour and brightness only mean something for Colour and Custom; per-LED Custom LEDs shows only in Custom mode on
/// boards with individual lights (`Board::each_light`). One level down, a light's hue and saturation show only with its
/// own colour, its speed only with an effect that moves, and its colour rows not while it shows the battery.
pub(crate) fn rows(mode: Mode, detail: bool, light: &pocket_ui::brick_hw::LightPref) -> Vec<Row> {
    if pocket_ui::brick_profile::board().is_some_and(|b| b.fkeys() && !b.leds()) { return vec![Row::F1, Row::F2]; }
    if detail {
        let mut r = vec![Row::Light];
        if !matches!(light.glow, Glow::Battery | Glow::Rainbow) {
            r.push(Row::LColour);
            if light.use_own {
                r.extend([Row::LHue, Row::LSat]);
            }
        }
        r.push(Row::LGlow);
        if light.glow.animated() {
            r.push(Row::LSpeed);
        }
        r.push(Row::LBrightness);
        return r;
    }
    // Brick Pro drives all lights together (no Custom LEDs) and includes the gpio243 FN switch (`brick_profile::Board`).
    let board = pocket_ui::brick_profile::board();
    let mut r = vec![Row::Mode];
    if matches!(mode, Mode::Colour | Mode::Custom) {
        r.extend([Row::Colour, Row::Brightness]);
        if mode == Mode::Custom && board.is_none_or(|b| b.each_light()) {
            r.push(Row::Each);
        }
    }
    if mode != Mode::Off {
        r.push(Row::DeskCandle);
    }
    if board.is_none_or(|b| b.fkeys()) {
        r.extend([Row::F1, Row::F2]);
    }
    if board.is_none_or(|b| b.slider()) {
        r.push(Row::Slider);
    }
    r
}

impl App {
    /// Whether a held Left/Right may step row `sel` of the page as it shows now (`Row::repeats_sideways`).
    pub(crate) fn brick_lights_repeats_sideways(&self, sel: usize) -> bool {
        let detail = self.brick.detail && self.leds.mode == Mode::Custom;
        let rows = rows(self.leds.mode, detail, &self.brick.lights.zones[self.brick.light]);
        rows.get(sel.min(rows.len().saturating_sub(1))).is_some_and(|r| r.repeats_sideways())
    }

    pub(crate) fn brick_lights_input(&mut self, sel: usize, b: Button) -> Option<SettingsPage> {
        let detail = self.brick.detail && self.leds.mode == Mode::Custom;
        let rows = rows(self.leds.mode, detail, &self.brick.lights.zones[self.brick.light]);
        let sel = sel.min(rows.len() - 1);
        let step = match b {
            Button::Up => return Some(SettingsPage::Leds((sel + rows.len() - 1) % rows.len())),
            Button::Down => return Some(SettingsPage::Leds((sel + 1) % rows.len())),
            Button::Left => -1,
            Button::Right => 1,
            b if b == CONFIRM => 1,
            b if b == CANCEL && detail => {
                self.brick.detail = false;
                return Some(SettingsPage::Leds(rows_of_top_each()));
            }
            b if b == CANCEL => return Some(SettingsPage::List(super::app_settings_groups::leds_row())),
            _ => return Some(SettingsPage::Leds(sel)),
        };
        let (before, lights_before) = (self.leds, self.brick.lights);
        let n = self.brick.light;
        match rows[sel] {
            Row::Mode => {
                let has_custom = pocket_ui::brick_profile::board().is_none_or(|b| b.each_light());
                self.leds.step_brick_mode(step, has_custom);
            }
            Row::Colour => self.leds.step_hue(step),
            Row::Brightness if b == CONFIRM && self.leds.level == LEVELS.len() - 1 => self.leds.level = 0,
            Row::Brightness => self.leds.step_level(step),
            Row::Each => {
                self.brick.detail = true;
                return Some(SettingsPage::Leds(0));
            }
            Row::DeskCandle => self.leds.step_desk_light(step),
            Row::F1 | Row::F2 => {
                self.brick_key_step(if rows[sel] == Row::F1 { 1 } else { 2 }, step);
            }
            Row::Slider => {
                let has_leds = pocket_ui::brick_profile::board().is_none_or(|b| b.leds());
                self.brick.slider = self.brick.slider.next_for(has_leds, step);
                self.brick.slider.save(&self.data_dir);
                self.brick_slider_sync();
            }
            Row::Light => self.brick.light = (n as i32 + step).rem_euclid(LIGHT_NAMES.len() as i32) as usize,
            Row::LColour => self.brick.lights.zones[n].step_colour(step),
            Row::LHue => self.brick.lights.zones[n].step_own_hue(step),
            Row::LSat => self.brick.lights.zones[n].step_own_sat(step),
            Row::LGlow => self.brick.lights.zones[n].step_glow(step),
            Row::LSpeed => self.brick.lights.zones[n].step_speed(step),
            Row::LBrightness => self.brick.lights.zones[n].step_level(step),
        }
        if self.brick.lights != lights_before {
            self.brick.lights.save(&self.data_dir);
            pocket_ui::brick_hw::set_lights(self.brick.lights);
        }
        if self.leds != before || self.brick.lights != lights_before {
            self.leds.save(&self.data_dir);
            self.brick.invalidate_led_mask();
            self.ambient_leds.force_refresh();
            leds::apply_in_background(Job::Choice(self.leds));
        }
        Some(SettingsPage::Leds(sel))
    }

    fn brick_lights_value(&self, r: Row) -> String {
        let cfg = self.leds;
        let z = self.brick.lights.zones[self.brick.light];
        match r {
            Row::Mode => match cfg.mode {
                Mode::Off => "Off".into(),
                Mode::Colour => "Colour".into(),
                Mode::Battery => "Battery & charging".into(),
                Mode::Custom => "Custom".into(),
            },
            Row::Colour => cfg.hue.label().into(),
            Row::Brightness => cfg.brightness_label(),
            Row::Each => if self.brick.lights == Default::default() { "Like the rest >".into() } else { "Customised >".into() },
            Row::DeskCandle => cfg.desk_light.label().into(),
            Row::F1 => self.brick.keys.f1.label().into(),
            Row::F2 => self.brick.keys.f2.label().into(),
            Row::Slider => self.brick.slider.label().into(),
            Row::Light => LIGHT_NAMES[self.brick.light].into(),
            Row::LColour if z.use_own => "Own colour".into(),
            Row::LColour => z.hue.map_or("Like the rest", |h| h.label()).into(),
            Row::LHue => format!("{}°", z.own.hue),
            Row::LSat => format!("{}%", z.own.sat),
            Row::LSpeed => z.speed.label().into(),
            Row::LGlow => z.glow.label().into(),
            Row::LBrightness => z.level.map_or("Like the rest".to_string(), |l| format!("{}%", LEVELS[(l as usize).min(LEVELS.len() - 1)])),
        }
    }

    fn brick_lights_desc(&self, r: Row) -> (&'static str, Option<&'static str>) {
        match r {
            Row::Mode => (self.leds.mode.blurb(), None),
            Row::Colour => (self.leds.hue.blurb(), None),
            Row::Brightness => ("How bright the lights glow.", None),
            Row::Each => ("Colour, effect and brightness of the grips, the middle and the two F keys one by one. A: open.", None),
            Row::DeskCandle => (self.leds.desk_light.blurb(), None),
            Row::F1 => ("Shortcuts for all games; not game buttons. Choose their action here.", Some(self.brick.keys.f1.desc())),
            Row::F2 => ("Shortcuts for all games; not game buttons. Choose their action here.", Some(self.brick.keys.f2.desc())),
            Row::Slider => ("Temporary override while the side FN switch is down; flipping back restores your setting.", Some(self.brick.slider.desc())),
            Row::Light => ("Which light to set.", None),
            Row::LColour => ("Its own colour, or the one above. Own colour: pick the hue and the saturation below.", None),
            Row::LHue => ("Round the colour wheel: red, yellow, green, blue, violet and back.", None),
            Row::LSat => ("From pale to full colour.", None),
            Row::LGlow => ("Steady, breathing, fading, pulsing, a colour cycle, the battery and charger, or off; \"Like the rest\" follows the colour above.", None),
            Row::LSpeed => ("How fast it breathes, fades, pulses or cycles.", None),
            Row::LBrightness => ("Its own brightness, or the one above.", None),
        }
    }

    pub(crate) fn paint_brick_lights(&mut self, c: &mut Canvas, sel: usize) {
        c.clear(pal().void);
        let (pad, row, font) = (NU_PAD, pocket_ui::type_scale::row(66, 36), 36u32);
        let detail = self.brick.detail && self.leds.mode == Mode::Custom;
        self.sheet_header(c, if detail { "Custom LEDs" } else { TITLE });
        let (top, right) = (pocket_ui::kit::header_bottom(c.h) + 12, c.w - pad);
        let rows = rows(self.leds.mode, detail, &self.brick.lights.zones[self.brick.light]);
        let sel = sel.min(rows.len() - 1);
        const DESC_LINES: usize = 4;
        let step = pocket_ui::type_scale::line(NU_SMALL, 10);
        let foot = pocket_ui::kit::hint_bar_top(c.h) - 16 - (DESC_LINES as i32) * step;
        let visible = (((foot - 12 - top) / row).max(1) as usize).min(rows.len());
        let first = super::window_start(sel, visible, rows.len());
        for (i, r) in rows.iter().enumerate().skip(first).take(visible) {
            let y = top + (i - first) as i32 * row;
            self.hits.row(Area::new(pad, y, right - pad, row), i);
            let base = y + row / 2 + pocket_ui::type_scale::mid(font);
            let name = r.label();
            if i == sel {
                pocket_ui::kit::selection(c, pad, y, right - pad, row);
                self.text.draw(c, Face::Body, font, pad + NU_BTN_PAD, base, pal().ink, name);
            } else {
                self.text.draw(c, Face::Body, font, pad + NU_BTN_PAD, base, pal().text, name);
            }
            let value = self.brick_lights_value(*r);
            let value = if i == sel && *r != Row::Each { format!("‹ {value} ›") } else { value };
            let vx = right - NU_BTN_PAD;
            pocket_ui::kit::row_value(c, &mut self.text, font, vx, base, &value, i == sel);
            let vw = self.text.width(Face::Body, font, &value);
            let dot = match r {
                Row::Colour => Some(self.leds.hue.rgb()),
                Row::LColour | Row::LHue | Row::LSat if self.brick.lights.zones[self.brick.light].use_own => Some(self.brick.lights.zones[self.brick.light].own.rgb()),
                Row::LColour => self.brick.lights.zones[self.brick.light].hue.map(|h| h.rgb()),
                _ => None,
            };
            if let Some((cr, cg, cb)) = dot {
                let d = 28;
                c.round_rect(vx - vw - 20 - d, base - d + 4, d, d, d / 2, (cr as u32) << 16 | (cg as u32) << 8 | cb as u32);
            }
        }
        pocket_ui::kit::scrollbar(c, top, visible as i32 * row, first, visible, rows.len());
        self.hits.list(sel, rows.len(), 0.0, row as f32);

        let (lead, detail_desc) = self.brick_lights_desc(rows[sel]);
        let (left, desc_w) = (pad + NU_BTN_PAD, c.w - 2 * (pad + NU_BTN_PAD));
        let mut lines = self.text.wrap_prose_at_most(Face::Body, NU_SMALL, lead, desc_w, DESC_LINES);
        let lead_len = lines.len();
        if let Some(extra) = detail_desc {
            let room = DESC_LINES.saturating_sub(lines.len());
            if room > 0 {
                lines.extend(self.text.wrap_prose_at_most(Face::Body, NU_SMALL, extra, desc_w, room));
            }
        }
        let mut y = foot + pocket_ui::type_scale::px(NU_SMALL) as i32;
        for (idx, line) in lines.iter().enumerate() {
            let color = if idx >= lead_len { pal().quiet } else { pal().text };
            self.text.draw(c, Face::Body, NU_SMALL, left, y, color, line);
            y += step;
        }
        let _ = Glow::Same;
        self.nu_hints(c, &[("B", "Back"), ("A", if rows[sel] == Row::Each { "Open" } else { "Next" }), ("< >", "Change")]);
    }
}

/// The row "Custom LEDs" has on the page it was opened from (Custom mode: Lights, Colour, Brightness, Custom LEDs).
fn rows_of_top_each() -> usize {
    3
}

#[cfg(test)]
mod tests {
    use super::*;

    /// How many different values three steps each way of row `r` pass through, from the defaults (the step
    /// `brick_lights_input` makes); None for a row that opens a page.
    fn values_in_three_steps(r: Row) -> Option<usize> {
        use pocket_ui::brick_hw::{FKey, LightPref, Slider};
        fn distinct<T: PartialEq + Copy>(start: T, step: impl Fn(T, i32) -> T) -> usize {
            let mut seen = vec![start];
            for delta in [1, -1] {
                let mut v = start;
                for _ in 0..3 {
                    v = step(v, delta);
                    if !seen.contains(&v) {
                        seen.push(v);
                    }
                }
            }
            seen.len()
        }
        let cfg = leds::Config::default();
        let zone = LightPref { use_own: true, glow: Glow::Breathe, ..LightPref::default() };
        let z = |f: fn(&mut LightPref, i32)| distinct(zone, move |mut z, d| { f(&mut z, d); z });
        Some(match r {
            Row::Each => return None,
            Row::Mode => distinct(cfg, |mut c, d| { c.step_brick_mode(d, true); c }),
            Row::Colour => distinct(cfg, |mut c, d| { c.step_hue(d); c }),
            Row::Brightness => distinct(cfg, |mut c, d| { c.step_level(d); c }),
            Row::DeskCandle => distinct(cfg, |mut c, d| { c.step_desk_light(d); c }),
            Row::F1 | Row::F2 => distinct(FKey::Save, FKey::next),
            Row::Slider => distinct(Slider::Mute, Slider::next),
            Row::Light => distinct(0usize, |n, d| (n as i32 + d).rem_euclid(LIGHT_NAMES.len() as i32) as usize),
            Row::LColour => z(LightPref::step_colour),
            Row::LHue => z(LightPref::step_own_hue),
            Row::LSat => z(LightPref::step_own_sat),
            Row::LGlow => z(LightPref::step_glow),
            Row::LSpeed => z(LightPref::step_speed),
            Row::LBrightness => z(LightPref::step_level),
        })
    }

    /// A held Left/Right on the Brick's Lights & buttons page repeats every row that walks three values or more
    /// (including the 5-mode FN switch); Custom LEDs opens the page under it and never repeats.
    #[test]
    fn held_sideways_repeats_only_rows_with_many_values_never_the_slider_switch() {
        let own = pocket_ui::brick_hw::LightPref { use_own: true, glow: Glow::Breathe, ..Default::default() };
        let mut all = Vec::new();
        for (mode, detail) in [(Mode::Off, false), (Mode::Colour, false), (Mode::Battery, false), (Mode::Custom, false), (Mode::Custom, true)] {
            all.extend(rows(mode, detail, &own));
        }
        assert!(all.contains(&Row::Slider) && all.contains(&Row::Each), "the page shows both FN switch and Custom LEDs");
        for r in all {
            match values_in_three_steps(r) {
                None => assert!(!r.repeats_sideways(), "{r:?} opens a page: never repeats"),
                Some(n) => assert_eq!(r.repeats_sideways(), n >= 3, "{r:?}: {n} values in three steps"),
            }
        }
        assert!(Row::Slider.repeats_sideways(), "the 5-mode FN switch row repeats cleanly");
        assert!(!Row::Each.repeats_sideways(), "Custom LEDs opens a page and never repeats");
    }

    #[test]
    fn colour_mode_hides_per_led_rows_and_custom_reveals_them() {
        let light = pocket_ui::brick_hw::LightPref::default();
        let off = rows(Mode::Off, false, &light);
        assert_eq!(off, [Row::Mode, Row::F1, Row::F2, Row::Slider]);
        let battery = rows(Mode::Battery, false, &light);
        assert_eq!(battery, [Row::Mode, Row::DeskCandle, Row::F1, Row::F2, Row::Slider]);
        let colour = rows(Mode::Colour, false, &light);
        assert_eq!(colour, [Row::Mode, Row::Colour, Row::Brightness, Row::DeskCandle, Row::F1, Row::F2, Row::Slider]);
        assert!(!colour.contains(&Row::Each), "Colour stays cozy without per-LED Custom LEDs");
        let custom = rows(Mode::Custom, false, &light);
        assert_eq!(custom, [Row::Mode, Row::Colour, Row::Brightness, Row::Each, Row::DeskCandle, Row::F1, Row::F2, Row::Slider]);
        assert_eq!(custom[rows_of_top_each()], Row::Each);
        let detail = rows(Mode::Custom, true, &light);
        assert!(detail.contains(&Row::Light) && detail.contains(&Row::LGlow) && detail.contains(&Row::LBrightness));
    }
}
