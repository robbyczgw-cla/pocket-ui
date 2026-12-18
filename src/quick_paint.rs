//! Painting of `Sys`: the quick settings panel, the time pages, the OSD and the colour tint.
//! Same row style as the Settings list and the pause menu (see `paint_settings` in main.rs).

use std::time::Instant;

use crate::audio_route::Sound;
use crate::clock_check::{self, Clock};
use crate::gfx::Canvas;
use crate::manual_time::{self, Picker};
use crate::osd;
use crate::palette::*;
use crate::power_menu::{self, Choice};
use crate::quick::*;
use crate::pad::Button;
use crate::quick_profiles::Which;
use crate::system_ctl::NtpState;
use crate::touch::Area;

use crate::text::{Face, Text};
use crate::timezone;

/// Quick settings › All apps' line (Android, on the shelf).
pub const APPS_HELP: &str = "Every app on this device, to open with the pad. Y puts one on the Ports & apps shelf.";

const PAD: i32 = 30;
const PILL: i32 = 90;
const BTN_PAD: i32 = 36;
const FONT: u32 = 36;
const SMALL: u32 = 30;
/// A row's note (`RowView::note`).
const NOTE: u32 = 26;
/// The power menu's selected row: the label's paper, as in the pause menu and Settings (the panel is dark in both
/// appearances).
const NAME_PILL: u32 = crate::palette::DARK.select;

/// A row: 66 px around `FONT`, taller with Settings → Text size (`type_scale`).
fn row() -> i32 {
    crate::type_scale::row(66, FONT)
}

/// The RomM games row's value: Show games as the RomM page names it.
fn romm_games_value(games: Option<crate::romm_shelf::Games>) -> &'static str {
    match games {
        Some(crate::romm_shelf::Games::Downloaded) => "Downloaded",
        _ => "All",
    }
}

/// The explanation under the RomM games row: the RomM page's line for Show games.
fn romm_games_line(games: Option<crate::romm_shelf::Games>) -> &'static str {
    match games {
        Some(crate::romm_shelf::Games::Downloaded) => crate::romm_page::SHOW_DOWNLOADED_LINE,
        _ => crate::romm_page::SHOW_ALL_LINE,
    }
}

/// The explanation under the Night light row in Quick settings (backend-aware like `app_night_light`).
fn night_light_line(mode: crate::night_light::Mode, backend: crate::display::Backend) -> &'static str {
    match mode {
        crate::night_light::Mode::Off => "Off: normal screen colours. Press A or Left/Right for On or Scheduled.",
        crate::night_light::Mode::On if backend == crate::display::Backend::Soft => {
            "On: warmer, low-blue tint in menus and pocket-core games. Strength: Settings › Screen & sound › Night light."
        }
        crate::night_light::Mode::On => "On: warmer, low-blue tint in menus and games. Strength: Settings › Screen & sound › Night light.",
        crate::night_light::Mode::Scheduled => "Scheduled: warmer colours each evening. Hours and strength: Settings › Screen & sound › Night light.",
    }
}

/// The Volume row's value: "45 %"; "Muted" at 0; "5 %, muted" while the output is muted at a level (Left/Right still
/// move the level, which shows).
pub fn volume_label(vol: u8, muted: bool) -> String {
    match (vol, muted) {
        (0, _) => "Muted".to_string(),
        (v, true) => format!("{v}%, muted"),
        (v, false) => format!("{v}%"),
    }
}

/// The Volume row's note: where the sound goes. "…" before the first look; a Bluetooth device's name is cut short to
/// keep the row's value and bar in place (the Bluetooth page has the full name).
pub fn sound_label(sound: Option<&Sound>) -> String {
    const NAME_MAX: usize = 14;
    match sound {
        None => NOT_YET.to_string(),
        Some(Sound::Speaker) => "Speaker".to_string(),
        Some(Sound::Headphones) => "Headphones".to_string(),
        Some(Sound::Usb) => "USB audio".to_string(),
        Some(Sound::Hdmi) => "HDMI".to_string(),
        Some(Sound::Bluetooth(None)) => "Bluetooth".to_string(),
        Some(Sound::Bluetooth(Some(name))) => {
            let name = name.trim();
            if name.chars().count() > NAME_MAX {
                format!("Bluetooth: {}…", name.chars().take(NAME_MAX - 1).collect::<String>().trim_end())
            } else {
                format!("Bluetooth: {name}")
            }
        }
        Some(Sound::Unknown) => "Output unknown".to_string(),
    }
}

/// Local time as "13:28" (zone changes show at once: `tzset` re-reads /etc/localtime).
pub fn clock() -> String {
    let tm = local_tm();
    format!("{:02}:{:02}", tm.tm_hour, tm.tm_min)
}

fn local_tm() -> libc::tm {
    local_tm_at(crate::status_corner::unix_now().unwrap_or(0))
}

fn local_tm_at(unix: i64) -> libc::tm {
    let now = unix as libc::time_t;
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    // SAFETY: tzset and localtime_r only touch libc's own state and the struct we hand in.
    unsafe {
        crate::timezone::tzset();
        libc::localtime_r(&now, &mut tm);
    }
    tm
}

/// "Wed 21 Oct 2026", of the real time or of a given one (a snapshot of a wrong clock).
fn date_label_at(unix: Option<i64>) -> String {
    const DAYS: [&str; 7] = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];
    const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
    let tm = unix.map_or_else(local_tm, local_tm_at);
    format!(
        "{} {} {} {}",
        DAYS[tm.tm_wday.rem_euclid(7) as usize],
        tm.tm_mday,
        MONTHS[tm.tm_mon.rem_euclid(12) as usize],
        tm.tm_year + 1900
    )
}

/// "17:42" in a zone `offset` seconds east of UTC.
fn clock_at(unix: i64, offset: i32) -> String {
    timezone::clock_at(unix, offset)
}

fn window_start(sel: usize, visible: usize, len: usize) -> usize {
    if len <= visible {
        0
    } else {
        sel.saturating_sub(visible / 2).min(len - visible)
    }
}

struct RowView {
    name: String,
    value: String,
    /// Small and quieter, left of the value: what the value is for, or what the game runs with instead.
    note: Option<String>,
    /// Left/Right change the value: arrows round it while selected, each a button for a finger.
    arrows: bool,
    /// The note says the game keeps a choice of its own: it stands out.
    note_own: bool,
    /// A level bar left of the value: (0..=1, centred).
    bar: Option<(f32, bool)>,
    /// A dot before the name: the current choice.
    current: bool,
    /// Space before the row, for groups.
    gap: i32,
    dim: bool,
}

impl RowView {
    fn new(name: impl Into<String>, value: impl Into<String>) -> Self {
        RowView {
            name: name.into(),
            value: value.into(),
            note: None,
            arrows: false,
            note_own: false,
            bar: None,
            current: false,
            gap: 0,
            dim: false,
        }
    }
}

