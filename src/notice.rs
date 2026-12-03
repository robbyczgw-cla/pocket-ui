//! A message on the shelf after a game could not start. pocket-core leaves its reason in a file
//! (a missing BIOS, a ROM set the core rejects); pocket-ui shows it when the game exits, instead of just dropping
//! back to the shelf without a word.
//!
//! The one rule for messages (docs/DESIGN.md, "Messages"): a short confirmation is a toast, which goes by itself
//! (`toast_len` in main.rs); a notice is for what went wrong or needs a decision, and it stays until A or B (or a tap)
//! closes it, so a player who looked away still reads the reason.

use crate::gfx::Canvas;
use crate::palette::*;
use crate::text::{Face, Text};

pub const ERROR_FILE: &str = "/tmp/pocket-core.error";
/// The last line of every notice: how it goes away.
pub const CLOSE_HINT: &str = "Press A to close.";
/// The room the status corner (time, Wi-Fi, battery) takes at the top line's right end, and the place its left end.
const CORNER: i32 = 300;

/// Under a game's error: where the report is (SELECT + START held opens the question that has "Report a problem").
pub const REPORT_HINT: &str = "To report it, hold SELECT + START and choose Report a problem.";

/// pocket-core's reason is a BIOS file it doesn't find (`hostsys::missing_bios`, the Brick's `brick_profile::missing_bios`:
/// "<System> needs a BIOS file in roms/bios: …").
fn names_a_missing_bios(text: &str) -> bool {
    text.to_ascii_lowercase().contains(" needs a bios file in roms/bios")
}

pub struct Notice {
    text: String,
    /// A game that didn't start: the card says how to report it.
    report: bool,
    /// The hint that a newer pocket-ui is ready: A goes to Settings → System → Updates, B closes (`update_hint`).
    updates: bool,
    /// Android's installer is at work (`update_hint::android_progress`): B cancels it, A only closes the card.
    cancels: bool,
    /// An update on the card (`update::card`): A installs it, B closes.
    card: bool,
}

impl Notice {
    /// Takes the reason pocket-core left behind, if any (and removes it, so it shows once).
    pub fn take() -> Option<Notice> {
        Self::take_from(std::path::Path::new(ERROR_FILE))
    }

    pub fn take_from(file: &std::path::Path) -> Option<Notice> {
        let text = std::fs::read_to_string(file).ok()?;
        let _ = std::fs::remove_file(file);
        let text = text.trim();
        (!text.is_empty()).then(|| Notice {
            text: text.to_string(),
            // A missing BIOS is the player's to add, no fault to report (the Brick's device check 02.12.2026).
            report: !names_a_missing_bios(text),
            updates: false,
            cancels: false,
            card: false,
        })
    }

    /// After a pocket-core game: its reason for not starting, else that its last save didn't reach the card
    /// (`save_trouble`, the note pocket-core leaves while saves fail), else that a stuck game's Continue was kept
    /// (`freeze_guard::KEPT`). Each shows once.
    pub fn take_after_game() -> Option<Notice> {
        let trouble = crate::save_trouble::take();
        // A Quit that kept the Continue of a stuck game (`freeze_guard`): read (and gone) whatever else is said.
        let kept = crate::freeze_guard::take_kept(std::path::Path::new(crate::freeze_guard::KEPT_FILE));
        Notice::take().or_else(|| trouble.map(|t| Notice::new(t.after_quit()))).or_else(|| kept.map(Notice::new))
    }

    /// After a standalone emulator's game: a save state pocket-ui parked for a save or load that couldn't go back
    /// (`save_trouble::STATE_NOT_BACK`), else that a stuck game's Continue was kept (`freeze_guard::KEPT`). Shows once.
    pub fn take_after_standalone() -> Option<Notice> {
        let kept = crate::freeze_guard::take_kept_standalone();
        crate::save_trouble::take_state_not_back().or(kept).map(Notice::new)
    }

