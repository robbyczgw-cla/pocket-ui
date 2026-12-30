//! Part of the pocket-ui binary: what pocket-ui asked its running pocket-core game to end with, and what became of it
//! (`pocket_ui::exit_receipt`); the hand-over between two pocket-core games in the switcher (`pocket_ui::fast_switch`), and the
//! way back to the shelf after the pause menu's Quit. Kept out of main.rs so `launch`, `game_exited`, the pause menu and the
//! switcher only carry hooks.
//!
//! There is one order at a time, with its number. Three things answer it: the game's line in the pipe, its receipt and its
//! end. The first two are looked at together ([`App::order_tick`]), so that a pipe or a file that broke changes nothing but
//! the time it takes. Without an answer the player is asked; no time that went by ends a game (`control::Consent`).

use std::num::NonZeroU64;

use std::path::PathBuf;
use std::time::{Duration, Instant};

use pocket_ui::control::{self, Consent, DiscardConfirmed};
use pocket_ui::core_command::Quit;
use pocket_ui::exit_receipt::{self, Again, Receipt, ReceiptFor, Verdict};
use pocket_ui::fast_switch::{self, Ending, Game, PocketCoreGroup};
use pocket_ui::quit::{self, Escalation, Silence};
use pocket_ui::save_trouble::Unsaved;

use super::{App, Page, host_bin};

/// How often an open order is looked after.
const LOOK: Duration = Duration::from_millis(100);

/// A game that handed over (`saved`) or closed (`closed`) and whose process is still ending.
struct Draining {
    group: PocketCoreGroup,
    /// That its saves are on the card: why a teardown that hangs may be ended.
    proof: ReceiptFor,
    /// Its core (`fast_switch::Game::core`): what may start while it ends (`launch_drains`).
    core: String,
    system: String,
    path: PathBuf,
    /// The Quit's deadline carries on: SIGTERM, then SIGKILL, if the teardown hangs.
    quit: Escalation,
    since: Instant,
}

/// What the game was asked to end for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum For {
    Shelf,
    /// The switcher's next game.
    NextGame,
    /// Its own new start with other options (`app_core_reload`).
    Relaunch,
}

/// The order out to the running game.
struct Asked {
    group: PocketCoreGroup,
    token: NonZeroU64,
    kind: Quit,
    what: For,
    /// Why it may be ended by a signal once its time is up; None until its save is proven or the player gave it up.
    consent: Option<Consent>,
    /// Its line in the pipe, which can be here before the receipt is read.
    line: Option<Ending>,
}

#[derive(Default)]
pub(crate) struct FastSwitch {
    /// The running pocket-core game, as it was started.
    game: Option<PocketCoreGroup>,
    /// The order it got, until it is answered or the game ends.
    asked: Option<Asked>,
    /// The last order's number: its answer can come on two ways.
    last: Option<NonZeroU64>,
    /// The last game got `quit nosave` from the player.
    given_up: bool,
    /// True while `game_exited` runs for a game whose line came: its process still runs, but its saves are done.
    pub(crate) handed_over: bool,
    /// The same, and the next game is the pocket-core game the switcher asked for (`quit_for_handoff`).
    to_next_game: bool,
    draining: Vec<Draining>,
    /// The game was asked to quit by its own command while the pause menu was up (`quit_to_shelf`): pocket-ui is
    /// in front and focused already, so its end needs no `swaymsg` (`ui_in_front`).
    in_front: bool,
}

impl App {
    /// The switcher's Quit for `target` as a hand-over, when the running game and `target` allow it
    /// (`fast_switch::overlap_allowed`). False: nothing was sent, quit the usual way. True also when the order couldn't be
    /// delivered: then it is open, and a second one the usual way would be a second try at the save.
    pub(crate) fn quit_for_handoff(&mut self, target: &(String, String, PathBuf)) -> bool {
        let Some(run) = self.running.as_ref().filter(|_| fast_switch::enabled()) else { return false };
        if !run.hosted() || self.menu.as_ref().is_none_or(|m| m.quitting) {
            return false;
        }
        let host = std::path::Path::new(host_bin()).exists();
        // A setting changed during play (e.g. Mode 7) affects only the next start.
        let Some(sys) = self.systems.iter().find(|s| pocket_ui::region_pairs::same_shelf(&s.name, &target.0)) else { return false };
        let (new_emu, new_core) = self.route(sys, Some(&target.2), host);
        let old = Game { emulator: &run.emulator, core: &run.core, system: &run.system, rom: &run.path };
        let new = Game { emulator: &new_emu, core: &new_core, system: &target.0, rom: &target.2 };
        if !fast_switch::overlap_allowed(old, new) {
            return false;
        }
        self.order(Quit::ForSwitch, For::NextGame)
    }

