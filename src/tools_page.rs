//! Settings → Tools: the state of the page and what a press asks for. The App finds the tools on a thread
//! (`tools::scan`), starts one as an app or runs a Store tool quietly, and reports back with an `Event`; painting is in
//! the binary (`app_tools.rs`). Nothing here touches the system, so every path is a plain test.

use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use crate::pad::Button;
use crate::tools::{self, Risk, Run, Tool};

/// Process-wide counter so closing and reopening Tools never reuses a quiet run's ID.
static NEXT_RUN_ID: AtomicU64 = AtomicU64::new(1);

fn next_run_id() -> u64 {
    NEXT_RUN_ID.fetch_add(1, Ordering::Relaxed)
}

/// News for the page from its threads.
#[derive(Debug)]
pub enum Event {
    /// The tools were found (`tools::scan`).
    Scanned(Vec<Tool>),
    /// A Store tool ran (`tools::run_quiet`): its unique run ID, script path, name and last line, or why it failed.
    Ran { run_id: u64, script: PathBuf, name: String, result: Result<String, String> },
}

/// The last result shown under a tool's heading; tagged with the script path so a completion from one tool never
/// appears beneath another script after toggling the filter or moving focus.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ToolMessage {
    pub script: Option<PathBuf>,
    pub text: String,
    pub error: bool,
}

/// What a press asks the App to do.
#[derive(Clone, Debug, PartialEq)]
pub enum Action {
    Nothing,
    Close,
    /// Look for the tools again.
    Rescan,
    /// Start this tool as an app (`Run::App`).
    Launch(Tool),
    /// Run this Store tool without a window (`Run::Quiet`), tagged with a unique run ID.
    RunQuiet { run_id: u64, tool: Tool },
}

#[derive(Default)]
pub struct ToolsPage {
    /// None while the first scan runs.
    pub tools: Option<Vec<Tool>>,
    /// System IDs that have games on this handheld, used to keep emulator tools relevant by default.
    pub present_systems: Vec<String>,
    /// False (default): hide out-of-focus ROCKNIX scripts, duplicates and unknown scripts behind a bottom toggle.
    pub show_all: bool,
    pub sel: usize,
    /// The visible row whose warning is showing: the next A starts it, anything else cancels.
    pub confirm: Option<usize>,
    /// A Store tool currently running: `(run_id, script)` so toggling the filter never shifts it and a stale
    /// completion from an earlier closed page can never clear a newer run.
    pub busy: Option<(u64, PathBuf)>,
    /// The last result: tagged with its script path, text, and whether it is an error.
    pub message: Option<ToolMessage>,
}

impl ToolsPage {
    pub fn new() -> ToolsPage {
        ToolsPage::default()
    }

    pub fn with_systems(present_systems: Vec<String>) -> ToolsPage {
        ToolsPage { present_systems, ..ToolsPage::default() }
    }

    /// Tools currently shown (either cozy-relevant tools, or every scanned tool when `show_all` is on).
    pub fn visible_tools(&self) -> Vec<&Tool> {
        let Some(all) = self.tools.as_ref() else { return Vec::new() };
        if self.show_all {
            all.iter().collect()
        } else {
            all.iter().filter(|t| tools::shown_by_default(t, &self.present_systems)).collect()
        }
    }

    /// How many scanned tools are filtered out by the cozy default.
    pub fn hidden_count(&self) -> usize {
        let Some(all) = self.tools.as_ref() else { return 0 };
        all.iter().filter(|t| !tools::shown_by_default(t, &self.present_systems)).count()
    }

    /// True when the bottom "Show all system tools" toggle row is shown.
    pub fn has_toggle(&self) -> bool {
        self.hidden_count() > 0
    }

    /// Total rows on the page (visible tools + the bottom toggle when any tool is filtered).
    pub fn len(&self) -> usize {
        self.visible_tools().len() + usize::from(self.has_toggle())
    }

    pub fn is_empty(&self) -> bool {
        self.tools.as_ref().is_none_or(Vec::is_empty)
    }

    pub fn is_toggle_selected(&self) -> bool {
        self.has_toggle() && self.sel == self.visible_tools().len()
    }

    pub fn selected(&self) -> Option<&Tool> {
        let visible = self.visible_tools();
        visible.get(self.sel).copied()
    }

