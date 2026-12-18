//! Part of the pocket-ui binary: Settings → Help & tools → Discord & feedback. One calm page with a QR code of the
//! community's Discord invite, for a phone's camera, the short address beside it to type instead, a warm line on what
//! the community is for, and a pointer to Report a problem for bugs (that row saves the details a bug report needs;
//! this page only leads to the people). The same page on every handheld and on Android: nothing here reads a file,
//! needs a network or starts work.

use pocket_ui::gfx::Canvas;
use pocket_ui::pad::Button;
use pocket_ui::palette::*;
use pocket_ui::text::Face;

use super::{settings_row, App, SettingsPage, CANCEL, NU_BTN_PAD, NU_PAD};

/// The row in Settings → Help & tools, and the page's title.
pub(crate) const SETTINGS_NAME: &str = "Discord & feedback";
/// The line under the row.
pub(crate) const SETTINGS_LINE: &str = "Join our community on Discord: scan a code with your phone.";
/// The invite the QR code holds, as README.md and the site link it.
pub(crate) const INVITE: &str = "https://discord.gg/sDqUV4M49g";
/// The invite as it is typed: without the scheme, which every phone browser adds.
pub(crate) const SHORT: &str = "discord.gg/sDqUV4M49g";
/// The page's heading beside the code.
pub(crate) const HEADING: &str = "Come say hi on Discord";
/// What the community is for.
pub(crate) const ABOUT: &str = "Ask questions, share your feedback and ideas, and meet other players.";
/// Over the address.
pub(crate) const SCAN: &str = "Scan the code with your phone's camera, or type:";
/// Bugs go through Report a problem, which gathers what a report needs (the QR code there is that file's download).
pub(crate) const BUGS: &str = "Found a bug? Report a problem in Help & tools gathers the details for a bug report.";

/// Every translated line of the page, for the language and Android word checks.
pub(crate) fn lines() -> Vec<&'static str> {
    vec![SETTINGS_NAME, SETTINGS_LINE, HEADING, ABOUT, SCAN, BUGS]
}

/// The QR code's mark for the layout tests (`shares::mark`, `POCKETUI_SHARES`).
pub(crate) const QR_MARK: &str = "community-qr";

impl App {
    pub(crate) fn open_community(&mut self) -> Option<SettingsPage> {
        Some(SettingsPage::Community)
    }

    pub(crate) fn community_input(&mut self, b: Button) -> Option<SettingsPage> {
        if b == CANCEL {
            return Some(SettingsPage::List(settings_row(SETTINGS_NAME)));
        }
        Some(SettingsPage::Community)
    }

    /// The page's words for a column `width` pixels wide, from `top`: (face, design px, colour, text, baseline) each, and
    /// the lowest pixel they take.
    fn community_lines(&mut self, width: i32, top: i32) -> (Vec<(Face, u32, u32, String, i32)>, i32) {
        let px = |design: u32| pocket_ui::type_scale::px(design) as i32;
        let mut out: Vec<(Face, u32, u32, String, i32)> = Vec::new();
        let mut y = top;
        for (i, l) in self.text.wrap_prose_at_most(Face::Title, 44, HEADING, width, 2).into_iter().enumerate() {
            y += if i == 0 { px(44) } else { pocket_ui::type_scale::line(44, 8) };
            out.push((Face::Title, 44, pal().chalk, l, y));
        }
        y += 14;
        for l in self.text.wrap_prose(Face::Body, 28, ABOUT, width) {
            y += pocket_ui::type_scale::line(28, 8);
            out.push((Face::Body, 28, pal().text, l, y));
        }
        y += 28;
        for l in self.text.wrap_prose(Face::Body, 24, SCAN, width) {
            y += pocket_ui::type_scale::line(24, 8);
            out.push((Face::Body, 24, pal().dust, l, y));
        }
        // The address whole: smaller rather than cut, never translated.
        let translating = self.text.translating();
        self.text.set_translate(false);
        let size = [36u32, 33, 30, 27, 24, 21].into_iter().find(|s| self.text.width(Face::Title, *s, SHORT) <= width).unwrap_or(21);
        self.text.set_translate(translating);
        y += 10 + pocket_ui::type_scale::line(size, 8);
        out.push((Face::Title, size, pal().chalk, SHORT.to_string(), y));
        y += 30;
        for l in self.text.wrap_prose(Face::Body, 24, BUGS, width) {
            y += pocket_ui::type_scale::line(24, 8);
            out.push((Face::Body, 24, pal().dust, l, y));
        }
        (out, y + px(24) / 3)
    }

    /// The code on the left as large as the room allows, the words beside it; the code shrinks 20 pixels at a time
    /// while the words would run into the hint bar (Large text, a narrow language), never under a third of the room.
    /// On a square screen (the CubeXX's 720x720) the words go under the code across the page: beside it they left the
    /// code a third of the height and the lower half empty.
    pub(crate) fn paint_community(&mut self, c: &mut Canvas) {
        c.clear(pal().void);
        self.sheet_header(c, SETTINGS_NAME);
        let left = NU_PAD + NU_BTN_PAD;
        let top = pocket_ui::kit::header_bottom(c.h) + 24;
        let limit = pocket_ui::kit::hint_bar_top(c.h) - 20;
        let room = limit - top;
        let width = c.w - 2 * left;
        let stacked = c.w * 10 < c.h * 13;
        let (qr, tx, out) = if stacked {
            // Stacked: the words' height first, the code takes the rest (at most half the width); the words follow
            // under the square as painted (`qr_sharp` keeps whole modules, a few pixels under `qr`).
            let (_, bottom) = self.community_lines(width, 0);
            let qr = (room - bottom - 32).min(width / 2).max(room / 3);
            (qr, left, Vec::new())
        } else {
            let mut qr = room.min(width * 45 / 100).min(680);
            let floor = (room / 3).max(160).min(qr);
            loop {
                let tx = left + qr + 48;
                let (out, bottom) = self.community_lines(c.w - left - tx, top);
                if bottom <= limit || qr <= floor {
                    break (qr, tx, out);
                }
                qr = (qr - 20).max(floor);
            }
        };
        let painted = pocket_ui::kit::qr_sharp(c, left, top, qr, INVITE);
        if let Some([x, y, w, h]) = painted {
            pocket_ui::shares::mark(QR_MARK, x, y, w, h);
        }
        let out = if stacked {
            let under = painted.map_or(top + qr, |[_, y, _, h]| y + h);
            self.community_lines(width, under + 32).0
        } else {
            out
        };
        let translating = self.text.translating();
        for (face, size, colour, line, y) in out {
            // The address is a name: as it is in every language.
            self.text.set_translate(line != SHORT && translating);
            self.text.draw(c, face, size, tx, y, colour, &line);
        }
        self.text.set_translate(translating);
        self.nu_hints(c, &[("B", "Back")]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The invite is the one README.md gives players, and the short form is the same address.
    #[test]
    fn the_invite_is_the_community_link_of_the_readme() {
        let readme = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/README.md")).unwrap();
        assert!(readme.contains(INVITE), "README.md links another Discord invite than {INVITE}");
        assert_eq!(INVITE.strip_prefix("https://"), Some(SHORT));
    }

    /// No dashes in the page's words (public copy).
    #[test]
    fn the_page_words_have_no_dashes() {
        for l in lines() {
            assert!(!l.contains('\u{2014}') && !l.contains('\u{2013}'), "{l}");
        }
    }
}
