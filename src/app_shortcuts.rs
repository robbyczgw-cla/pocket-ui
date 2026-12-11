//! Part of the pocket-ui binary: Settings → Help & tools → Shortcuts. A calm, one-page cheat sheet of the six
//! essential buttons across the shelf and in games, tailored to Linux, TrimUI Brick, or Android so every key matches
//! the handheld in your hands.

use pocket_ui::gfx::Canvas;
use pocket_ui::pad::Button;
use pocket_ui::palette::*;
use pocket_ui::text::Face;

use super::{settings_row, App, SettingsPage, CANCEL, NU_BTN_PAD, NU_PAD};

/// The row in Settings → Help & tools, and the page's title.
pub(crate) const SETTINGS_NAME: &str = "Shortcuts";
/// The line under Shortcuts in Settings → Help & tools.
pub(crate) const SETTINGS_LINE: &str = "The essential buttons at a glance, on one page.";

/// One row of the cheat sheet: button label (not translated) and what it does (translated).
pub(crate) struct Entry {
    pub(crate) key: &'static str,
    pub(crate) what: &'static str,
}

/// The core shortcuts for the active platform (six on handhelds; five on Android TV where the TV owns brightness), with the
/// pause key by the name printed on the handheld (`device::pause_key`: MENU on the Brick and the H700s, FN on the R36S…).
pub(crate) fn entries_for(android: bool, pause_key: &'static str, brightness: bool) -> Vec<Entry> {
    let home = if android && pause_key == "BACK" {
        Entry { key: "BACK", what: "Quick settings on Home; back in menus; pause menu in a game." }
    } else {
        Entry { key: pause_key, what: "Quick settings on the shelf; pause menu in a game." }
    };
    let mut out = vec![
        home,
        Entry { key: "SELECT", what: "Search your games. Hold it for Recent games." },
        Entry { key: "Y", what: "Star or unstar a game for Favourites." },
        Entry { key: "X", what: "Game card and details, or a console's page on Home." },
        Entry { key: "L2 / R2", what: "Jump by starting letter." },
    ];
    if android {
        if brightness {
            out.push(Entry { key: "START + Vol", what: "Change brightness on the shelf and in a game." });
        }
    } else {
        out.push(Entry { key: save_chord(pause_key), what: "Quick-save (R1) and quick-load (L1) in a game." });
    }
    out
}

/// The quick-save and quick-load chord with the pause key named as on the handheld (`device::pause_key_for`'s words).
fn save_chord(pause_key: &str) -> &'static str {
    match pause_key {
        "MENU" => "MENU + R1 / L1",
        "FN" => "FN + R1 / L1",
        "F" => "F + R1 / L1",
        "R3" => "R3 + R1 / L1",
        "-" => "- + R1 / L1",
        _ => "HOME + R1 / L1",
    }
}

/// `easy`: the Easy look, which has no Recent games: SELECT opens the search there, pressed or held (`select_key`).
fn entries(easy: bool) -> Vec<Entry> {
    for_look(entries_for(pocket_ui::device::android_profile(), pocket_ui::device::pause_key(), pocket_ui::system_ctl::brightness_available()), easy)
}

/// The SELECT line as the look has it.
fn for_look(mut list: Vec<Entry>, easy: bool) -> Vec<Entry> {
    if easy {
        list.iter_mut().filter(|e| e.key == "SELECT").for_each(|e| e.what = EASY_SELECT);
    }
    list
}

const EASY_SELECT: &str = "Search your games, with a press or a hold.";

/// Every translated line Android's handheld view shows here, for the Linux-only-word guard.
#[cfg(test)]
pub(crate) fn android_lines() -> Vec<&'static str> {
    let mut out = vec![SETTINGS_NAME, SETTINGS_LINE];
    out.extend(entries_for(true, "BACK", true).into_iter().map(|e| e.what));
    out.push(EASY_SELECT);
    out
}

impl App {
    pub(crate) fn open_shortcuts(&mut self) -> Option<SettingsPage> {
        Some(SettingsPage::Shortcuts(0))
    }

    pub(crate) fn shortcuts_input(&mut self, scroll: usize, b: Button) -> Option<SettingsPage> {
        let len = entries(self.big_on()).len();
        match b {
            b if b == CANCEL => Some(SettingsPage::List(settings_row(SETTINGS_NAME))),
            Button::Up => Some(SettingsPage::Shortcuts(scroll.saturating_sub(1))),
            Button::Down => Some(SettingsPage::Shortcuts((scroll + 1).min(len.saturating_sub(1)))),
            _ => Some(SettingsPage::Shortcuts(scroll)),
        }
    }