    pub fn is_busy_tool(&self, tool: &Tool) -> bool {
        self.busy.as_ref().is_some_and(|(_, p)| *p == tool.script)
    }

    /// Result message to display under `tool`'s heading, only when it belongs to `tool`.
    pub fn message_for(&self, tool: &Tool) -> Option<(&str, bool)> {
        let msg = self.message.as_ref()?;
        msg.script.as_ref().is_none_or(|p| *p == tool.script).then_some((msg.text.as_str(), msg.error))
    }

    fn clear_unscoped_message(&mut self) {
        if self.message.as_ref().is_some_and(|m| m.script.is_none()) {
            self.message = None;
        }
    }

    pub fn press(&mut self, b: Button, confirm: Button, cancel: Button) -> Action {
        let n = self.len();
        let before = self.sel;
        match b {
            b if b == cancel => {
                if self.confirm.take().is_some() {
                    return Action::Nothing;
                }
                return Action::Close;
            }
            Button::Up if n > 0 => self.sel = (self.sel + n - 1) % n,
            Button::Down if n > 0 => self.sel = (self.sel + 1) % n,
            Button::L1 => self.sel = self.sel.saturating_sub(5),
            Button::R1 if n > 0 => self.sel = (self.sel + 5).min(n - 1),
            Button::Left | Button::Right if self.is_toggle_selected() => {
                self.toggle_all();
                return Action::Nothing;
            }
            Button::North if self.busy.is_none() => {
                self.confirm = None;
                self.message = None;
                // "Looking for tools…" until the scan answers, as on opening: X shows it did something, also when the
                // answer is the same (the navigation explorer, 2026-11-07).
                self.tools = None;
                return Action::Rescan;
            }
            b if b == confirm => {
                if self.is_toggle_selected() {
                    self.toggle_all();
                    return Action::Nothing;
                }
                return self.start();
            }
            _ => {}
        }
        if self.sel != before {
            self.confirm = None;
            self.clear_unscoped_message();
        }
        Action::Nothing
    }

    fn toggle_all(&mut self) {
        self.show_all = !self.show_all;
        self.confirm = None;
        self.clear_unscoped_message();
        // Keep focus on the toggle row so pressing A again immediately flips back.
        self.sel = self.len().saturating_sub(1);
    }

    /// A on the selected tool: a risky one shows its warning first; a Store tool that runs blocks the others.
    fn start(&mut self) -> Action {
        if self.busy.is_some() {
            return Action::Nothing;
        }
        let Some(tool) = self.selected().cloned() else { return Action::Nothing };
        if matches!(tool.risk, Risk::Warn(_)) && self.confirm != Some(self.sel) {
            self.confirm = Some(self.sel);
            return Action::Nothing;
        }
        self.confirm = None;
        self.message = None;
        match tool.run {
            Run::App => Action::Launch(tool),
            Run::Quiet => {
                let run_id = next_run_id();
                self.busy = Some((run_id, tool.script.clone()));
                Action::RunQuiet { run_id, tool }
            }
        }
    }

    pub fn event(&mut self, e: Event) {
        match e {
            Event::Scanned(tools) => {
                // The same tool (or the bottom toggle) stays selected when the list changes under it.
                let was_toggle = self.is_toggle_selected();
                let was = self.selected().map(|t| t.script.clone());
                self.confirm = None;
                self.tools = Some(tools);
                if was_toggle && self.has_toggle() {
                    self.sel = self.len() - 1;
                } else {
                    let visible = self.visible_tools();
                    self.sel = was
                        .and_then(|s| visible.iter().position(|t| t.script == s))
                        .unwrap_or(0)
                        .min(self.len().saturating_sub(1));
                }
            }
            Event::Ran { run_id, script, name, result } => {
                // Ignore stale completions from a previous page or superseded run.
                if self.busy.as_ref().is_none_or(|(id, _)| *id != run_id) {
                    return;
                }
                self.busy = None;
                // The tool's name is the heading above the message already.
                println!("tools: {name} said {result:?}");
                self.message = Some(match result {
                    Ok(text) => ToolMessage { script: Some(script), text, error: false },
                    Err(text) => ToolMessage { script: Some(script), text, error: true },
                });
            }
        }
    }