impl Sys {
    /// Draws whatever `Sys` has on screen over what `main` painted, then applies the soft colour tint.
    /// `tint`: false while the pause menu shows a captured game frame (it is tinted already).
    pub fn paint(&mut self, c: &mut Canvas, text: &mut Text, tint: bool) {
        self.hits.clear();
        // A wide screen's rows and type are larger (`type_scale::wide_page`), as Settings' are.
        let wide = crate::type_scale::panel(crate::type_scale::wide_page(c.w, c.h));
        match &self.screen {
            Screen::Closed => {}
            Screen::Quick { .. } if self.over_game => crate::palette::scoped(0, || self.paint_quick(c, text)),
            Screen::Quick { .. } => self.paint_quick(c, text),
            Screen::Time(_) => self.paint_time(c, text),
            // A panel over whatever is behind it, the game included: dark in both appearances. Opened from the quick
            // settings' Power… row, those stay visible under it (not touchable: the menu's map replaces theirs).
            Screen::Power(_) => {
                self.paint_under_power(c, text);
                self.hits.clear();
                crate::text::boxes::covered();
                crate::palette::scoped(0, || self.paint_power(c, text))
            }
        }
        drop(wide);
        if let Some(osd) = &self.osd {
            osd.paint(c, text);
        }
        if let Some((msg, _)) = &self.message {
            let w = text.width(Face::Body, SMALL, msg) + 2 * BTN_PAD;
            let y = crate::kit::hint_bar_top(c.h) - 100;
            crate::retro::pill(c, (c.w - w) / 2, y, w, 64, 32, 0x262626);
            text.draw(c, Face::Body, SMALL, (c.w - w) / 2 + BTN_PAD, y + 32 + crate::type_scale::mid(SMALL), 0xffffff, msg);
        }
        if let Some((msg, at)) = &self.toast {
            // Comes down into place and fades in and out (`motion::paint_toast`).
            let w = text.width(Face::Body, 28, msg) + 48;
            crate::motion::paint_toast(c, *at, Instant::now(), Some(TOAST_FOR), (c.w / 2 - w / 2, 36, w, 52), 20.0, |c, dy| {
                crate::retro::pill(c, c.w / 2 - w / 2, 36 + dy, w, 52, 26, KEYCAP);
                text.draw(c, Face::Body, 28, c.w / 2 - w / 2 + 24, 72 + dy, CHALK, msg);
            });
        }
        let tinting = tint && self.look.soft && (self.look.warmth != 0 || self.look.night != 0 || self.look.dim != 0);
        // On the Brick's GPU when pocket-fb draws with it (`brick_gpu::tint`), none there when this frame has none.
        #[cfg(feature = "brick")]
        if crate::brick_gpu::tint(if tinting { self.look.multipliers() } else { crate::brick_gl::NO_GAIN }) {
            return;
        }
        if tinting {
            // A colour per pixel: the screen's pixels as they are, painted natively or not.
            self.look.apply_soft(c.pixels_mut());
        }
    }

    /// The quick settings under a power menu opened from them, painted as they were.
    fn paint_under_power(&mut self, c: &mut Canvas, text: &mut Text) {
        let Screen::Power(m) = &mut self.screen else { return };
        if !matches!(*m.under, Screen::Quick { .. }) {
            return;
        }
        let under = std::mem::replace(&mut *m.under, Screen::Closed);
        let Screen::Power(menu) = std::mem::replace(&mut self.screen, under) else { return };
        if self.over_game {
            crate::palette::scoped(0, || self.paint_quick(c, text));
        } else {
            self.paint_quick(c, text);
        }
        let mut menu = menu;
        *menu.under = std::mem::replace(&mut self.screen, Screen::Closed);
        self.screen = Screen::Power(menu);
    }

    fn header(&mut self, c: &mut Canvas, text: &mut Text, title: &str) {
        // Over a paused game the game stays visible behind the panel (`Sys::open_quick_over_game`).
        if !self.over_game {
            c.clear(pal().void);
        }
        // For the snapshot checks of Settings → Text size: the page behind is gone or under the panel.
        crate::text::boxes::covered();
        // The status corner in a pill, as on Settings: time, Wi-Fi while connected, battery, from memory (the App marks
        // the frame as one with the corner, `app_status_corner`). The title gives way to it.
        let pill = crate::status_corner::Pill { right: c.w - PAD, top: crate::kit::header_top(c.h), h: crate::kit::header_pill(c.h), px: SMALL, pad: BTN_PAD };
        let left = pill.paint(c, text, &crate::status_corner::Corner::now(), pal().pill, pal().soft);
        let title = text.fit(Face::Title, 50, title, left - 24 - (PAD + BTN_PAD));
        text.draw(c, Face::Title, 50, PAD + BTN_PAD, crate::kit::header_title(c.h), pal().chalk, &title);
    }