    /// A message of pocket-ui's own.
    pub fn new(text: impl Into<String>) -> Notice {
        Notice { text: text.into(), report: false, updates: false, cancels: false, card: false }
    }

    /// The same notice (its report hint, its way of closing) in other words (`start_failed`).
    pub fn reworded(self, text: String) -> Notice {
        Notice { text, ..self }
    }

    /// "pocket-ui <version> is ready": the card whose A opens the Updates page.
    pub fn update_ready(version: &str) -> Notice {
        Notice { text: crate::update_hint::text(version), report: false, updates: true, cancels: false, card: false }
    }

    /// Android's handheld view while its installer works: what it is doing, and with `cancels` the line that B stops it.
    pub fn update_progress(text: impl Into<String>, cancels: bool) -> Notice {
        Notice { text: text.into(), report: false, updates: false, cancels, card: false }
    }

    /// "Update to pocket-ui … found on the card": A opens Settings → System → Updates and installs it (`app_card_update`).
    pub fn card_update(version: &str) -> Notice {
        Notice { text: crate::update::card::found(version), report: false, updates: true, cancels: false, card: true }
    }

    /// Whether A on this notice installs the update on the card.
    pub fn installs_from_card(&self) -> bool {
        self.card
    }

    /// Whether B on this card stops Android's installer.
    pub fn cancels_update(&self) -> bool {
        self.cancels
    }

    /// Whether A on this card goes to Settings → System → Updates instead of only closing it.
    pub fn opens_updates(&self) -> bool {
        self.updates
    }

    pub fn text(&self) -> &str {
        &self.text
    }

    /// Whether it is up: always, until the shelf drops it (`App::close_notice`).
    pub fn active(&self) -> bool {
        true
    }