    /// The pause menu's Quit for a pocket-core game. A core that may hand over (`fast_switch::may_hand_over`) gets
    /// `quit handoff`: the shelf comes back as soon as its exit save is on the card and the CPU and fan are back
    /// (`game_saved`), while its core, GL, window and sound stream tear down next to it, which on the device takes
    /// longer than the save. Any other core gets `quit save`, and the shelf comes back when it has closed (`game_closed`),
    /// without the wait for its process to end. `moment`: with a new Continue (Settings > Continue where I quit).
    /// False: there is no game to ask.
    pub(crate) fn quit_to_shelf(&mut self, moment: bool) -> bool {
        let Some(run) = self.running.as_ref() else { return false };
        let hands_over = fast_switch::enabled() && fast_switch::may_hand_over(&run.core, &run.system);
        self.order(if !moment { Quit::SkipResume } else if hands_over { Quit::ForSwitch } else { Quit::Save }, For::Shelf)
    }

    /// pocket-core ends to start again with other core options (`app_core_reload`): never a hand-over, since the new start
    /// opens the same saves. False: there is no game to ask.
    pub(crate) fn quit_to_relaunch(&mut self) -> bool {
        self.order(Quit::Relaunch, For::Relaunch)
    }

    /// The player chose to end the game without its save, in the question that says what is lost (`app_save_trouble`).
    pub(crate) fn quit_without_saving(&mut self) -> bool {
        self.order(Quit::Discard, For::Shelf)
    }

    /// Sends the running game an order: noted first, so no answer comes to an unknown one. An order that
    /// can't be delivered is an open one like any other. False: there is no game that could answer.
    fn order(&mut self, kind: Quit, what: For) -> bool {
        let Some(run) = self.running.as_ref().filter(|r| r.hosted()) else { return false };
        let Some(group) = self.fast.game.clone().filter(|g| Some(g.pgid()) == run.pgid && g.is_there()) else { return false };
        let token = exit_receipt::new_token();
        exit_receipt::clear(&exit_receipt::file());
        let consent = (kind == Quit::Discard).then(|| Consent::Player(DiscardConfirmed::by_player(&group, token)));
        let given_up = consent.is_some();
        self.fast.asked = Some(Asked { group, token, kind, what, consent, line: None });
        self.fast.last = Some(token);
        // pocket-ui is in front already: the game ends behind its menu.
        self.fast.in_front = true;
        let heard = control::ask_to_quit(kind, token);
        println!("quit: order {} {token}{}", kind.word(), if heard { "" } else { ", not delivered" });
        let now = Instant::now();
        self.quit = Some(if given_up { Escalation::new(now, if heard { quit::WINDOW_GRACE } else { quit::ANSWER_WAIT }) } else { Escalation::answer(now, heard) });
        if let Some(menu) = self.menu.as_mut() {
            menu.page = Page::Main;
            menu.quitting = true;
            menu.discarding = matches!(kind, Quit::SkipResume | Quit::Discard);
            menu.applying = what == For::Relaunch;
        }
        true
    }

    /// Looks after the open order: its receipt, its deadlines. Returns when to look again.
    pub(crate) fn order_tick(&mut self, now: Instant) -> Option<Instant> {
        let asked = self.fast.asked.as_mut()?;
        let (pgid, token) = (asked.group.pgid(), asked.token);
        let file = exit_receipt::file();
        if asked.consent.is_none() {
            if exit_receipt::read_exit(&file, pgid, token).is_some_and(|r| r.alive) {
                self.game_stays(pgid, token);
                return None;
            }
            if let Some(proof) = ReceiptFor::read(&file, &asked.group, token) {
                asked.consent = Some(Consent::Saved(proof));
                if let Some(q) = self.quit.as_mut() {
                    q.proven(now);
                }
                if let Some(line) = asked.line.take() {
                    self.take_over(line, pgid);
                    return None;
                }
            }
        }
        let q = self.quit.as_mut()?;
        // Never a writer: the card can be slow for reasons of its own.
        if fast_switch::saving_now(pgid) {
            q.still_saving(now);
        }
        match q.silence(now) {
            Some(Silence::AskAgain) => {
                println!("quit: no answer to order {token}; asked again");
                control::ask_to_quit(asked.kind, token);
            }
            Some(Silence::Question) => {
                println!("quit: no answer to order {token}; the player decides");
                self.ask_about_quit(Unsaved::Silent);
                return None;
            }
            None => {}
        }
        if let (Some(sig), Some(why)) = (q.due(now), asked.consent.as_ref()) {
            println!("quit: the game didn't end in time; {sig:?} to it");
            control::terminate_game(&asked.group, why, sig);
        }
        Some(now + LOOK)
    }