    /// The rows, and where a finger can tap them (`hits`: a row selects it, the selected one is A, its arrows are
    /// Left and Right).
    fn paint_rows(&mut self, c: &mut Canvas, text: &mut Text, top: i32, rows: &[RowView], sel: usize, bottom: i32) {
        let right = c.w - PAD;
        let total: i32 = rows.iter().map(|r| row() + r.gap).sum();
        let mut visible = rows.len();
        // Long lists scroll in a window that keeps the selection near the middle.
        let room = bottom - top;
        let mut first = 0;
        if total > room {
            visible = ((room / row()).max(3) as usize).min(rows.len());
            first = window_start(sel, visible, rows.len());
            // The gaps between the groups count too: a window of whole rows that ran past `bottom` loses rows until it
            // fits (at least three).
            let height = |first: usize, visible: usize| rows[first..first + visible].iter().enumerate().map(|(k, r)| row() + if k > 0 { r.gap } else { 0 }).sum::<i32>();
            while visible > 3 && height(first, visible) > room {
                visible -= 1;
                first = window_start(sel, visible, rows.len());
            }
        }
        let mut y = top;
        for (i, r) in rows.iter().enumerate().skip(first).take(visible) {
            if i != first {
                y += r.gap;
            }
            let base = y + row() / 2 + crate::type_scale::mid(FONT);
            let selected = i == sel;
            self.hits.row(Area::new(PAD, y, right - PAD, row()), i);
            crate::nav_probe::row(c, (PAD, y, right - PAD, row()));
            let value = if selected && r.arrows { format!("‹ {} ›", r.value) } else { r.value.clone() };
            let value_w = if value.is_empty() { 0 } else { text.width(Face::Body, FONT, &value) };
            let note_w = r.note.as_ref().map_or(0, |n| text.width(Face::Body, NOTE, n) + 24);
            let bar_w = if r.bar.is_some() { 300 } else { 0 };
            let reserve = if value_w > 0 { value_w + 24 } else { 0 } + note_w + if bar_w > 0 { bar_w + 24 } else { 0 };
            let name = text.fit(Face::Body, FONT, &r.name, right - PAD - 2 * BTN_PAD - reserve - if r.current { 30 } else { 0 });
            let dot = if r.current { 30 } else { 0 };
            let (fg, name_fg) = if selected {
                (pal().ink, pal().ink)
            } else {
                (if r.dim { pal().dust } else { pal().text }, if r.dim { pal().dust } else { pal().text })
            };
            if selected {
                crate::kit::selection(c, PAD, y, right - PAD, row());
            }
            if r.current {
                c.disc(PAD + BTN_PAD + 8, y + row() / 2, 7, if selected { pal().ink } else { pal().text });
            }
            text.draw(c, Face::Body, FONT, PAD + BTN_PAD + dot, base, name_fg, &name);
            let mut vx = right - BTN_PAD;
            if value_w > 0 {
                if selected || !r.dim {
                    crate::kit::row_value(c, text, FONT, vx, base, &value, selected);
                } else {
                    text.draw_right(c, Face::Body, FONT, vx, base, fg, &value);
                }
                if selected && r.arrows {
                    let aw = text.width(Face::Body, FONT, "‹ ") + 24;
                    self.hits.button(Area::new(vx - value_w - 24, y, aw, row()), Button::Left);
                    self.hits.button(Area::new(vx - aw + 24, y, aw, row()), Button::Right);
                }
                vx -= value_w + 24;
            }
            if let Some(n) = &r.note {
                // On the selected row's paper orange would be hard to read: the footer says it there.
                let color = match (r.note_own, selected) {
                    (_, true) => pal().label_dust,
                    (true, false) => pal().amber,
                    (false, false) => pal().dust,
                };
                text.draw_right(c, Face::Body, NOTE, vx, base - 2, color, n);
                vx -= note_w;
            }
            if let Some((frac, centered)) = r.bar {
                let (fill, track) = if selected { (pal().ink, pal().band) } else { (pal().pick(LABEL, 0x5e5a53), pal().pick(0x3c3a37, 0xd6d0c4)) };
                osd::paint_bar(c, vx - bar_w, y + row() / 2, bar_w, frac, centered, fill, track);
            }
            y += row();
        }
        self.hits.list(sel, rows.len(), 0.0, row() as f32);
        if rows.len() > visible {
            let track = visible as i32 * row();
            crate::kit::scrollbar(c, top, track, first, visible, rows.len());
        }
    }

    /// The explanation of the selected row, centred above the bottom edge (at most four lines).
    /// The explanation and the hints, as on every Settings page (`kit::footer`).
    fn footer(&mut self, c: &mut Canvas, text: &mut Text, hints: &[(&str, &str)], desc: &str, color: u32) {
        crate::kit::footer(c, text, &mut self.hits, hints, desc, 4, color);
    }

    /// Button hints in a dark pill at the bottom right (`kit::pill_hints`, as `nu_hints` in main.rs).
    fn hints(&mut self, c: &mut Canvas, text: &mut Text, hints: &[(&str, &str)]) {
        crate::kit::pill_hints(c, text, &mut self.hits, hints);
    }

    fn paint_quick(&mut self, c: &mut Canvas, text: &mut Text) {
        let now = std::time::Instant::now();
        let Screen::Quick { sel } = &self.screen else { return };
        let sel = *sel;
        self.header(c, text, "Quick settings");
        let rows = self.rows();
        // No row at all (Android before it answers for either level): the header only, never a row that isn't there.
        if rows.is_empty() {
            return;
        }
        let sel = sel.min(rows.len() - 1);
        let mut views = Vec::new();
        for (i, row) in rows.iter().enumerate() {
            let profile = |w: Which| {
                let mut v = RowView::new(if w == Which::Performance { Row::Performance.label() } else { Row::Fan.label() }, self.profiles.value(w));
                v.note = self.profiles.note(w);
                v.note_own = self.profiles.overridden(w);
                v.arrows = self.profiles.available(w);
                v.dim = !self.profiles.available(w);
                v
            };
            let mut v = match row {
                // From memory only (`Sys::view`, the background's look): "…" until the first look is in.
                Row::Brightness => {
                    let b = self.brightness_now(now);
                    let mut v = RowView::new(Row::Brightness.label(), self.level_label(Row::Brightness, now));
                    v.bar = Some((if self.look.dim > 0 { 0.0 } else { b.unwrap_or(0) as f32 / 100.0 }, false));
                    v
                }
                Row::Volume => {
                    let vol = self.volume_now(now);
                    let mut v = RowView::new(Row::Volume.label(), self.level_label(Row::Volume, now));
                    let muted = self.view.muted == Some(true) || vol == Some(0);
                    let frac = if !muted && self.night_volume > 0 {
                        crate::volume_steps::night_frac(self.night_volume)
                    } else {
                        vol.unwrap_or(0) as f32 / 100.0
                    };
                    v.bar = Some((frac, false));
                    v.note = Some(sound_label(self.view.sound.as_ref()));
                    v
                }
                Row::NightLight => RowView::new(Row::NightLight.label(), self.night_prefs.summary()),
                Row::Wifi => RowView::new(Row::Wifi.label(), self.switch_value(self.view.busy_wifi, self.view.wifi)),
                Row::Bluetooth => RowView::new(Row::Bluetooth.label(), self.switch_value(self.view.busy_bt, self.view.bluetooth)),
                // A page over the panel: its angle, as every row that opens a page (0.5.1).
                Row::Power => RowView::new(Row::Power.label(), ">"),
                Row::Performance => profile(Which::Performance),
                Row::Fan => profile(Which::Fan),
                Row::RommGames => RowView::new(Row::RommGames.label(), romm_games_value(self.romm_games)),
                Row::RommDownload => RowView::new(
                    Row::RommDownload.label(),
                    self.romm_download.as_ref().map(|(label, _)| format!("{label} >")).unwrap_or_else(|| ">".into()),
                ),
                Row::BackToEs => RowView::new(Row::BackToEs.label(), ""),
                Row::Apps => RowView::new(Row::Apps.label(), ">"),
            };
            if i > 0 && matches!(row, Row::Wifi | Row::Performance | Row::Power | Row::BackToEs | Row::Apps) {
                v.gap = 18;
            }
            // The levels and the switches change with Left/Right: ‹ › round the selected one's value, as in Settings.
            if matches!(row, Row::Brightness | Row::Volume | Row::NightLight | Row::Wifi | Row::Bluetooth | Row::RommGames) {
                v.arrows = true;
            }
            views.push(v);
        }
        let top = crate::kit::header_bottom(c.h) + 12;
        let (desc, color) = match rows[sel] {
            Row::Brightness | Row::Volume => (level_line(rows[sel], crate::device::android_profile()).to_string(), pal().text),
            Row::NightLight => (night_light_line(self.night_prefs.mode, self.backend).to_string(), pal().text),
            // A switch that did not work says so here, in the alert colour, until the next try or the panel closes.
            Row::Wifi if self.wifi_failed.is_some() => (self.wifi_failed.as_ref().map_or(String::new(), |n| n.line(false).to_string()), pal().alert),
            Row::Wifi => ("Press A to toggle Wi-Fi. File sharing and updates need Wi-Fi on.".to_string(), pal().text),
            Row::Bluetooth => ("Press A to toggle Bluetooth for wireless pads and headphones.".to_string(), pal().text),
            Row::Performance => (self.profiles.desc(Which::Performance), pal().text),
            Row::Fan => (self.profiles.desc(Which::Fan), pal().text),
            Row::RommGames => (romm_games_line(self.romm_games).to_string(), pal().text),
            Row::RommDownload => (
                if self.romm_download.as_ref().is_some_and(|(_, active)| *active) {
                    "A RomM download is running. Press A to view progress or stop it.".to_string()
                } else {
                    "Download every RomM game on this shelf without starting them.".to_string()
                },
                pal().text,
            ),
            Row::Power if self.ram_booted() => (
                "Sleep, Restart, Power off. Note: booted from a PC, so Restart returns to Android.".to_string(),
                pal().alert,
            ),
            Row::Power => ("Sleep, Restart, Power off and Restart pocket-ui.".to_string(), pal().text),
            Row::BackToEs => (crate::rescue::BACK_QUICK_HELP.to_string(), pal().text),
            Row::Apps => (APPS_HELP.to_string(), pal().text),
        };
        let hints: &[(&str, &str)] = match rows[sel] {
            Row::Brightness | Row::Volume => &[("< >", "Change"), ("B", "Close")],
            // A dimmed profile row (not available here) changes with no key: none offered (the navigation explorer, 2026-11-07).
            Row::Performance if !self.profiles.available(Which::Performance) => &[("B", "Close")],
            Row::Fan if !self.profiles.available(Which::Fan) => &[("B", "Close")],
            Row::NightLight | Row::Performance | Row::Fan | Row::RommGames => &[("< >", "Change"), ("B", "Close"), ("A", "Next")],
            _ => &[("B", "Close"), ("A", "Choose")],
        };
        // The rows stop over the explanation as it stands (up to four lines beside the hints): a fixed 140 lines over the
        // hint bar let the list run into a long one (Portuguese "Até que velocidade o …" under "Energia…" at 1024x768,
        // where the shorter header gave the rows their full height, 0.6 pre-release).
        let pill_x = if hints.is_empty() { c.w - PAD } else { c.w - PAD - crate::kit::pill_width(text, (c.w, c.h), hints) };
        let (desc_top, _) = crate::kit::footer_top(text, &desc, c.w, c.h, pill_x, 4);
        self.paint_rows(c, text, top, &views, sel, (crate::kit::hint_bar_top(c.h) - 140).min(desc_top - 12));
        // The explanation beside the hints or over them, left aligned, as on every Settings page (`kit::footer`).
        crate::kit::footer(c, text, &mut self.hits, hints, &desc, 4, color);
    }

