//! The first game ever started on this card: one line over it says how to get out. HOME is named nowhere else on the
//! way from the first start to the first game, and in a game START and SELECT are the game's (new-player walk 2026-11-02).
use std::path::Path;

pub const NOTE: &str = "HOME opens the menu: save, load, quit.";

/// The first start's last page says it too, in plain words (a first game that runs in RetroArch or another emulator has no line over it).
pub const LAST_PAGE_LINE: &str = "In a game, HOME opens the menu: save, load, quit.";

const MARK: &str = "home-told";
const OPEN_CASE_MARK: &str = "open-case-told";

/// The line over the shelf the first time a case stands open: what the little out-of-the-case game means.
pub const OPEN_CASE_NOTE: &str = "Open means your moment is waiting";

/// The lines over Home the first time the highlight lands on the Curator and on Just Play: both names mean nothing to a
/// newcomer (first-start walk 2026-11-04).
pub const CURATOR_NOTE: &str = "Curator: pick by mood, length, or what's new to you";
pub const JUST_PLAY_NOTE: &str = "Just Play: one press, the game you'd like now";

/// Whether a line on screen is one of Home's explanations: it goes with the page it explains, and never stands on the next.
pub fn home_note(line: &str) -> bool {
    [OPEN_CASE_NOTE, CURATOR_NOTE, JUST_PLAY_NOTE].contains(&line)
}
const CURATOR_MARK: &str = "curator-told";
const JUST_PLAY_MARK: &str = "just-play-told";
const DOLPHIN_MARK: &str = "dolphin-told";

/// Whether Dolphin's card is due before a GameCube or Wii game (`rescue::DialogKind::AppSetup`): once ever, never to a child.
pub fn tell_dolphin_once(data_dir: &Path) -> bool {
    tell_mark(data_dir, DOLPHIN_MARK)
}

/// Whether an emulator app's setup card is due before the first game in it (`rescue::SetupApp`): once per app, never to a
/// child. Dolphin keeps the mark it had before the other apps got cards.
pub fn tell_setup_once(data_dir: &Path, app: crate::rescue::SetupApp) -> bool {
    match app {
        crate::rescue::SetupApp::Dolphin => tell_dolphin_once(data_dir),
        other => tell_mark(data_dir, &format!("{}-told", other.key())),
    }
}

/// Whether the Curator row's line is due (once ever, never to a child). Written here, like the others.
pub fn tell_curator_once(data_dir: &Path) -> bool {
    tell_mark(data_dir, CURATOR_MARK)
}

/// Whether Just Play's line is due.
pub fn tell_just_play_once(data_dir: &Path) -> bool {
    tell_mark(data_dir, JUST_PLAY_MARK)
}

fn tell_mark(data_dir: &Path, name: &str) -> bool {
    let mark = data_dir.join(name);
    if mark.exists() || crate::kids::Config::load(data_dir).on {
        return false;
    }
    let _ = std::fs::write(mark, b"");
    true
}

/// Whether the first start's last page names HOME: not in Kids Mode (its own small pause menu, a child who can't read it).
pub fn told_on_last_page(data_dir: &Path) -> bool {
    !crate::kids::Config::load(data_dir).on
}

/// Whether to say it now: not in Kids Mode, which has its own small pause menu and a child who can't read it, and once
/// only. The mark is written here: a game that dies right after still counts as told.
pub fn tell_once(data_dir: &Path) -> bool {
    let mark = data_dir.join(MARK);
    if mark.exists() || crate::kids::Config::load(data_dir).on {
        return false;
    }
    let _ = std::fs::write(mark, b"");
    true
}

/// Whether to say now what an open case means: the first time one is on screen, once ever, never to a child (Kids Mode's
/// shelf has none of it). Written here, so a second start doesn't say it again.
pub fn tell_open_case_once(data_dir: &Path) -> bool {
    let mark = data_dir.join(OPEN_CASE_MARK);
    if mark.exists() || crate::kids::Config::load(data_dir).on {
        return false;
    }
    let _ = std::fs::write(mark, b"");
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_an_open_case_means_is_said_once_ever_and_not_to_a_child() {
        let dir = crate::testutil::TestDir::new("open-case-told");
        assert!(tell_open_case_once(&dir), "the first open case");
        assert!(!tell_open_case_once(&dir), "never again");
        // The other line has its own mark.
        assert!(tell_once(&dir), "HOME's line is told on its own");

        let kids = crate::testutil::TestDir::new("open-case-told-kids");
        crate::kids::Config { on: true, ..Default::default() }.save(&kids);
        assert!(!tell_open_case_once(&kids), "Kids Mode");
        assert!(!kids.join("open-case-told").exists(), "and nothing is marked there: the child's mode is not the player's first time");
    }

    #[test]
    fn the_curator_and_just_play_lines_are_said_once_each() {
        let dir = crate::testutil::TestDir::new("curator-told");
        assert!(tell_curator_once(&dir));
        assert!(!tell_curator_once(&dir), "never again");
        assert!(tell_just_play_once(&dir), "Just Play has its own mark");
        assert!(!tell_just_play_once(&dir));
        assert!(tell_dolphin_once(&dir), "Dolphin's card has its own mark");
        assert!(!tell_dolphin_once(&dir));
        // Each app with a setup card has its own once; Dolphin's is the mark it always had.
        use crate::rescue::SetupApp;
        assert!(!tell_setup_once(&dir, SetupApp::Dolphin), "Dolphin's mark is the old one");
        assert!(tell_setup_once(&dir, SetupApp::NetherSx2) && !tell_setup_once(&dir, SetupApp::NetherSx2));
        assert!(tell_setup_once(&dir, SetupApp::Azahar), "NetherSX2's card doesn't count for Azahar");
        let kids = crate::testutil::TestDir::new("curator-told-kids");
        crate::kids::Config { on: true, ..Default::default() }.save(&kids);
        assert!(!tell_curator_once(&kids) && !tell_just_play_once(&kids), "Kids Mode");
    }

    #[test]
    fn it_is_said_once_and_not_to_a_child() {
        let dir = crate::testutil::TestDir::new("first-game");
        assert!(tell_once(&dir), "the first game");
        assert!(!tell_once(&dir), "the second");

        let kids = crate::testutil::TestDir::new("first-game-kids");
        crate::kids::Config { on: true, ..Default::default() }.save(&kids);
        assert!(!tell_once(&kids), "Kids Mode");
    }

    #[test]
    fn the_last_page_names_home_except_in_kids_mode() {
        assert!(told_on_last_page(&crate::testutil::TestDir::new("first-game-page")));
        let kids = crate::testutil::TestDir::new("first-game-page-kids");
        crate::kids::Config { on: true, ..Default::default() }.save(&kids);
        assert!(!told_on_last_page(&kids));
    }
}