    pub(crate) fn paint_shortcuts(&mut self, c: &mut Canvas, scroll: usize) {
        c.clear(pal().void);
        self.sheet_header(c, SETTINGS_NAME);
        let pad = NU_PAD;
        let top = pocket_ui::kit::header_bottom(c.h) + 18;
        let hints_top = pocket_ui::kit::hint_bar_top(c.h) - 18;
        let list = entries(self.big_on());
        let key_font = 26u32;
        let body_font = 30u32;
        let pill_h = pocket_ui::type_scale::row(44, key_font);
        let line_h = pocket_ui::type_scale::line(body_font, 10);
        let row_gap = 16;

        // Measure the widest button pill untranslated so every description aligns in a clean column.
        let translating = self.text.translating();
        self.text.set_translate(false);
        let mut pill_col = 0i32;
        let mut key_ws = Vec::with_capacity(list.len());
        for e in &list {
            let w = self.text.width(Face::Body, key_font, e.key);
            key_ws.push(w);
            pill_col = pill_col.max(w + 28);
        }
        self.text.set_translate(translating);

        let left = pad + NU_BTN_PAD;
        let desc_x = left + pill_col + 24;
        let desc_w = (c.w - pad - NU_BTN_PAD - desc_x).max(160);

        // Pre-wrap every description so we know exact row heights and whether scrolling is needed. Every row starts with
        // a band as tall as the pill or a line, whichever is taller: the pill and the description's first line are both
        // centred in it, and a longer description's further lines follow under it. So the step from one row's last line
        // to the next row's first line is the same after a one-line row as after a longer one.
        let band = pill_h.max(line_h);
        let mut wrapped: Vec<Vec<String>> = Vec::with_capacity(list.len());
        let mut heights: Vec<i32> = Vec::with_capacity(list.len());
        for e in &list {
            let lines = self.text.wrap_prose(Face::Body, body_font, e.what, desc_w);
            heights.push(band + (lines.len().max(1) as i32 - 1) * line_h + row_gap);
            wrapped.push(lines);
        }

        let avail = (hints_top - top).max(1);
        // The last row's gap is never painted (the loop below stops at a row's text): not counted either.
        let total_h: i32 = heights.iter().sum::<i32>() - row_gap;
        let needs_scroll = total_h > avail;
        let max_scroll = if !needs_scroll {
            0
        } else {
            let mut rem = total_h;
            let mut m = 0;
            while m + 1 < list.len() && rem > avail {
                rem -= heights[m];
                m += 1;
            }
            m
        };
        let first = scroll.min(max_scroll);

        let mut y = top;
        let mut drawn = 0usize;
        for i in first..list.len() {
            let h = heights[i];
            if drawn > 0 && y + h - row_gap > hints_top {
                break;
            }
            let e = &list[i];
            let pw = (key_ws[i] + 28).max(52);
            let pill_y = y + (band - pill_h) / 2;
            c.round_rect(left, pill_y, pw, pill_h, pill_h / 2, pal().band);
            let key_base = pill_y + pill_h / 2 + pocket_ui::type_scale::mid(key_font);
            self.text.set_translate(false);
            self.text.draw(c, Face::Body, key_font, left + (pw - key_ws[i]) / 2, key_base, pal().chalk, e.key);
            // Wrapped lines are already translated by `wrap_prose`; the first on the pill's middle.
            let first_base = y + band / 2 + pocket_ui::type_scale::mid(body_font);
            for (n, line) in wrapped[i].iter().enumerate() {
                self.text.draw(c, Face::Body, body_font, desc_x, first_base + n as i32 * line_h, pal().text, line);
            }
            self.text.set_translate(translating);
            y += h;
            drawn += 1;
        }

        if needs_scroll {
            pocket_ui::kit::scrollbar(c, top, avail, first, drawn.max(1), list.len());
            self.hits.list(first, list.len(), 0.0, (heights.first().copied().unwrap_or(pill_h)) as f32);
        }
        self.nu_hints(c, &[("B", "Back")]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shortcuts_covers_all_six_core_keys_for_each_platform() {
        let linux = entries_for(false, "HOME", true);
        assert_eq!(linux.len(), 6);
        let keys: Vec<&str> = linux.iter().map(|e| e.key).collect();
        assert_eq!(keys, ["HOME", "SELECT", "Y", "X", "L2 / R2", "HOME + R1 / L1"]);

        // Each handheld's own key (HOME on an RG35XX, whose key says MENU).
        use pocket_ui::device::{from_override, pause_key_for};
        for (device, key, chord) in [("rg35xx-plus", "MENU", "MENU + R1 / L1"), ("r36s", "FN", "FN + R1 / L1"), ("rg353v", "F", "F + R1 / L1"), ("rgb30", "R3", "R3 + R1 / L1"), ("rgb10x", "-", "- + R1 / L1"), ("miniv2", "HOME", "HOME + R1 / L1")] {
            let rows = entries_for(false, pause_key_for(from_override(device).model), true);
            assert_eq!((rows[0].key, rows[5].key), (key, chord), "{device}");
        }

        let android = entries_for(true, "BACK", true);
        assert_eq!(android.len(), 6);
        assert_eq!(android[0].key, "BACK");
        assert!(android[0].what.contains("Quick settings") && android[0].what.contains("pause menu"), "{}", android[0].what);
        assert_eq!(android[5].key, "START + Vol");

        // On Android TV, brightness is owned by the TV so START + Vol is omitted and HOME stays for the Guide key.
        let _tv = pocket_ui::tv_mode::for_this_thread(true);
        assert!(!pocket_ui::system_ctl::brightness_available());
        let android_tv = entries_for(true, "HOME", pocket_ui::system_ctl::brightness_available());
        assert_eq!(android_tv.len(), 5);
        assert_eq!(android_tv[0].key, "HOME");
        assert!(!android_tv.iter().any(|e| e.key == "START + Vol"));
    }

    /// SELECT is the search; a hold is Recent games, but Easy has none: its line says the hold searches too.
    #[test]
    fn the_select_line_follows_the_look() {
        let what = |easy: bool| for_look(entries_for(false, "HOME", true), easy).into_iter().find(|e| e.key == "SELECT").unwrap().what;
        assert!(what(false).contains("Search") && what(false).contains("Recent games"), "{}", what(false));
        assert!(what(true).contains("Search") && !what(true).contains("Recent"), "{}", what(true));
    }
}