    /// The power menu: a panel in the middle over whatever is behind it, dimmed. The battery at the top right (the
    /// level alone, "Charging" under it on the charger); each entry with its drawn mark, its name and a line of what
    /// it does under it (`Choice::hint`). Where the device can't restart into the boot menu, the way to Android is
    /// written under the list instead.
    fn paint_power(&mut self, c: &mut Canvas, text: &mut Text) {
        let Some(menu) = self.power_menu() else { return };
        let (choices, ctx, battery, armed) = (menu.choices.clone(), menu.ctx, menu.battery.clone(), menu.armed);
        let sel = menu.sel.min(choices.len().saturating_sub(1));
        // The power key held in the menu: the selected entry's line says what letting go does (`Sys::power_key`).
        let line = |i: usize, ch: Choice| if armed && i == sel { power_menu::HELD_HINT } else { ch.hint(ctx) };
        c.fade(200);

        const HINT_SIZE: u32 = 26;
        const LEVEL: u32 = 37;
        const MARK_W: i32 = 64;
        // The marks grow as the names beside them (Settings → Text size, a screen's density): drawn at fixed pixels they
        // stood a size small beside Large names.
        let mark_k = (crate::type_scale::px(FONT) as f32 / FONT as f32).max(1.0);
        let mark_w = (MARK_W as f32 * mark_k).round() as i32;
        let (top_h, hint_h) = (crate::type_scale::row(60, FONT), crate::type_scale::line(HINT_SIZE, 14));
        let row_h = top_h + hint_h;
        // 960 wide, or as wide as the longest choice's line needs (Large text's Sleep line) where the screen has the room.
        let longest = choices.iter().map(|ch| text.width(Face::Body, HINT_SIZE, ch.hint(ctx))).max().unwrap_or(0);
        let panel_w = (longest + 28 + mark_w + 10 + BTN_PAD / 2).max(960).min(c.w - 2 * PAD);
        let inner_w = panel_w - 2 * BTN_PAD;
        // Restart pocket-ui: Kids Mode).
        let brick = { #[cfg(feature = "brick")] { crate::device::brick() } #[cfg(not(feature = "brick"))] { false } };
        let mut note: Vec<String> = if choices.contains(&Choice::BootMenu) || !choices.contains(&Choice::RestartUi) || brick || !crate::device::current().android_beside() {
            Vec::new()
        } else {
            text.wrap_prose(Face::Body, HINT_SIZE, power_menu::NO_BOOT_MENU_HINT, inner_w)
        };
        let title_h = 112 + crate::type_scale::grow(50);
        let note_step = crate::type_scale::line(HINT_SIZE, 10);
        let note_h = |note: &[String]| if note.is_empty() { 0 } else { 28 + note.len() as i32 * note_step };
        // The panel stands over the hint bar's band. Where it would not fit there (Large German on 1024x768) only the
        // selected row keeps its explanation line, and then the note under the rows goes.
        let room_h = c.h - (PAD + PILL + 12) - PAD - 6;
        let n = choices.len() as i32;
        let compact = title_h + n * row_h + note_h(&note) + 30 > room_h;
        if compact && title_h + (n - 1) * top_h + row_h + note_h(&note) + 30 > room_h {
            note.clear();
        }
        let rows_h = if compact { (n - 1).max(0) * top_h + row_h } else { n * row_h };
        let panel_h = title_h + rows_h + note_h(&note) + 30;
        let (x, y) = ((c.w - panel_w) / 2, (((c.h - panel_h) / 2 - 30).min(c.h - (PAD + PILL + 12) - 6 - panel_h)).max(PAD));
        if crate::retro::on() {
            crate::retro::frame(c, x, y, panel_w, panel_h, crate::palette::pal().pill);
        } else {
            c.round_rect(x - 3, y - 3, panel_w + 6, panel_h + 6, 43, 0x3c3a37);
            c.round_rect(x, y, panel_w, panel_h, 40, SPINE);
        }
        let title_base = y + 72 + crate::type_scale::grow(50) / 2;
        text.draw(c, Face::Title, 50, x + BTN_PAD, title_base, CHALK, "Power");

        // The battery: the level, over "Charging" on the charger (no time left: `power_menu::BatteryLine`); without a
        // level only the line that says so.
        let right = x + panel_w - BTN_PAD;
        let title_w = text.width(Face::Title, 50, "Power") + 40;
        let room = (right - (x + BTN_PAD + title_w)).max(0);
        match &battery.level {
            Some(level) => {
                let level_base = y + 30 + crate::type_scale::px(LEVEL) as i32;
                text.draw_right(c, Face::Title, LEVEL, right, level_base, CHALK, level);
                if !battery.time.is_empty() {
                    let time = text.fit(Face::Body, HINT_SIZE, &battery.time, room);
                    text.draw_right(c, Face::Body, HINT_SIZE, right, level_base + crate::type_scale::line(HINT_SIZE, 10), 0xb8b4ac, &time);
                }
            }
            None => {
                let time = text.fit(Face::Body, HINT_SIZE, &battery.time, room);
                text.draw_right(c, Face::Body, HINT_SIZE, right, title_base, 0xb8b4ac, &time);
            }
        }

        let mut ry = y + title_h;
        for (i, choice) in choices.iter().enumerate() {
            let selected = i == sel;
            let (rx, rw) = (x + 14, panel_w - 28);
            let rh = if compact && !selected { top_h } else { row_h };
            self.hits.row(Area::new(rx, ry, rw, rh), i);
            crate::nav_probe::row(c, (rx, ry, rw, rh));
            if selected {
                crate::nav_probe::focus(c, (rx, ry, rw, rh));
            }
            let label = choice.label();
            let label_x = rx + mark_w + 10;
            let mid = ry + 4 + (top_h - 4) / 2;
            // One mark for the selected row, over its whole height, as on Settings (`kit::selection`). Clean had a bar
            // over the row and a pill around the name on it: two marks at once (R36S hand test 20.11.2026 #15c).
            let bg = if selected {
                if crate::retro::on() {
                    crate::retro::plain_bar(c, rx, ry + 4, rw, rh - 8, crate::palette::pal().select);
                    crate::palette::pal().select
                } else {
                    c.round_rect(rx, ry + 4, rw, rh - 8, 30, NAME_PILL);
                    NAME_PILL
                }
            } else {
                SPINE
            };
            let fg = if selected { INK } else { 0xf2f2f2 };
            paint_mark(c, rx + mark_w / 2 + 8, mid, choice.mark(), mark_k, fg, bg);
            text.draw(c, Face::Body, FONT, label_x, mid + crate::type_scale::mid(FONT), fg, label);
            // A line a little too long for the row (a wide face, a long translation) steps down up to 4 px before it is cut;
            // on a screen with type at the Brick's millimetres down to the size it had there before them (the square's
            // Large Sleep line at 43 px, `type_scale::undense`).
            let room = rx + rw - BTN_PAD / 2 - label_x;
            let least = crate::type_scale::undense(|| crate::type_scale::px(HINT_SIZE - 4));
            let mut hint_px = HINT_SIZE;
            while hint_px > 12 && (hint_px > HINT_SIZE - 4 || crate::type_scale::px(hint_px - 1) >= least) && text.width(Face::Body, hint_px, line(i, *choice)) > room {
                hint_px -= 1;
            }
            let hint = text.fit(Face::Body, hint_px, line(i, *choice), room);
            let hint_base = ry + top_h + hint_h / 2 + crate::type_scale::mid(HINT_SIZE) - 4;
            // On Retro's selection bar the line is its ink, as the name.
            let hint_fg = match (selected, crate::retro::on()) {
                (true, true) => crate::palette::pal().ink,
                (true, false) => INK,
                _ => 0xb8b4ac,
            };
            if rh == row_h {
                text.draw(c, Face::Body, hint_px, label_x, hint_base, hint_fg, &hint);
            }
            ry += rh;
        }
        if !note.is_empty() {
            let line_y = ry + 14;
            c.rect(x + BTN_PAD, line_y, inner_w, 2, 0x3a3a40);
            let mut ty = line_y + 18 + crate::type_scale::px(HINT_SIZE) as i32;
            for l in &note {
                text.draw(c, Face::Body, HINT_SIZE, x + BTN_PAD, ty, 0xb8b4ac, l);
                ty += note_step;
            }
        }
        self.hits.list(sel, choices.len(), 0.0, row_h as f32);
        // The hints of what is underneath (the shelf's, the pause menu's) would peek out beside ours.
        let band = PAD + PILL + 12;
        c.rect(0, c.h - band, c.w, band, VOID);
        // Where the power key is ours it steps through the menu too: the way left when the pad gives nothing.
        if self.power_key_steps {
            self.hints(c, text, &[("B", "Back"), ("A", "OK"), ("POWER", power_menu::KEY_HINT)]);
        } else {
            self.hints(c, text, &[("B", "Back"), ("A", "OK")]);
        }
    }

    // ---- time -------------------------------------------------------------------------------------------------------

    fn paint_time(&mut self, c: &mut Canvas, text: &mut Text) {
        let Screen::Time(page) = &self.screen else { return };
        // For the snapshot checks of Settings → Text size: a page of its own over whatever was behind.
        crate::text::boxes::covered();
        let top = crate::kit::header_bottom(c.h) + 12;
        match page {
            TimePage::Summary { sel } => {
                let sel = *sel;
                // From the worker's look: "…" until it is in (never a read here).
                let zone = match &self.view.timezone {
                    None => "…".to_string(),
                    Some(z) => z.clone().unwrap_or_else(|| "unknown".into()),
                };
                let ntp = if self.view.busy_sync {
                    "Asking a time server…"
                } else {
                    match self.view.ntp.unwrap_or(NtpState::Unknown) {
                        NtpState::Synced => "Synced",
                        NtpState::Waiting => "Waiting for a server",
                        NtpState::Off => "Off",
                        NtpState::Unknown => "Unknown",
                    }
                };
                self.header(c, text, "Time");
                // Date and time by hand: not while network time has set the clock (nothing to correct).
                let synced = self.view.ntp == Some(NtpState::Synced);
                let mut by_hand = RowView::new(
                    "Date and time",
                    if self.view.busy_clock {
                        "Setting…"
                    } else if synced {
                        "From network time"
                    } else {
                        ">"
                    },
                );
                by_hand.dim = synced;
                let rows = [RowView::new("Time zone", zone.clone()), RowView::new("Network time", ntp), by_hand];
                self.paint_rows(c, text, top, &rows, sel, c.h);
                let offset = match self.view.zone_offset {
                    None => "…".to_string(),
                    Some(o) => o.map_or("unknown".to_string(), timezone::fmt_offset),
                };
                // A snapshot of a wrong clock paints the made-up time (`Sys::clock_fake`).
                let (shown, at) = (self.clock_fake, self.clock_fake.unwrap_or_else(unix_now));
                let local = shown.map_or_else(clock, |t| {
                    let tm = local_tm_at(t);
                    format!("{:02}:{:02}", tm.tm_hour, tm.tm_min)
                });
                let info = [("Local time", local), ("Date", date_label_at(shown)), ("Offset", offset)];
                let (desc, wrong) = self.time_note(sel, at);
                // Date and time while network time has set the clock: nothing to open, A only says why, and the bar says so
                // (it showed B alone: the explorer found A working unnamed once it reached this page, 2026-11-08).
                let hints: &[(&str, &str)] = if sel == BY_HAND_ROW && synced { &[("B", "Back"), ("A", "Explain")] } else { &[("B", "Back"), ("A", "Open")] };
                // One free row between the list and the facts; a quarter of one on a short screen, so the facts stay above the footer.
                let short = crate::kit::short_screen(c.h);
                let free = if short { row() / 4 } else { row() };
                // On a short screen (1280x720 and 1024x768, Large text) the facts take a closer step, and give way, the
                // last first (Offset, then Date), where the footer's lines (a clock warning has three or four) would
                // stand over them.
                let step = if short { row().min(crate::type_scale::px(FONT) as i32 + 8) } else { row() };
                let pill_x = c.w - PAD - crate::kit::pill_width(text, (c.w, c.h), hints);
                let footer_lines = crate::kit::footer_lines(text, &desc, c.w, pill_x, 4).len() as i32;
                let footer_top = crate::kit::footer_baseline(c.h) - (footer_lines - 1).max(0) * crate::type_scale::line(crate::kit::footer_px(text, &desc, pill_x), 10) - crate::type_scale::px(SMALL) as i32;
                let facts_end = |n: i32| top + 3 * row() + free + (n - 1) * step + row() / 2 + crate::type_scale::mid(FONT) + 8;
                let n_facts = if short { (1..=3).rev().find(|n| facts_end(*n) <= footer_top).unwrap_or(0) as usize } else { 3 };
                for (i, (name, value)) in info.iter().enumerate().take(n_facts) {
                    let base = top + 3 * row() + free + i as i32 * step + row() / 2 + crate::type_scale::mid(FONT);
                    text.draw(c, Face::Body, FONT, PAD + BTN_PAD, base, pal().dust, name);
                    text.draw_right(c, Face::Body, FONT, c.w - PAD - BTN_PAD, base, pal().text, value);
                }
                self.footer(c, text, hints, &desc, if wrong == Clock::Fine { pal().text } else { pal().amber });
            }
            TimePage::Regions { sel } => {
                let sel = *sel;
                let mut rows = vec![RowView::new("Search…", ">")];
                rows.extend(timezone::regions(self.zone_list()).into_iter().map(|r| RowView::new(r, ">")));
                self.header(c, text, "Time zone");
                self.paint_rows(c, text, top, &rows, sel, crate::kit::hint_bar_top(c.h) - 30);
                // While the list is still being read: Search… works, the regions follow.
                let desc = if self.view.zones.is_none() { "Looking at time zones…" } else { "" };
                self.footer(c, text, &[("L1 R1", "Page"), ("B", "Back"), ("A", "Open")], desc, pal().dust);
            }
            TimePage::Zones { heading, zones, sel } => {
                let (heading, zones, sel) = (heading.clone(), zones.clone(), *sel);
                let current = self.view.timezone.clone().flatten();
                let now = self.now_unix;
                let mut rows = Vec::new();
                for z in &zones {
                    // The offset is blank until the worker has read it.
                    let off = self.offset(z).flatten();
                    let value = off.map_or(String::new(), |o| format!("{}   {}", timezone::fmt_offset(o), clock_at(now, o)));
                    let mut v = RowView::new(timezone::city_here(z), value);
                    v.current = current.as_deref() == Some(z.as_str());
                    rows.push(v);
                }
                self.header(c, text, &heading);
                if rows.is_empty() {
                    text.draw(c, Face::Body, FONT, PAD + BTN_PAD, top + 60, pal().text, "No time zone matches that.");
                    // On two lines where one is wider than the page (German and Spanish in Large text on the Brick ran
                    // off its right edge).
                    let width = c.w - 2 * (PAD + BTN_PAD);
                    let step = crate::type_scale::line(SMALL, 10);
                    for (i, l) in text.wrap_prose_at_most(Face::Body, SMALL, "Try part of a city name, such as vie or york.", width, 2).iter().enumerate() {
                        text.draw(c, Face::Body, SMALL, PAD + BTN_PAD, top + 110 + i as i32 * step, pal().dust, l);
                    }
                } else {
                    self.paint_rows(c, text, top, &rows, sel, crate::kit::hint_bar_top(c.h) - 30);
                }
                self.hints(c, text, zone_hints(rows.is_empty()));
            }
            TimePage::SetClock(picker) => {
                let picker = *picker;
                self.header(c, text, "Date and time");
                self.paint_picker(c, text, top, &picker);
                self.footer(c, text, &[("B", "Cancel"), ("A", "Set")], "Up and Down change the value, Left and Right move between them.", pal().dust);
            }
            TimePage::Search(kb) => {
                c.clear(pal().void);
                text.draw(c, Face::Title, 50, MARGIN, 110, pal().chalk, "Search time zones");
                crate::setup::paint_keyboard_with(c, text, kb, "Search");
                crate::setup::hints(
                    c,
                    text,
                    &[("A", "Type"), ("B", "Delete"), ("X", "Shift"), ("Y", "Symbols"), ("START", "Search")],
                );
            }
        }
    }
}

impl Sys {
    /// The Time page's line at the bottom, and what `clock_check` says of the clock at `at`: a problem with the clock
    /// (always with a way forward that works offline), else what the selected row does.
    pub(crate) fn time_note(&self, sel: usize, at: i64) -> (String, Clock) {
        let ntp = self.view.ntp.unwrap_or(NtpState::Unknown);
        let clock = clock_check::check(at, clock_check::built_unix(), ntp, self.view.wifi, self.clock_by_hand);
        let line = if let Some(line) = clock_check::page_line(clock, self.view.wifi) {
            line
        } else if sel == TIME_ZONE_ROW {
            "Pick your region and city. The clock changes at once."
        } else if sel == BY_HAND_ROW {
            match ntp {
                // A handheld without Wi-Fi (`device::no_wifi_chip`): a network, if any, came another way; none to wait for.
                NtpState::Synced if crate::device::no_wifi_chip() => "Synced via network time. No manual setup needed.",
                NtpState::Synced => "Synced over Wi-Fi via network time. No manual setup needed.",
                NtpState::Off => "Set date and time manually. Network time is off, so your clock stays as set.",
                _ if crate::device::no_wifi_chip() => "Set date and time manually. Without Wi-Fi, your clock stays as set.",
                _ if self.clock_by_hand => "Set manually. Once Wi-Fi connects, network time takes over again.",
                _ => "Set date and time manually. Once Wi-Fi connects, network time takes over again.",
            }
        } else if crate::device::no_wifi_chip() && ntp == NtpState::Synced {
            "Syncs automatically from a time server. Press A to refresh."
        } else if crate::device::no_wifi_chip() {
            "No Wi-Fi here, so set the clock manually."
        } else if ntp == NtpState::Waiting {
            "Syncs over Wi-Fi. No reply yet (check Wi-Fi). Press A to retry."
        } else {
            "Syncs automatically over Wi-Fi. Press A to refresh now."
        };
        (line.to_string(), clock)
    }