    /// The hint for A.
    pub fn a_hint(&self) -> &'static str {
        if self.is_toggle_selected() {
            return "Change";
        }
        match self.selected() {
            None => "Start",
            Some(_) if self.confirm == Some(self.sel) => "Start anyway",
            Some(t) if t.run == Run::Quiet => "Run",
            Some(_) => "Start",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tools::{demo, Group};

    const A: Button = Button::East;
    const B: Button = Button::South;

    fn page() -> ToolsPage {
        let mut p = ToolsPage::new();
        p.show_all = true;
        p.event(Event::Scanned(demo()));
        p
    }

    fn at(p: &mut ToolsPage, name: &str) {
        p.sel = p.visible_tools().iter().position(|t| t.name == name).unwrap();
    }

    #[test]
    fn a_safe_tool_starts_with_one_press_a_risky_one_with_two() {
        let mut p = page();
        at(&mut p, "Dolphin");
        assert!(matches!(p.press(A, A, B), Action::Launch(t) if t.name == "Dolphin"));
        at(&mut p, "Cloud backup");
        assert_eq!(p.press(A, A, B), Action::Nothing, "the warning first");
        assert_eq!(p.confirm, Some(p.sel));
        assert_eq!(p.a_hint(), "Start anyway");
        assert!(matches!(p.press(A, A, B), Action::Launch(t) if t.name == "Cloud backup"));
        assert_eq!(p.confirm, None);
    }

    #[test]
    fn b_or_moving_takes_the_warning_back_and_b_then_leaves() {
        let mut p = page();
        at(&mut p, "Remove ._ files");
        p.press(A, A, B);
        assert_eq!(p.press(B, A, B), Action::Nothing);
        assert_eq!(p.confirm, None);
        p.press(A, A, B);
        p.press(Button::Down, A, B);
        assert_eq!(p.confirm, None, "moving away cancels");
        assert_eq!(p.press(B, A, B), Action::Close);
    }

    /// The navigation explorer, 2026-11-07: X "Look again" on a page with no tools changed nothing a player could see.
    /// It says "Looking for tools…" again until the scan answers, as on opening.
    #[test]
    fn looking_again_shows_the_look_until_the_scan_answers() {
        let mut p = page();
        assert_eq!(p.press(Button::North, A, B), Action::Rescan);
        assert!(p.tools.is_none(), "looking");
        p.event(Event::Scanned(Vec::new()));
        assert_eq!(p.tools.as_ref().map(Vec::len), Some(0));
    }

    #[test]
    fn a_store_tool_runs_quietly_and_says_what_it_printed() {
        let mut p = page();
        at(&mut p, "Storage report");
        let (run_id, script) = match p.press(A, A, B) {
            Action::RunQuiet { run_id, tool } if tool.group == Group::Store => (run_id, tool.script),
            other => panic!("expected RunQuiet, got {other:?}"),
        };
        assert_eq!(p.press(A, A, B), Action::Nothing, "one at a time");
        assert_eq!(p.press(Button::North, A, B), Action::Nothing, "no rescan while it runs");
        p.event(Event::Ran { run_id, script, name: "Storage report".into(), result: Ok("Free: 12 GB".into()) });
        assert_eq!(p.busy, None);
        assert_eq!(p.message_for(p.selected().unwrap()), Some(("Free: 12 GB", false)));
    }

    #[test]
    fn quiet_tool_result_stays_scoped_and_survives_returning_to_its_row() {
        let mut p = ToolsPage::with_systems(vec!["gba".into(), "gc".into()]);
        p.event(Event::Scanned(demo()));
        at(&mut p, "Storage report");
        let (run_id, storage_tool) = match p.press(A, A, B) {
            Action::RunQuiet { run_id, tool } => (run_id, tool),
            other => panic!("expected RunQuiet, got {other:?}"),
        };
        // Navigate to the bottom toggle with press(), turn Show all on, and step to Terminal while it runs.
        while !p.is_toggle_selected() {
            p.press(Button::Down, A, B);
        }
        p.press(A, A, B);
        assert!(p.show_all);
        while p.selected().map(|t| t.name.as_str()) != Some("Terminal") {
            p.press(Button::Up, A, B);
        }
        let terminal_tool = p.selected().unwrap().clone();
        // Storage report finishes: hidden under Terminal's heading.
        p.event(Event::Ran {
            run_id,
            script: storage_tool.script.clone(),
            name: storage_tool.name.clone(),
            result: Ok("Free: 12 GB".into()),
        });
        assert_eq!(p.busy, None);
        assert_eq!(p.message_for(&terminal_tool), None);
        // Toggle Show all back off and navigate back to Storage report via press(): result is still visible.
        while !p.is_toggle_selected() {
            p.press(Button::Down, A, B);
        }
        p.press(A, A, B);
        assert!(!p.show_all);
        while p.selected().map(|t| t.name.as_str()) != Some("Storage report") {
            p.press(Button::Up, A, B);
        }
        assert_eq!(p.message_for(p.selected().unwrap()), Some(("Free: 12 GB", false)));
    }

    #[test]
    fn stale_completion_from_a_closed_page_does_not_clear_a_newer_run() {
        // First page starts Storage report, then player backs out while it is still running.
        let mut first = page();
        at(&mut first, "Storage report");
        let (old_id, tool) = match first.press(A, A, B) {
            Action::RunQuiet { run_id, tool } => (run_id, tool),
            other => panic!("expected RunQuiet, got {other:?}"),
        };
        assert_eq!(first.press(B, A, B), Action::Close);

        // Player reopens Tools: an idle page ignores the old completion.
        let mut reopened = page();
        at(&mut reopened, "Storage report");
        reopened.event(Event::Ran {
            run_id: old_id,
            script: tool.script.clone(),
            name: tool.name.clone(),
            result: Ok("stale".into()),
        });
        assert_eq!(reopened.message, None);

        // Player starts Storage report again (same script, new run ID): the old completion cannot clear busy.
        let new_id = match reopened.press(A, A, B) {
            Action::RunQuiet { run_id, .. } => run_id,
            other => panic!("expected RunQuiet, got {other:?}"),
        };
        assert_ne!(old_id, new_id);
        reopened.event(Event::Ran {
            run_id: old_id,
            script: tool.script.clone(),
            name: tool.name.clone(),
            result: Ok("stale".into()),
        });
        assert!(reopened.is_busy_tool(&tool), "older completion must not clear newer busy state");
        assert_eq!(reopened.message, None);

        // The matching completion clears busy and shows the new result.
        reopened.event(Event::Ran {
            run_id: new_id,
            script: tool.script.clone(),
            name: tool.name.clone(),
            result: Ok("fresh".into()),
        });
        assert_eq!(reopened.busy, None);
        assert_eq!(reopened.message_for(&tool), Some(("fresh", false)));
    }

    #[test]
    fn a_new_list_keeps_the_selected_tool() {
        let mut p = page();
        at(&mut p, "Terminal");
        let mut fewer = demo();
        fewer.retain(|t| t.name != "Dolphin");
        p.event(Event::Scanned(fewer));
        assert_eq!(p.selected().unwrap().name, "Terminal");
        p.event(Event::Scanned(Vec::new()));
        assert_eq!((p.sel, p.selected()), (0, None));
        assert_eq!(p.press(A, A, B), Action::Nothing);
        assert_eq!(p.press(Button::Down, A, B), Action::Nothing);
    }

    #[test]
    fn default_view_hides_extra_system_tools_and_bottom_toggle_reveals_them() {
        let mut p = ToolsPage::with_systems(vec!["gba".into(), "gc".into()]);
        p.event(Event::Scanned(demo()));
        assert!(!p.show_all);
        assert!(p.has_toggle());
        let names: Vec<String> = p.visible_tools().iter().map(|t| t.name.clone()).collect();
        let has = |n: &str| names.iter().any(|x| x == n);
        assert!(has("Dolphin") && has("Calibrate gamepad") && has("File manager") && has("Remove ._ files"));
        assert!(!has("Terminal") && !has("Test gamepad") && !has("Cloud backup") && !has("Azahar"));
        // Step up once from row 0 wraps directly to the bottom toggle row.
        p.press(Button::Up, A, B);
        assert!(p.is_toggle_selected());
        assert_eq!(p.a_hint(), "Change");
        // Pressing A toggles Show all on; every tool appears.
        assert_eq!(p.press(A, A, B), Action::Nothing);
        assert!(p.show_all);
        assert!(p.is_toggle_selected());
        assert_eq!(p.visible_tools().len(), demo().len());
        // Left toggles it back off.
        assert_eq!(p.press(Button::Left, A, B), Action::Nothing);
        assert!(!p.show_all);
        assert!(p.is_toggle_selected());
        assert_eq!(p.visible_tools().len(), names.len());
    }
}
