//! Settings → Games → Game check: the state of the page and what a press asks for. The App runs the check on a thread
//! (`game_check::check`) and reports with an `Event`; painting is in the binary (`app_game_check.rs`). Three levels: the
//! groups (or the green result), a group's games, one game's detail.

use crate::game_check::{Finding, Fix, Group, Report};
use crate::pad::Button;

/// News for the page from its thread.
#[derive(Debug)]
pub enum Event {
    Progress { done: usize, total: usize, system: String },
    Done(Report),
    /// The list of systems could not be read.
    Failed,
}

/// What a press asks the App to do.
#[derive(Clone, Debug, PartialEq)]
pub enum Action {
    Nothing,
    Close,
    /// Look at everything again (X; and A on the offer).
    Start,
    /// Take this fix for the finding on screen.
    Fix(Fix),
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub enum Level {
    /// "12 new games": nothing runs until A.
    Offer(usize),
    Running,
    /// The system list could not be read.
    Failed,
    Groups,
    Items(Group),
    Detail(Group),
}

/// The game a notice sent the player here for (`notice::Go::GameCheck`): when the check is done, the page opens on its
/// finding (one about the file itself, else about its system's BIOS) instead of the list of groups.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Focus {
    /// The game's file name with its folder ("snes/Chrono Trigger (USA).sfc"): a finding's place ends with it, so a
    /// copy of the same name in another folder is not taken for it.
    pub file: String,
    /// The system as Game check names it (`systems_grid::short_name_of`): a BIOS finding of the system.
    pub system: String,
    /// The game's name, and what its notice said: when the check finds nothing about it (a file that is there and looks
    /// right but crashes its emulator), the page shows that on a row of its own (`Group::NotStarted`) instead of the
    /// groups, so A on the notice always lands on the game (Brick device check 02.12.2026).
    pub name: String,
    pub said: String,
    /// Its place as the check's own findings write it ("roms/psx/Collection/Game.cue"), for that row.
    pub place: String,
}

/// The row of a game Game check finds nothing about, opened from its notice: what happened.
pub const NOT_STARTED: &str = "It didn't start the last time you tried.";

impl Focus {
    /// A finding about the game's own file.
    fn own(&self, f: &Finding) -> bool {
        f.place.as_deref().is_some_and(|p| p == self.file || p.ends_with(&format!("/{}", self.file)))
    }

    /// The game's own finding first, then its missing emulator, else one about its system's BIOS (BIOS findings sort first).
    fn pick<'a>(&self, r: &'a Report) -> Option<&'a Finding> {
        let emulator = || {
            let (what, _) = r.lacking.iter().find(|(_, game)| game.ends_with(&self.file))?;
            r.findings.iter().find(|f| f.group == Group::Missing && f.what == *what)
        };
        r.findings.iter().find(|f| self.own(f)).or_else(emulator).or_else(|| r.findings.iter().find(|f| f.group == Group::Bios && f.system == self.system))
    }
}

pub struct GameCheckPage {
    pub level: Level,
    pub report: Option<Report>,
    /// (done, total, system) while it runs.
    pub progress: (usize, usize, String),
    /// Selected group row, selected row of the open group.
    pub group_sel: usize,
    pub item_sel: usize,
    /// Open on this game's finding when the check is done (`Focus`); kept while the page is open.
    pub focus: Option<Focus>,
    /// Opened for one game from its notice: B on that game's detail leaves Game check (back to where the player was,
    /// `App::game_check_input`) instead of going up to its group.
    pub b_leaves: bool,
    /// Opened by Y on Home's empty card (`App::open_game_check_from_home`): B on its first level goes back to Home, not
    /// into Settings. On the page, so it ends with it and a new check (the Add games offer) never inherits it.
    pub back_home: bool,
}

impl GameCheckPage {
    pub fn running() -> Self {
        GameCheckPage { level: Level::Running, report: None, progress: (0, 0, String::new()), group_sel: 0, item_sel: 0, focus: None, b_leaves: false, back_home: false }
    }

    /// A check for one game's sake: it runs over the whole card as always and then opens on that game's finding.
    pub fn running_for(focus: Focus) -> Self {
        GameCheckPage { focus: Some(focus), b_leaves: true, ..Self::running() }
    }

    pub fn offer(added: usize) -> Self {
        GameCheckPage { level: Level::Offer(added), ..Self::running() }
    }

    pub fn progress_label(&self) -> String {
        let (done, total, system) = &self.progress;
        match (*total, system.is_empty()) {
            (0, _) => String::new(),
            (1, true) => format!("{done} of 1 game"),
            (1, false) => format!("{done} of 1 game · {system}"),
            (_, true) => format!("{done} of {total} games"),
            (_, false) => format!("{done} of {total} games · {system}"),
        }
    }