    /// Date and time's five fields in boxes, the selected one light with arrows above and below, a label over each;
    /// under them the date with its weekday and the zone it is in. Touch: a field selects it, the top and bottom half
    /// of the selected one are Up and Down.
    fn paint_picker(&mut self, c: &mut Canvas, text: &mut Text, top: i32, p: &Picker) {
        const BIG: u32 = 56;
        const LABEL: u32 = SMALL;
        // Each box as wide as its widest value ("2026", "May", "28", "23", "59"), so nothing moves while it changes.
        let widest = |f: usize| -> &'static [&'static str] {
            match f {
                0 => &["2088"],
                1 => &["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"],
                _ => &["88"],
            }
        };
        let pad = 28;
        let widths: Vec<i32> = (0..manual_time::FIELDS.len())
            .map(|f| {
                let v = widest(f).iter().map(|s| text.width(Face::Title, BIG, s)).max().unwrap_or(0);
                (v + 2 * pad).max(text.width(Face::Body, LABEL, manual_time::FIELDS[f]) + 16)
            })
            .collect();
        // The date's three, a wider gap, the time's two.
        let (gap, mid_gap) = (16, 56);
        let total: i32 = widths.iter().sum::<i32>() + 3 * gap + mid_gap;
        let mut x = (c.w - total) / 2;
        let box_h = crate::type_scale::row(104, BIG);
        let label_base = top + 40 + crate::type_scale::line(LABEL, 16);
        let box_top = label_base + 52;
        for (f, w) in widths.iter().copied().enumerate() {
            let selected = f == p.sel;
            let label = manual_time::FIELDS[f];
            let lw = text.width(Face::Body, LABEL, label);
            text.draw(c, Face::Body, LABEL, x + (w - lw) / 2, label_base, if selected { pal().text } else { pal().dust }, label);
            let (bg, fg) = if selected { (pal().select, pal().ink) } else { (pal().pill, pal().text) };
            if selected {
                crate::retro::pill(c, x - 4, box_top - 4, w + 8, box_h + 8, 22, pal().band);
            }
            crate::retro::pill(c, x, box_top, w, box_h, 18, bg);
            let value = p.value(f);
            let vw = text.width(Face::Title, BIG, &value);
            text.draw(c, Face::Title, BIG, x + (w - vw) / 2, box_top + box_h / 2 + crate::type_scale::mid(BIG), fg, &value);
            if selected {
                chevron(c, x + w / 2, box_top - 24, true, pal().chalk);
                chevron(c, x + w / 2, box_top + box_h + 24, false, pal().chalk);
                self.hits.button(Area::new(x - gap / 2, box_top - 40, w + gap, box_h / 2 + 40), Button::Up);
                self.hits.button(Area::new(x - gap / 2, box_top + box_h / 2, w + gap, box_h / 2 + 40), Button::Down);
            } else {
                let (b, n) = if f > p.sel { (Button::Right, f - p.sel) } else { (Button::Left, p.sel - f) };
                self.hits.presses(Area::new(x - gap / 2, label_base - 40, w + gap, box_top + box_h + 40 - (label_base - 40)), b, n as u8);
            }
            x += w + if f == 2 { mid_gap } else { gap };
        }
        // What it comes to: the date with its weekday, and in which zone the time is.
        let date_base = box_top + box_h + 40 + crate::type_scale::line(FONT, 30);
        let date = p.date_label();
        let dw = text.width(Face::Body, FONT, &date);
        text.draw(c, Face::Body, FONT, (c.w - dw) / 2, date_base, pal().text, &date);
        let zone = match self.view.timezone.clone().flatten() {
            Some(z) => format!("Local time in {}", timezone::city_here(&z)),
            None => "Local time on the Pocket".to_string(),
        };
        let zone = text.fit(Face::Body, SMALL, &zone, c.w - 4 * PAD);
        let zw = text.width(Face::Body, SMALL, &zone);
        text.draw(c, Face::Body, SMALL, (c.w - zw) / 2, date_base + crate::type_scale::line(SMALL, 18), pal().dust, &zone);
    }
}

