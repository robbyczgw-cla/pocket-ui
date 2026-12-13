//! Settings › Help & tools › Organize multi-disc games: pure page state machine (preview -> confirm -> done).
//! Nothing here touches files or threads, so every transition is tested directly.

use crate::multidisc::{ApplyResult, DiscGroup, ScanPlan};
use crate::pad::Button;

/// Row title in Settings › Help & tools.
pub const ROW_NAME: &str = "Organize multi-disc games";
/// Short description under the Settings row.
pub const ROW_HELP: &str = "Group loose multi-disc games into .m3u playlists so each shows once on the shelf.";

/// Current state of the page.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Phase {
    Scanning,
    Preview(ScanPlan),
    Applying { total: usize },
    Done(ApplyResult),
    Failed(String),
}

/// Asynchronous results delivered from the worker thread.
#[derive(Debug)]
pub enum Event {
    Scanned(Result<ScanPlan, String>),
    Applied(ApplyResult),
}

/// Command returned from [`MultiDiscPage::press`] to the app shell.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Action {
    Nothing,
    Close,
    Rescan,
    Apply(ScanPlan),
}

pub struct MultiDiscPage {
    pub phase: Phase,
    pub sel: usize,
}

impl Default for MultiDiscPage {
    fn default() -> Self {
        Self::new()
    }
}

impl MultiDiscPage {
    pub fn new() -> Self {
        Self { phase: Phase::Scanning, sel: 0 }
    }

    pub fn preview_groups(&self) -> &[DiscGroup] {
        match &self.phase {
            Phase::Preview(plan) => &plan.groups,
            _ => &[],
        }
    }

    pub fn selected(&self) -> Option<&DiscGroup> {
        self.preview_groups().get(self.sel)
    }

    pub fn animating(&self) -> bool {
        matches!(self.phase, Phase::Scanning | Phase::Applying { .. })
    }

    pub fn mark(&self) -> (u8, usize, usize) {
        let kind = match &self.phase {
            Phase::Scanning => 0,
            Phase::Preview(_) => 1,
            Phase::Applying { .. } => 2,
            Phase::Done(_) => 3,
            Phase::Failed(_) => 4,
        };
        (kind, self.sel, self.preview_groups().len())
    }

    pub fn press(&mut self, b: Button, confirm: Button, cancel: Button) -> Action {
        match &self.phase {
            Phase::Scanning | Phase::Applying { .. } => {
                if b == cancel {
                    return Action::Close;
                }
                Action::Nothing
            }
            Phase::Preview(plan) => {
                let n = plan.groups.len();
                match b {
                    b if b == cancel => Action::Close,
                    Button::Up if n > 0 => {
                        self.sel = (self.sel + n - 1) % n;
                        Action::Nothing
                    }
                    Button::Down if n > 0 => {
                        self.sel = (self.sel + 1) % n;
                        Action::Nothing
                    }
                    Button::L1 if n > 0 => {
                        self.sel = self.sel.saturating_sub(5);
                        Action::Nothing
                    }
                    Button::R1 if n > 0 => {
                        self.sel = (self.sel + 5).min(n - 1);
                        Action::Nothing
                    }
                    Button::North => {
                        self.phase = Phase::Scanning;
                        self.sel = 0;
                        Action::Rescan
                    }
                    b if b == confirm && n > 0 => {
                        let plan = plan.clone();
                        self.phase = Phase::Applying { total: n };
                        Action::Apply(plan)
                    }
                    _ => Action::Nothing,
                }
            }
            Phase::Done(_) => {
                if b == cancel || b == confirm {
                    return Action::Close;
                }
                Action::Nothing
            }
            Phase::Failed(_) => match b {
                b if b == cancel => Action::Close,
                Button::North => {
                    self.phase = Phase::Scanning;
                    self.sel = 0;
                    Action::Rescan
                }
                _ => Action::Nothing,
            },
        }
    }

    pub fn event(&mut self, e: Event) {
        match e {
            Event::Scanned(Ok(plan)) => {
                self.sel = self.sel.min(plan.groups.len().saturating_sub(1));
                self.phase = Phase::Preview(plan);
            }
            Event::Scanned(Err(err)) => {
                self.sel = 0;
                self.phase = Phase::Failed(err);
            }
            Event::Applied(result) => {
                self.sel = 0;
                self.phase = Phase::Done(result);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::multidisc::demo_plan;

    const A: Button = Button::East;
    const B: Button = Button::South;

    #[test]
    fn preview_scrolls_confirms_and_closes_cleanly() {
        let mut p = MultiDiscPage::new();
        assert!(p.animating());
        let plan = demo_plan();
        let n = plan.groups.len();
        p.event(Event::Scanned(Ok(plan.clone())));
        assert!(!p.animating());
        assert_eq!(p.sel, 0);

        // Scroll down and wrap up.
        assert_eq!(p.press(Button::Down, A, B), Action::Nothing);
        assert_eq!(p.sel, 1);
        assert_eq!(p.press(Button::Up, A, B), Action::Nothing);
        assert_eq!(p.sel, 0);
        assert_eq!(p.press(Button::Up, A, B), Action::Nothing);
        assert_eq!(p.sel, n - 1);

        // Confirm triggers Apply with the scanned plan.
        assert_eq!(p.press(A, A, B), Action::Apply(plan));
        assert!(p.animating());

        // Done screen closes on A or B.
        p.event(Event::Applied(ApplyResult { created: n, systems: 3, skipped_existing: 0, failed: Vec::new() }));
        assert!(!p.animating());
        assert_eq!(p.press(A, A, B), Action::Close);
    }

    #[test]
    fn empty_preview_cannot_apply_and_x_rescans() {
        let mut p = MultiDiscPage::new();
        p.event(Event::Scanned(Ok(ScanPlan::default())));
        assert_eq!(p.press(A, A, B), Action::Nothing);
        assert_eq!(p.press(Button::North, A, B), Action::Rescan);
        assert!(matches!(p.phase, Phase::Scanning));
        assert_eq!(p.press(B, A, B), Action::Close);
    }
}