    /// Game `pgid` goes on, paused, after the order `token`: its save isn't confirmed on the card. Everything that waited for
    /// its end is taken back, and the menu asks. A number that isn't ours is the game's own wish (its window was closed,
    /// SELECT + START): then the menu opens for the question.
    pub(crate) fn game_stays(&mut self, pgid: i32, token: NonZeroU64) {
        let answer = exit_receipt::read_exit(&exit_receipt::file(), pgid, token);
        println!("quit: game {pgid} stays after order {token} ({:?})", answer.map(|r| r.verdict));
        if !self.fast.asked.as_ref().is_some_and(|a| a.group.pgid() == pgid && a.token == token) {
            // Not an answer that was read already, nor one to a power off, which asks for itself.
            let own_wish = self.fast.asked.is_none() && self.fast.last != Some(token) && self.menu.is_none() && self.sleep.overlay().is_none();
            if own_wish && self.running.as_ref().is_some_and(|r| r.pgid == Some(pgid)) {
                self.open_menu();
                self.ask_about_quit(unsaved(answer));
            }
            return;
        }
        if self.fast.asked.as_ref().is_some_and(|a| a.what == For::Relaunch) {
            // Continue goes on in the running core, the options wait for the next start.
            self.take_back_quit();
            if let Some(menu) = self.menu.as_mut() {
                menu.emu_note = Some("Couldn't save the game, so the new options apply at its next start.".into());
            }
            pocket_ui::ui_sound::refuse();
            self.request_redraw();
            return;
        }
        self.ask_about_quit(unsaved(answer));
    }

    /// The order is no more: neither the next game nor a new start comes of it, and the menu is the player's again.
    fn take_back_quit(&mut self) {
        let asked = self.fast.asked.take();
        self.fast.in_front = false;
        self.quit = None;
        self.switch_to = None;
        self.switcher = None;
        if asked.is_some_and(|a| a.what == For::Relaunch) {
            self.reapply = None;
            if let Some(run) = self.running.as_mut() {
                run.started_with.refuse();
            }
        }
        if let Some(menu) = self.menu.as_mut() {
            (menu.quitting, menu.discarding, menu.applying) = (false, false, false);
            if let Some(g) = menu.frozen {
                control::pause_game(g);
            }
        }
    }

    /// The question on the pause menu, Keep playing first. A child isn't asked: its game goes on.
    fn ask_about_quit(&mut self, why: Unsaved) {
        self.take_back_quit();
        if self.kids_live() {
            self.resume_game(None);
        } else if let Some(menu) = self.menu.as_mut() {
            menu.page = Page::QuitUnsaved { sel: 0, why };
            pocket_ui::ui_sound::refuse();
        }
        self.request_redraw();
    }

    /// A game started (`launch`): who may answer orders, when it is pocket-core's.
    pub(crate) fn core_game_started(&mut self) {
        self.fast.game = self.running.as_ref().filter(|r| r.hosted()).and_then(|r| r.pgid).and_then(PocketCoreGroup::of);
        (self.fast.asked, self.fast.given_up) = (None, false);
    }

    /// Whether the player ended the last game without its save: nothing to be told about it.
    pub(crate) fn core_game_given_up(&self) -> bool {
        self.fast.given_up
    }

    /// The running game has ended (`game_exited`): whether its new start was asked for and its moment is proven to be on the
    /// card, and whether it asked for a new start itself. Both once.
    pub(crate) fn core_game_ended(&mut self) -> (bool, Option<Again>) {
        let asked = self.fast.asked.take();
        self.fast.given_up = asked.as_ref().is_some_and(|a| a.kind == Quit::Discard);
        let saved = asked.filter(|a| a.what == For::Relaunch).is_some_and(|a| matches!(a.consent, Some(Consent::Saved(_))) || ReceiptFor::read(&exit_receipt::file(), &a.group, a.token).is_some());
        (saved, self.fast.game.take().and_then(|g| exit_receipt::take_again(&exit_receipt::again_file(), &g)))
    }

    /// When a game has ended: whether pocket-ui is in front already, so `game_exited` needn't put it there with a
    /// `swaymsg` (after a hand-over, or a Quit by pocket-core's own command; not after RetroArch or a closed window,
    /// which took the focus to quit). Asked once per game end.
    pub(crate) fn ui_in_front(&mut self) -> bool {
        std::mem::take(&mut self.fast.in_front) || self.fast.handed_over
    }

    /// When a game has ended: PipeWire's quantum stays as it is for the next pocket-core game, which starts now
    /// (a hand-over in the switcher). Everywhere else pocket-ui puts it back: the old process leaves it to us.
    pub(crate) fn quantum_stays(&self) -> bool {
        self.fast.handed_over && self.fast.to_next_game
    }