    pub fn event(&mut self, e: Event) {
        match e {
            Event::Progress { done, total, system } => self.progress = (done, total, system),
            Event::Done(report) => {
                self.report = Some(report);
                self.level = Level::Groups;
                self.group_sel = 0;
                self.item_sel = 0;
                // Sent here for one game: its finding at once, B going back to its group as from any detail. A game
                // Game check finds nothing about stays on the groups (or All good), which says that much.
                // Kept for the page's life: X or a list read again opens on the game again.
                if let Some(focus) = self.focus.clone() {
                    let mut hit = self.report.as_ref().and_then(|r| focus.pick(r)).cloned();
                    if hit.is_none() && !focus.said.is_empty() {
                        let own = Finding {
                            group: Group::NotStarted,
                            name: focus.name.clone(),
                            system: focus.system.clone(),
                            what: NOT_STARTED.to_string(),
                            todo: focus.said.clone(),
                            place: Some(focus.place.clone()),
                            fix: None,
                        };
                        if let Some(r) = self.report.as_mut() {
                            r.findings.insert(0, own.clone());
                        }
                        hit = Some(own);
                    }
                    if let Some(hit) = hit {
                        let g = hit.group;
                        self.group_sel = self.groups().iter().position(|(r, _)| *r == g).unwrap_or(0);
                        self.item_sel = self.items(g).iter().position(|f| **f == hit).unwrap_or(0);
                        self.level = Level::Detail(g);
                    }
                }
            }
            Event::Failed => self.level = Level::Failed,
        }
    }

    /// The first list's rows. A green result has only its tips.
    pub fn groups(&self) -> Vec<(Group, usize)> {
        self.report.as_ref().map_or(Vec::new(), Report::groups)
    }

    pub fn items(&self, g: Group) -> Vec<&Finding> {
        self.report.as_ref().map_or(Vec::new(), |r| r.in_group(g))
    }

    pub fn finding(&self) -> Option<&Finding> {
        match self.level {
            Level::Detail(g) => self.items(g).get(self.item_sel).copied(),
            _ => None,
        }
    }

    /// A marks what is selected; the App's hints follow this.
    pub fn press(&mut self, b: Button, confirm: Button, cancel: Button) -> Action {
        let cancelled = b == cancel;
        match self.level {
            Level::Offer(_) => {
                if cancelled {
                    return Action::Close;
                }
                if b == confirm {
                    self.level = Level::Running;
                    return Action::Start;
                }
            }
            Level::Running => {
                if cancelled {
                    return Action::Close;
                }
            }
            Level::Failed => {
                if cancelled {
                    return Action::Close;
                }
                if b == Button::North {
                    self.level = Level::Running;
                    return Action::Start;
                }
            }
            Level::Groups => {
                let rows = self.groups();
                if cancelled {
                    return Action::Close;
                }
                if b == Button::North {
                    self.level = Level::Running;
                    self.progress = (0, 0, String::new());
                    return Action::Start;
                }
                if b == confirm {
                    if let Some((g, _)) = rows.get(self.group_sel) {
                        self.item_sel = 0;
                        self.level = Level::Items(*g);
                    }
                    return Action::Nothing;
                }
                self.group_sel = moved(self.group_sel, rows.len(), b);
            }
            Level::Items(g) => {
                let n = self.items(g).len();
                if cancelled {
                    self.level = Level::Groups;
                    return Action::Nothing;
                }
                if b == confirm && n > 0 {
                    self.level = Level::Detail(g);
                    return Action::Nothing;
                }
                self.item_sel = moved(self.item_sel, n, b);
            }
            Level::Detail(g) => {
                if cancelled && self.b_leaves {
                    return Action::Close;
                }
                if cancelled {
                    self.level = Level::Items(g);
                    return Action::Nothing;
                }
                if b == confirm {
                    if let Some(fix) = self.finding().and_then(|f| f.fix.clone()) {
                        return Action::Fix(fix);
                    }
                }
            }
        }
        Action::Nothing
    }

    /// The fix on screen was taken: the finding is gone, the page goes back to what is left.
    pub fn fixed(&mut self) {
        let Level::Detail(g) = self.level else { return };
        let Some(gone) = self.finding().cloned() else { return };
        if let Some(r) = self.report.as_mut() {
            r.findings.retain(|f| *f != gone);
        }
        let left = self.items(g).len();
        self.item_sel = self.item_sel.min(left.saturating_sub(1));
        self.level = if left > 0 { Level::Items(g) } else { Level::Groups };
        self.group_sel = self.group_sel.min(self.groups().len().saturating_sub(1));
    }

