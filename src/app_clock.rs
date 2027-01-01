//! Part of the pocket-ui binary: the App's side of `pocket_ui::clock_check`.
//!
//! A clock that is clearly wrong (a dead battery, no time server yet) is said once on the shelf, `FIRST_LOOK` after the
//! start: network time needs a moment after Wi-Fi comes up, and a clock that a server sets in the meantime is never
//! mentioned. Looking costs a read of the clock, no thread and no program. Where a notice would not be seen (a game, a
//! page, another notice) it waits and looks again; during a game there is no timer at all, the first turn of the loop
//! after it asks again. Settings → System → Advanced → Time says it whenever it is open (`quick_paint`).

use std::time::{Duration, Instant};

use pocket_ui::clock_check;
use pocket_ui::notice::Notice;

use super::App;

/// How long after the start the clock is looked at: Wi-Fi and the time server have had their go.
pub(crate) const FIRST_LOOK: Duration = Duration::from_secs(45);
/// How long to wait before looking again when the shelf was covered.
const AGAIN: Duration = Duration::from_secs(30);

impl App {
    /// Before a game that goes by the clock (`clock_check::keeps_time`: Pokémon with a clock, Animal Crossing) while the
    /// clock looks wrong: a question instead of the start, once a session. A sets the clock, B starts the game as it is
    /// (`Go::ClockFirst`, `app_messages`). True when it asked (the start waits for the answer).
    pub(crate) fn clock_first(&mut self, system: &str, name: &str, path: &std::path::Path) -> bool {
        // The question is up (a second A came before it was painted): the start waits for its answer.
        if self.notice.as_ref().and_then(Notice::leads_to).is_some_and(|g| matches!(g, pocket_ui::notice::Go::ClockFirst { .. })) {
            return true;
        }
        if self.clock_asked || self.notice.is_some() || self.kids_live() || pocket_ui::device::darkos_port() || !clock_check::keeps_time(system, name) {
            return false;
        }
        // The wall clock (a journey's POCKETUI_MOCK_NOW under POCKETUI_MOCK).
        let unix = pocket_ui::play_time::now_secs() as i64;
        // A handheld whose clock can't stay set is not asked (`shelf_notice`, the R36S without its battery).
        if !clock_check::looks_wrong(unix, clock_check::built_unix()) || clock_check::shelf_notice().is_none() {
            return false;
        }
        self.clock_asked = true;
        println!("launch: the clock looks wrong before {name}: asked first");
        let go = pocket_ui::notice::Go::ClockFirst { system: system.to_string(), name: name.to_string(), path: path.to_path_buf() };
        self.notice = Some(Notice::new(clock_check::before_game(name)).go(go).more(pocket_ui::notice::more::GAME_CLOCK));
        self.request_redraw();
        true
    }

    /// Called every turn of the loop; the time the next look is due, if a timer is needed for it.
    pub(crate) fn clock_tick(&mut self, now: Instant) -> Option<Instant> {
        let due = self.clock_look?;
        if self.running.is_some() {
            return None;
        }
        if now < due {
            return Some(due);
        }
        let unix = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64);
        if !clock_check::looks_wrong(unix, clock_check::built_unix()) {
            self.clock_look = None;
            return None;
        }
        let Some(notice) = clock_check::shelf_notice() else {
            self.clock_look = None;
            return None;
        };
        if self.shelf_notice_free() {
            // dArkOS sets its own clock (no Time page in the port, `darkos::LEAVES_OUT`): only the manual there.
            let n = Notice::new(notice).more(pocket_ui::notice::more::CLOCK);
            self.notice = Some(if pocket_ui::device::darkos_port() { n } else { n.go(pocket_ui::notice::Go::Time) });
            self.clock_look = None;
            self.request_redraw();
            return None;
        }
        // Covered by a page: again soon.
        self.clock_look = Some(now + AGAIN);
        Some(now + AGAIN)
    }
}