    /// pocket-core `pgid` announced its exit save: if it is the game asked to hand over, it ends here for
    /// pocket-ui (the switcher starts the next game) while its process finishes on its own.
    pub(crate) fn game_saved(&mut self, pgid: i32) {
        self.take_over(Ending::Saved, pgid);
    }

    /// pocket-core `pgid` has closed everything and only its process is left: if we asked it to quit, it ends here for
    /// pocket-ui the same way. Its process stays in `draining` until it has really ended.
    pub(crate) fn game_closed(&mut self, pgid: i32) {
        self.take_over(Ending::Closed, pgid);
    }

    /// The game's line alone frees nothing: only with the proof that its saves are on the card.
    fn take_over(&mut self, line: Ending, pgid: i32) {
        let running = self.running.as_ref().and_then(|r| r.pgid);
        let Some(asked) = self.fast.asked.as_mut().filter(|a| fast_switch::enabled() && a.what != For::Relaunch) else { return };
        if !fast_switch::takes_over(line, pgid, running, Some((asked.group.pgid(), asked.kind == Quit::ForSwitch))) {
            return;
        }
        let Some(proof) = ReceiptFor::read(&exit_receipt::file(), &asked.group, asked.token) else {
            // It may only be on its way (`order_tick`). A game that ends without it ends with its process.
            asked.line = Some(line);
            return;
        };
        fast_switch::mark(if line == Ending::Closed { "hand-over received (closed)" } else { "hand-over received" });
        let Some(Asked { group, what, .. }) = self.fast.asked.take() else { return };
        self.fast.game = None;
        let now = Instant::now();
        let mut quit = self.quit.take().unwrap_or_else(|| Escalation::answer(now, true));
        quit.proven(now);
        let Some(run) = self.running.as_ref() else { return };
        let secs = run.started.elapsed().as_secs();
        self.fast.draining.push(Draining { group, proof, core: run.core.clone(), system: run.system.clone(), path: run.path.clone(), quit, since: now });
        // A game that closed has put PipeWire's quantum back already.
        (self.fast.handed_over, self.fast.to_next_game) = (true, what == For::NextGame && line == Ending::Saved);
        self.game_exited(secs, true, pocket_ui::fallback::StartOutcome::Shown, false);
        (self.fast.handed_over, self.fast.to_next_game) = (false, false);
    }

    /// A game's process ended: true when it was one that had handed over or closed already (its session is
    /// counted, the fan and the notices are done: nothing more to do for it).
    pub(crate) fn drained(&mut self, pgid: Option<i32>, ok: bool) -> bool {
        let Some(at) = pgid.and_then(|g| self.fast.draining.iter().position(|d| d.group.pgid() == g)) else { return false };
        let d = self.fast.draining.remove(at);
        fast_switch::mark("hand-over: old game's process ended");
        println!(
            "hand-over: {} ended {:.0} ms after its hand-over{}",
            d.path.display(),
            d.since.elapsed().as_secs_f32() * 1000.0,
            if ok { "" } else { " (with an error; its save was complete)" }
        );
        true
    }

    /// Stops a game that hangs while ending after its hand-over, like any game that ignores Quit. Returns when
    /// to look again.
    pub(crate) fn drain_tick(&mut self, now: Instant) -> Option<Instant> {
        for d in &mut self.fast.draining {
            if let Some(sig) = d.quit.due(now) {
                println!("switcher: {} still ending, {sig:?}", d.path.display());
                control::terminate_game(&d.group, &Consent::Saved(d.proof.clone()), sig);
            }
        }
        self.fast.draining.iter().filter_map(|d| d.quit.next()).min()
    }

    /// Before a start: a game that handed over has to have ended first unless the new one may start next to it
    /// (`fast_switch::overlap_allowed`: another pocket-core game that shares no save with it), so nothing it still
    /// does can meet the new start (the same game again after a Quit to the shelf, RetroArch, a standalone
    /// emulator). Practically never waits: the teardown takes a fraction of a second, picking a game longer. With each the
    /// proof that allows its end.
    pub(crate) fn launch_drains(&self, system: &str, path: &std::path::Path, emulator: &str, core: &str) -> Vec<(PocketCoreGroup, ReceiptFor)> {
        let next = Game { emulator, core, system, rom: path };
        self.fast
            .draining
            .iter()
            .filter(|d| !fast_switch::overlap_allowed(Game { emulator: "pocket-core", core: &d.core, system: &d.system, rom: &d.path }, next))
            .map(|d| (d.group.clone(), d.proof.clone()))
            .collect()
    }
}

/// What the question says about the answer of a game that stays; None: its receipt couldn't be read.
fn unsaved(answer: Option<Receipt>) -> Unsaved {
    match answer {
        Some(r) if r.verdict == Verdict::Frozen => Unsaved::Frozen,
        r => Unsaved::Stayed(r.and_then(|r| r.trouble())),
    }
}
