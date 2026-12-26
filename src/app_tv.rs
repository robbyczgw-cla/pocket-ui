//! Part of the pocket-ui binary: TV mode's sheet behind a held OK (`pocket_ui::tv_mode`, docs/ANDROID-TV.md).
//!
//! A TV remote has the D-pad, OK and Back. Every other button a page's hint bar names (X Details, START Settings, HOME
//! Quick settings, Y, the shoulders) is a row of this sheet: holding OK opens it over the page, Up/Down choose, OK
//! presses the row's button for the page under it, Back closes it. The rows are the bar's own words, so the sheet
//! always says what the page offers.

use pocket_ui::gfx::Canvas;
use pocket_ui::palette::*;
use pocket_ui::text::Face;
use pocket_ui::tv_mode::{Sheet, SheetOut};
use pocket_ui::type_scale;
use winit::application::ApplicationHandler;
use winit::event_loop::ActiveEventLoop;

use super::{App, UserEvent, CANCEL, CONFIRM};
use pocket_ui::pad::PadEvent;

/// The sheet's heading.
pub(crate) const TITLE: &str = "More actions";

impl App {
    /// OK held on a remote: the sheet of the bar on screen (`tv_mode::last_bar`).
    pub(crate) fn open_tv_sheet(&mut self) {
        let sheet = Sheet::new(pocket_ui::tv_mode::last_bar());
        println!("tv: held OK, the sheet offers {:?}", sheet.entries.iter().map(|e| e.label.as_str()).collect::<Vec<_>>());
        // The sheet lies over the page from here: a Y still down on the Lens under it clears nothing.
        self.curator.clear_key.disarm();
        self.tv_sheet = Some(sheet);
        self.request_redraw();
    }

    /// An event while the sheet is open: every button is the sheet's (Back closes it, also Android's Back). A chosen row's
    /// button is pressed and released for the page under it once the sheet is gone.
    pub(crate) fn tv_sheet_event(&mut self, el: &ActiveEventLoop, ev: &UserEvent) -> bool {
        let Some(sheet) = self.tv_sheet.as_mut() else { return false };
        let UserEvent::Pad(pe) = ev else { return false };
        // A stick's travel doesn't move the page under the sheet either.
        let PadEvent::Button { source, button, pressed } = pe else { return matches!(pe, PadEvent::Axis { .. }) };
        // A release goes on to the page: a direction held when the sheet opened must end there.
        if !*pressed {
            return false;
        }
        let (source, out) = (*source, sheet.press(*button, CONFIRM, CANCEL));
        match out {
            SheetOut::Stay => {}
            SheetOut::Close => self.tv_sheet = None,
            SheetOut::Press(b) => {
                self.tv_sheet = None;
                println!("tv: the sheet presses {b:?}");
                for pressed in [true, false] {
                    self.user_event(el, UserEvent::Pad(PadEvent::Button { source, button: b, pressed }));
                }
            }
        }
        self.request_redraw();
        true
    }

    /// The sheet over the dimmed page: its heading, a row per button (the key as the bar shows it, then its word), and its
    /// own hints.
    pub(crate) fn paint_tv_sheet(&mut self, c: &mut Canvas) {
        let Some(sheet) = self.tv_sheet.clone() else { return };
        c.shade_rect(0, 0, c.w, c.h, pal().void, 225);
        pocket_ui::text::boxes::covered();
        let font = pocket_ui::kit::ROW_FONT;
        let row = type_scale::row(pocket_ui::kit::ROW, font);
        let title_h = type_scale::px(50) as i32;
        let key_h = pocket_ui::kit::hint_key(c.h);
        let key_px = 26;
        let key_w = sheet.entries.iter().map(|e| self.text.width(Face::Body, key_px, pocket_ui::button_prompts::shown(&e.key)) + 32).max().unwrap_or(0).max(key_h);
        let label_w = sheet.entries.iter().map(|e| self.text.width(Face::Body, font, &e.label)).max().unwrap_or(0);
        let head_w = self.text.width(Face::Title, 50, TITLE);
        let w = (key_w + 24 + label_w + 2 * pocket_ui::kit::BTN_PAD).max(head_w).max(type_scale::wide(560, 30)).min(c.w - 2 * pocket_ui::kit::PAD - 96);
        let top = pocket_ui::kit::header_bottom(c.h);
        let bottom = pocket_ui::kit::hint_bar_top(c.h) - 24;
        // As many rows as the room between the header and the bar holds, the window round the selected one: a bar's
        // pairs of shoulders made more rows (in 0.9 testing), and on a 720-line TV with Large text the last ones ran under the
        // bar.
        let room_rows = ((bottom - top - 96 - title_h - 32) / row).max(1) as usize;
        let n = sheet.entries.len();
        let shown = n.min(room_rows);
        let first = sheet.sel.saturating_sub(shown - 1).min(n - shown);
        let h = title_h + 32 + row * shown as i32;
        let (x, y) = ((c.w - w) / 2, (top + (bottom - top - h) / 2).max(top + 48));
        pocket_ui::kit::sheet(c, x - 48, y - 48, w + 96, h + 96);
        let head = self.text.fit(Face::Title, 50, TITLE, w);
        self.text.draw(c, Face::Title, 50, x, y + title_h, pal().chalk, &head);
        let mut ry = y + title_h + 32;
        for (i, e) in sheet.entries.iter().enumerate().skip(first).take(shown) {
            let selected = i == sheet.sel;
            if selected {
                pocket_ui::kit::selection(c, x, ry, w, row);
            }
            let base = ry + row / 2 + type_scale::mid(font);
            let kx = x + pocket_ui::kit::BTN_PAD;
            let (bg, fg) = if selected { (pal().ink, pal().select) } else { (pal().chip, pal().pill) };
            pocket_ui::kit::key_cap(c, &mut self.text, (kx, ry + (row - key_h) / 2, key_w, key_h), &e.key, key_px, ry + row / 2 + type_scale::mid(key_px), (bg, fg));
            let label = self.text.fit(Face::Body, font, &e.label, w - key_w - 24 - 2 * pocket_ui::kit::BTN_PAD);
            self.text.draw(c, Face::Body, font, kx + key_w + 24, base, if selected { pal().ink } else { pal().text }, &label);
            ry += row;
        }
        // The page's own bar goes: only the sheet's keys stand at the bottom (a look, 03.12.).
        let bar = pocket_ui::kit::hint_bar_top(c.h) - 8;
        c.rect(0, bar, c.w, c.h - bar, pal().void);
        self.nu_hints(c, &[("B", "Close"), ("A", "OK")]);
    }

    /// `--snapshot tv-sheet[:<state>]`: the sheet as held OK opens it over the shelf's bar (`POCKETUI_TV=1`).
    pub(crate) fn tv_sheet_snapshot(&mut self) {
        pocket_ui::tv_mode::note_bar(&[("HOME", "Quick settings"), ("X", "Details"), ("START", "Settings"), ("A", "Play")]);
        self.tv_sheet = Some(Sheet::new(pocket_ui::tv_mode::last_bar()));
        if let Some(s) = self.tv_sheet.as_mut() {
            s.sel = 2;
        }
    }
}