/// A small filled triangle pointing up or down, centred on (cx, cy): drawn, not a glyph (docs/DESIGN.md).
fn chevron(c: &mut Canvas, cx: i32, cy: i32, up: bool, color: u32) {
    // One shape of rows (gfx::Canvas::fill_rects): painted natively, its tip doesn't grow a pixel.
    let rows: Vec<_> = (0..13).map(|i| (cx - i, if up { cy - 6 + i } else { cy + 6 - i }, 2 * i + 1, 1)).collect();
    c.fill_rects(&rows, color);
}

/// A row's value before the first look in the background is in (a moment after the start): neutral, never a guess.
pub const NOT_YET: &str = "…";

impl Sys {
    /// The value of the Brightness or Volume row, from memory only: the panel's and Settings → Screen & sound's (one
    /// label for both). Below the lowest backlight the extra dim step; "…" until the first background look.
    pub fn level_label(&self, row: Row, now: Instant) -> String {
        match row {
            Row::Brightness => self.look.dim_label().or_else(|| self.brightness_now(now).map(|b| format!("{b}%"))),
            Row::Volume => self.volume_now(now).map(|v| {
                let muted = self.view.muted == Some(true);
                if !muted && v > 0 {
                    if let Some(label) = crate::volume_steps::night_label(self.night_volume) {
                        return label;
                    }
                }
                volume_label(v, muted)
            }),
            _ => None,
        }
        .unwrap_or_else(|| NOT_YET.to_string())
    }
}