    /// A card at the top of the screen, the OSD's surface and corners (`osd`), as wide as the text needs. It stays
    /// clear of the top line's ends (the place, the status corner) or, when it needs more room, spans the screen and
    /// covers them whole: never half a clock peeking out beside it.
    /// Returns the card's bottom edge (0 when nothing was painted), so the toast can go below it.
    pub fn paint(&self, c: &mut Canvas, text: &mut Text) -> i32 {
        if !self.active() {
            return 0;
        }
        let clear = c.w - 2 * (MARGIN + CORNER);
        let (report, updates, cancels, card) = (self.report, self.updates, self.cancels, self.card);
        let mut wrapped = |max: i32| {
            let mut lines = text.wrap_prose(Face::Body, 30, &self.text, max - 64);
            let own = lines.len();
            if report {
                lines.extend(text.wrap_prose(Face::Body, 30, REPORT_HINT, max - 64));
            }
            if card {
                lines.extend(text.wrap_prose(Face::Body, 30, crate::update::card::FOUND_ACTIONS, max - 64));
            } else if updates {
                lines.extend(text.wrap_prose(Face::Body, 30, crate::update_hint::actions(crate::device::android_profile()), max - 64));
            } else if cancels {
                lines.extend(text.wrap_prose(Face::Body, 30, crate::update_hint::ANDROID_CANCEL, max - 64));
            } else {
                lines.push(CLOSE_HINT.to_string());
            }
            (lines, own)
        };
        let (mut lines, mut own) = wrapped(clear);
        // One line of its own (and the closing line) fits between the ends of the top line; more spans the screen.
        if lines.len() > if report { 1 } else { 2 } {
            (lines, own) = wrapped(c.w - 2 * crate::kit::PAD);
        }
        let mut w = lines.iter().map(|l| text.width(Face::Body, 30, l)).max().unwrap_or(0) + 64;
        if w > clear {
            w = c.w - 2 * crate::kit::PAD;
        }
        // Taller lines with larger text (Settings → Text size).
        let (step, grow) = (crate::type_scale::line(30, 12), crate::type_scale::grow(30));
        let h = 52 + grow + lines.len() as i32 * step - 8;
        let (x, y) = (c.w / 2 - w / 2, crate::osd::TOP);
        // For the snapshot checks of Settings → Text size: what lies under the card is not read; the rest of the page is.
        crate::text::boxes::covered_since(usize::MAX, c, (x, y, w, h));
        let retro = crate::retro::on();
        if retro {
            // Retro (`retro`): a pixel window, the alert mark a column of its blocks.
            crate::retro::frame(c, x, y, w, h, crate::palette::pal().pill);
            let u = crate::retro::U;
            let mut by = y + 5 * u;
            while by + 2 * u <= y + h - 4 * u {
                c.rect(x + 4 * u, by, 2 * u, 2 * u, crate::palette::pal().alert);
                by += 3 * u;
            }
        } else {
            c.round_rect(x, y, w, h, crate::osd::H / 2, SPINE);
            c.rect(x + 16, y + 20, 6, h - 40, ALERT);
        }
        for (i, l) in lines.iter().enumerate() {
            let colour = match (retro, i < own) {
                (true, true) => crate::palette::pal().chalk,
                (true, false) => crate::palette::pal().dust,
                (false, true) => CHALK,
                (false, false) => DUST,
            };
            text.draw(c, Face::Body, 30, x + 40, y + 46 + grow * 7 / 10 + i as i32 * step, colour, l);
        }
        y + h
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_source_rule_notice_files() {
        let d = crate::testutil::TestDir::new("notice-file-rule");
        let file = d.join("core.error");
        for (label, bytes) in crate::file_faults::faults(b"The game needs a BIOS file.") {
            let _ = std::fs::remove_file(&file);
            if let Some(bytes) = bytes { std::fs::write(&file, bytes).unwrap(); }
            let notice = Notice::take_from(&file);
            if label == "valid" {
                let n = notice.as_ref().unwrap();
                assert_eq!(n.text(), "The game needs a BIOS file.");
                assert!(n.report, "pocket-core error keeps its report hint");
            }
            if let Some(notice) = notice { assert!(!notice.text().trim().is_empty(), "{label}: blank notice"); }
        }
        std::fs::write(&file, crate::fallback::NO_GPU_DIAGNOSTIC).unwrap();
        let reworded = Notice::take_from(&file).unwrap().reworded(crate::fallback::no_gpu_notice("Mario Kart 64"));
        assert!(reworded.report, "reworded hosted notice retains the report hint");
        assert!(reworded.text().contains("graphics driver"), "{}", reworded.text());
    }

    /// Brick device check 02.12.2026: the missing-BIOS notice said "To report it, hold SELECT + START…" as if pocket-ui
    /// had failed. The report line belongs to unexpected failures only. Missed before: the file test above only checked
    /// that the hint is kept. Every BIOS message pocket-core writes (`hostsys`'s and the Brick's) goes without it.
    #[test]
    fn a_missing_bios_notice_has_no_report_line() {
        let d = crate::testutil::TestDir::new("notice-bios-report");
        let file = d.join("core.error");
        let dir = d.join("bios");
        std::fs::create_dir_all(&dir).unwrap();
        let mut messages: Vec<String> = ["segacd", "psx", "neogeo", "pcenginecd", "saturn"]
            .iter()
            .filter_map(|s| crate::hostsys::find(s).and_then(|h| h.missing_bios(&dir)))
            .collect();
        messages.push("PC Engine CD needs a BIOS file in Roms/bios: syscard3.pce".into());
        assert!(messages.len() >= 3, "{messages:?}");
        for m in &messages {
            std::fs::write(&file, m).unwrap();
            let n = Notice::take_from(&file).unwrap();
            assert!(!n.report, "no report line under: {m}");
        }
        std::fs::write(&file, "The core could not load the game.").unwrap();
        assert!(Notice::take_from(&file).unwrap().report, "an unexpected failure keeps it");
    }
}