    /// What the UI sounds and the repaint watch.
    pub fn mark(&self) -> (Level, usize, usize, usize) {
        (self.level, self.group_sel, self.item_sel, self.progress.0)
    }
}

fn moved(sel: usize, n: usize, b: Button) -> usize {
    if n == 0 {
        return 0;
    }
    match b {
        Button::Up => (sel + n - 1) % n,
        Button::Down => (sel + 1) % n,
        Button::L1 => sel.saturating_sub(5),
        Button::R1 => (sel + 5).min(n - 1),
        _ => sel,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::game_check::demo;

    const A: Button = Button::East;
    const B: Button = Button::South;

    #[test]
    fn count_labels_follow_the_total_number_of_games() {
        let mut page = GameCheckPage::running();
        assert!(page.progress_label().is_empty());
        page.event(Event::Progress { done: 0, total: 1, system: String::new() });
        assert_eq!(page.progress_label(), "0 of 1 game");
        page.event(Event::Progress { done: 1, total: 1, system: "Game Boy".into() });
        assert_eq!(page.progress_label(), "1 of 1 game · Game Boy");
        page.event(Event::Progress { done: 1, total: 2, system: "Game Boy".into() });
        assert_eq!(page.progress_label(), "1 of 2 games · Game Boy");
        assert_eq!(Report { ready: 0, total: 1, ..Report::default() }.ready_label(), "0 of 1 game ready");
        assert_eq!(Report { ready: 1, total: 2, ..Report::default() }.ready_label(), "1 of 2 games ready");
    }

    #[test]
    fn an_offer_starts_nothing_until_a() {
        let mut p = GameCheckPage::offer(12);
        assert_eq!(p.press(Button::Down, A, B), Action::Nothing);
        assert_eq!(p.level, Level::Offer(12));
        assert_eq!(p.press(B, A, B), Action::Close, "not now");
        let mut p = GameCheckPage::offer(12);
        assert_eq!(p.press(A, A, B), Action::Start);
        assert_eq!(p.level, Level::Running);
    }

    #[test]
    fn groups_open_their_games_and_a_game_its_detail_and_b_comes_back_up() {
        let mut p = GameCheckPage::running();
        assert_eq!(p.press(B, A, B), Action::Close, "B stops a running check");
        p.event(Event::Done(demo(false)));
        assert!(p.groups().len() <= 8, "the first list stays within eight rows");
        let twice = p.groups().iter().position(|(g, _)| *g == Group::Twice).unwrap();
        for _ in 0..twice {
            p.press(Button::Down, A, B);
        }
        p.press(A, A, B);
        assert_eq!(p.level, Level::Items(Group::Twice));
        p.press(A, A, B);
        assert_eq!(p.level, Level::Detail(Group::Twice));
        let fix = p.press(A, A, B);
        assert!(matches!(fix, Action::Fix(Fix::Hide(_))), "{fix:?}");
        let before = p.report.as_ref().unwrap().findings.len();
        p.fixed();
        assert_eq!(p.report.as_ref().unwrap().findings.len(), before - 1);
        assert_eq!(p.level, Level::Groups, "the group was left empty");
        assert!(!p.groups().iter().any(|(g, _)| *g == Group::Twice));
        assert_eq!(p.press(B, A, B), Action::Close);
    }

    fn focus(file: &str, system: &str, said: &str) -> Focus {
        Focus { file: file.into(), system: system.into(), name: "Broken Demo".into(), said: said.into(), place: format!("roms/{file}") }
    }

    /// Y on Home's empty card opens a check whose B goes back to Home (`back_home`); a new check never inherits it
    /// (the Add games offer after it left Settings for Home).
    #[test]
    fn a_new_check_never_goes_back_home_by_itself() {
        assert!(!GameCheckPage::running().back_home);
        assert!(!GameCheckPage::offer(2).back_home);
    }

    #[test]
    fn a_check_for_one_game_opens_on_its_finding_and_b_leaves_it() {
        let report = demo(false);
        let wanted = report.findings.iter().find(|f| f.group != Group::Bios && f.place.is_some()).cloned().unwrap();
        let place = wanted.place.as_deref().unwrap();
        let file = place.splitn(2, '/').nth(1).unwrap().to_string();
        // The same file name in another folder is not this game.
        let mut other = GameCheckPage::running_for(focus(&format!("elsewhere/{}", place.rsplit('/').next().unwrap()), "Nowhere", ""));
        other.event(Event::Done(demo(false)));
        assert_eq!(other.level, Level::Groups);
        let mut p = GameCheckPage::running_for(focus(&file, "Nowhere", "Broken Demo didn't start."));
        p.event(Event::Done(report));
        assert_eq!(p.level, Level::Detail(wanted.group));
        assert_eq!(p.finding(), Some(&wanted), "the game's own finding is the one on screen");
        // Opened from the game's notice: B goes back where the player was, not up through Game check's lists.
        assert_eq!(p.press(B, A, B), Action::Close);
        // Opened from Settings, B goes up as always.
        let mut q = GameCheckPage::running();
        q.event(Event::Done(demo(false)));
        q.press(A, A, B);
        q.press(A, A, B);
        assert!(matches!(q.level, Level::Detail(_)));
        assert_eq!(q.press(B, A, B), Action::Nothing);
        assert!(matches!(q.level, Level::Items(_)));
        // A system without its BIOS: the BIOS finding of that system.
        let report = demo(false);
        let bios = report.findings.iter().find(|f| f.group == Group::Bios).cloned().unwrap();
        let mut p = GameCheckPage::running_for(focus("Nothing about it.iso", &bios.system, "x"));
        p.event(Event::Done(report));
        assert_eq!(p.finding().map(|f| &f.system), Some(&bios.system));
        // A game with its own finding on a system that also has one about its BIOS: its own wins.
        let mut both = GameCheckPage::running_for(focus("psx/Final Fantasy VII.cue", "PlayStation", "x"));
        both.event(Event::Done(demo(false)));
        assert_eq!(both.finding().map(|f| f.group), Some(Group::Discs));
    }

    /// One game of a console needs an emulator that isn't there, another crashed: only the first is told about the emulator.
    #[test]
    fn a_missing_emulator_is_told_only_to_the_games_that_need_it() {
        let what = "Game Boy Advance: its emulator (mGBA) is missing.";
        let mut report = demo(false);
        report.findings.push(Finding { group: Group::Missing, name: "Game Boy Advance".into(), system: "Game Boy Advance".into(), what: what.into(), todo: String::new(), place: None, fix: None });
        report.lacking.push((what.into(), "/storage/roms/gba/Needs mGBA.gba".into()));
        for (game, group) in [("gba/Needs mGBA.gba", Group::Missing), ("gba/Crashes.gba", Group::NotStarted)] {
            let mut p = GameCheckPage::running_for(focus(game, "Game Boy Advance", "It didn't start."));
            p.event(Event::Done(report.clone()));
            assert_eq!(p.level, Level::Detail(group), "{game}");
        }
    }

    /// Brick device check 02.12.2026: a game whose file looks right but crashes its emulator is nothing Game check finds
    /// by itself; A on its notice still lands on the game, with what the notice said. Red before: the list of groups.
    #[test]
    fn a_game_the_check_finds_nothing_about_gets_its_own_row_with_the_notices_words() {
        let said = "Broken Demo can't start: the emulator crashed while loading. Try again, or recopy the ROM to your SD card.";
        let mut p = GameCheckPage::running_for(focus("gba/Broken Demo.gba", "Game Boy Advance", said));
        p.event(Event::Done(demo(false)));
        assert_eq!(p.level, Level::Detail(Group::NotStarted));
        let f = p.finding().cloned().unwrap();
        assert_eq!((f.name.as_str(), f.what.as_str(), f.todo.as_str()), ("Broken Demo", NOT_STARTED, said));
        assert_eq!(f.place.as_deref(), Some("roms/gba/Broken Demo.gba"));
        assert!(!p.report.as_ref().unwrap().all_good(), "not All good while a game didn't start");
        assert_eq!(p.press(B, A, B), Action::Close);
        // Again (X, or the list read again): the same row, once.
        p.event(Event::Done(demo(false)));
        assert_eq!(p.report.as_ref().unwrap().in_group(Group::NotStarted).len(), 1);
        // Without the notice's words (a check opened from Settings): nothing is made up.
        let mut q = GameCheckPage::running_for(focus("gba/Broken Demo.gba", "Game Boy Advance", ""));
        q.event(Event::Done(demo(false)));
        assert_eq!(q.level, Level::Groups);
    }

    #[test]
    fn a_detail_without_a_fix_offers_nothing_and_x_looks_again() {
        let mut p = GameCheckPage::running();
        p.event(Event::Done(demo(false)));
        p.press(A, A, B);
        p.press(A, A, B);
        assert_eq!(p.press(A, A, B), Action::Nothing, "a BIOS is never fetched or fixed for the player");
        p.press(B, A, B);
        p.press(B, A, B);
        assert_eq!(p.press(Button::North, A, B), Action::Start);
        assert_eq!(p.level, Level::Running);
    }
}