impl Sys {
    /// A switch row's value; "…" while nothing was looked at yet (`Polled::seq` 0), "Not available" after.
    fn switch_value(&self, busy: bool, on: Option<bool>) -> String {
        if on.is_none() && !busy && self.view.seq == 0 {
            return NOT_YET.into();
        }
        switch_label(busy, on)
    }
}

fn switch_label(busy: bool, on: Option<bool>) -> String {
    if busy {
        return "Switching…".into();
    }
    match on {
        Some(true) => "On".into(),
        Some(false) => "Off".into(),
        None => "Not available".into(),
    }
}

/// A power menu entry's mark (`power_menu::Mark`), about 24 px times `k` (the names' growth with the text size), centred on
/// (cx, cy): drawn, not a glyph (docs/DESIGN.md). `bg` is what is behind it, for the cut-outs (the moon's bite, the gaps of
/// the rings).
fn paint_mark(c: &mut Canvas, cx: i32, cy: i32, mark: power_menu::Mark, k: f32, fg: u32, bg: u32) {
    use power_menu::Mark;
    let s = |v: i32| (v as f32 * k).round() as i32;
    match mark {
        Mark::Moon => {
            c.disc(cx, cy, s(12), fg);
            c.disc(cx + s(7), cy - s(5), s(10), bg);
        }
        Mark::Round => {
            // A ring open at the top right, an arrow head at the end of the arc pointing into the gap.
            c.ring(cx, cy, s(12), s(3), fg);
            c.rect(cx + 1, cy - s(13), s(13), s(11), bg);
            let half = s(6);
            let head: Vec<_> = (-half..=half).map(|dy| (cx - 1, cy - s(11) + dy, half + 1 - dy.abs(), 1)).collect();
            c.fill_rects(&head, fg);
        }
        Mark::Power => {
            c.ring(cx, cy + 1, s(12), s(3), fg);
            c.rect(cx - s(5), cy - s(12), s(10), s(9), bg);
            c.rect(cx - 1, cy - s(13), s(3), s(13), fg);
        }
        Mark::Shelf => {
            // Three spines of different heights on one shelf.
            for (dx, h) in [(-11, 20), (-3, 24), (5, 17)] {
                c.round_rect(cx + s(dx), cy + s(12) - s(h), s(6), s(h), s(2), fg);
            }
            c.rect(cx - s(13), cy + s(12), s(26), s(2), fg);
        }
        Mark::Lines => {
            for dy in [-8, 0, 8] {
                c.round_rect(cx - s(11), cy + s(dy) - 1, s(22), s(3), 1, fg);
            }
        }
    }
}


/// The line under Brightness and Volume. Linux's keys are START with Vol+ or Vol-; on Android the device's own volume buttons work
/// as everywhere, and START with one of them is the brightness on the shelf (`quick`) and in the player (`volume_steps::key_moves`,
/// since 29.11.2026), said without Linux's "Vol+" (the Odin 2 Mini's panel named keys it didn't have, 13.11.).
pub fn level_line(row: Row, android: bool) -> &'static str {
    match (row, android) {
        (Row::Volume, true) => "Left and right change it. The device's volume buttons work too.",
        (Row::Volume, false) => "Left and right change it. Vol+ and Vol- work everywhere.",
        (_, true) => "Left and right change it. On the shelf and in games: hold START and press a volume button.",
        (_, false) => "Left and right change it. On the shelf and in games: START + Vol+ or Vol-.",
    }
}

/// The time zone list's bar: with no zone matching the search only B goes anywhere (audit 04.12.2026: "L1 R1 Page ·
/// A Set" stood over an empty list).
fn zone_hints(empty: bool) -> &'static [(&'static str, &'static str)] {
    if empty { &[("B", "Back")] } else { &[("L1 R1", "Page"), ("B", "Back"), ("A", "Set")] }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_empty_zone_search_names_only_b() {
        assert_eq!(zone_hints(true), [("B", "Back")]);
        assert!(zone_hints(false).contains(&("A", "Set")));
    }

    #[cfg(feature = "brick")]
    #[test]
    fn the_sleep_failure_message_fits_the_brick_in_each_language() {
        use crate::i18n::{self, Lang};
        use crate::type_scale::{self, TextSize};
        let dir = crate::testutil::TestDir::new("sleep-failure-message");
        let mut sys = Sys::for_test(std::sync::Arc::new(crate::system_ctl::MockHw::default()), dir.to_path_buf());
        sys.show_sleep_failure(Instant::now());
        let mut text = Text::new();
        let mut pixels = vec![0; 1024 * 768];
        let original_size = type_scale::get();
        type_scale::set(TextSize::Large);
        for lang in Lang::ALL {
            let _language = i18n::for_this_thread(lang);
            let (message, _) = sys.message.as_ref().unwrap();
            if lang != Lang::En {
                assert_ne!(i18n::tr(message), *message, "missing translation for {lang:?}");
            }
            assert!(text.width(Face::Body, SMALL, message) + 2 * BTN_PAD <= 1024, "clipped in {lang:?}");
            pixels.fill(0);
            sys.paint(&mut Canvas::new(&mut pixels, 1024, 768), &mut text, false);
            assert!(pixels.contains(&0x262626), "message did not paint in {lang:?}");
        }
        type_scale::set(original_size);
    }

    #[test]
    fn the_volume_row_says_where_the_sound_goes() {
        assert_eq!(sound_label(None), NOT_YET, "before the first look");
        assert_eq!(sound_label(Some(&Sound::Speaker)), "Speaker");
        assert_eq!(sound_label(Some(&Sound::Headphones)), "Headphones");
        assert_eq!(sound_label(Some(&Sound::Bluetooth(Some("Soundcore Q30".into())))), "Bluetooth: Soundcore Q30");
        assert_eq!(sound_label(Some(&Sound::Bluetooth(None))), "Bluetooth", "no name from BlueZ: still says Bluetooth");
        assert_eq!(sound_label(Some(&Sound::Bluetooth(Some("WH-1000XM4 Wireless Headset".into())))), "Bluetooth: WH-1000XM4 Wi…");
        assert_eq!(sound_label(Some(&Sound::Unknown)), "Output unknown", "PipeWire silent: said, not blank");
    }

    #[test]
    fn a_muted_output_says_so_beside_its_level() {
        assert_eq!(volume_label(45, false), "45%");
        assert_eq!(volume_label(5, true), "5%, muted", "the device's report: 5% although muted");
        assert_eq!(volume_label(0, false), "Muted");
        assert_eq!(volume_label(0, true), "Muted");
    }

    #[test]
    fn local_time_in_another_zone() {
        // 2026-10-21 12:00 UTC
        assert_eq!(clock_at(1_792_584_000, 7200), "14:00");
        assert_eq!(clock_at(1_792_584_000, -4 * 3600), "08:00");
        assert_eq!(clock_at(1_792_584_000, 19800), "17:30");
        assert_eq!(clock_at(0, -3600), "23:00", "wraps past midnight");
    }

    #[test]
    fn list_windows_keep_the_selection_in_view() {
        assert_eq!(window_start(0, 8, 5), 0);
        assert_eq!(window_start(20, 8, 100), 16);
        assert_eq!(window_start(99, 8, 100), 92);
    }

    #[test]
    fn switch_words() {
        assert_eq!(switch_label(false, Some(true)), "On");
        assert_eq!(switch_label(false, Some(false)), "Off");
        assert_eq!(switch_label(true, Some(true)), "Switching…");
        assert_eq!(switch_label(false, None), "Not available");
    }
}
