//! Silence at once, for whoever first sees that the device goes to sleep: a closed lid, the power key, headphones that went away.
//!
//! [`now`] is called from the thread that saw it and waits for nothing. It goes past the app's own thread, which may be busy, right to
//! the film's process, and a thread of its own keeps the time: without an answer the process is ended. Every silence has a number.
//! The player's wish to play carries the last one it knew of, so none from before a silence, however late it arrives, breaks it.

use super::wire::{self, Order, Packets, ToHost, Word};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

/// The film's process says within this time that nothing is heard any more, or it is ended.
pub const ANSWERS_WITHIN: Duration = Duration::from_millis(300);
/// What is already on its way to the ear (Bluetooth headphones) is waited for so long at most, when the process says that its driver is
/// well and how much there is. Ending the process would not take it back.
pub const FADES_WITHIN: Duration = Duration::from_millis(1000);
/// So long the way into sleep waits at most for the last place, and for the sound output to close.
pub const SAVES_WITHIN: Duration = Duration::from_millis(1500);

#[derive(Default)]
struct State {
    /// The last silence.
    tok: u64,
    /// The last one for headphones that went away.
    ears_gone: u64,
    live: Option<Live>,
    gone: Option<Gone>,
}

/// The film's process, from its start until just before it is collected.
struct Live {
    host: (u64, u64),
    packets: Arc<Packets>,
    pgid: i32,
    /// The last silence it has confirmed, and the last one whose place is dealt with, with whether it is on the card for certain.
    quiet: u64,
    stored: (u64, bool),
    /// The last silence after which it had no sound output open any more.
    closed: u64,
    /// Until then it waits for what its driver still plays, and answers nothing else. And whether it has been silent since: before that
    /// it gets no more time, whatever it says.
    fades: Option<(Instant, bool)>,
    /// The last silence before it began.
    began: u64,
}

/// The last process that has ended, however it did.
struct Gone {
    host: (u64, u64),
    /// The last silence before its end.
    tok: u64,
    /// Whether its last place is on the card, as it said itself. None: what it said last isn't read yet.
    kept: Option<bool>,
}

pub(super) struct Quiet {
    state: Mutex<State>,
    said: Condvar,
}

static ALL: Quiet = Quiet::new();

/// The last silence, for a wish to play that comes after it.
pub fn last() -> u64 {
    ALL.state().tok
}

/// Nothing is heard any more, from any thread and without waiting. Only the player's next wish to play ends it.
pub fn now(why: &'static str) {
    ALL.now(why);
}

/// [`now`] for headphones that went away: what was wished for before that is not taken up again by itself.
pub fn headphones_gone() {
    ALL.now("the headphones are gone");
    let mut s = ALL.state();
    s.ears_gone = s.tok;
}

/// The last silence for headphones that went away; 0: there was none.
pub fn last_headphones_gone() -> u64 {
    ALL.state().ears_gone
}

/// Waits until the place of the last silence is on the card and the sound output is closed, or nothing more can come, or it has taken
/// too long. True only when the place is there for certain: a process that was ended or died before it said so leaves it open. One whose
/// output is still open then is ended: the device must not sleep with it.
pub fn saved() -> bool {
    ALL.saved()
}

/// `host`: the session, and which of its processes.
pub(super) fn began(host: (u64, u64), packets: Arc<Packets>, pgid: i32) {
    ALL.began(host, packets, pgid);
}

/// Before it is collected.
pub(super) fn ended(host: (u64, u64)) {
    ALL.ended(host);
}

/// After its last word was read. `durable`: it ended by itself and said that every place is on the card.
pub(super) fn closed(host: (u64, u64), durable: bool) {
    ALL.closed(host, durable);
}

/// What it says about a silence.
pub(super) fn word(host: (u64, u64), word: &Word) {
    ALL.word(host, word);
}

impl Quiet {
    pub(super) const fn new() -> Quiet {
        Quiet { state: Mutex::new(State { tok: 0, ears_gone: 0, live: None, gone: None }), said: Condvar::new() }
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub(super) fn now(&'static self, why: &'static str) {
        let tok = {
            let mut s = self.state();
            s.tok += 1;
            let tok = s.tok;
            let Some(live) = &s.live else { return };
            let order = ToHost { v: wire::VERSION, sid: live.host.0, n: 0, order: Order::Hush { tok } };
            if let Err(e) = live.packets.send(&order, &[]) {
                eprintln!("pocket media: the film's process takes no order: {e}");
            }
            tok
        };
        eprintln!("pocket media: silent, {why}");
        let began = Instant::now();
        let watches = std::thread::Builder::new().name("media-quiet".into()).spawn(move || self.watch(tok, began));
        if watches.is_err() {
            self.watch(tok, began);
        }
    }

    /// Ends the process that hasn't confirmed silence `tok` in time.
    fn watch(&self, tok: u64, began: Instant) {
        let mut s = self.state();
        while let Some(live) = s.live.as_ref().filter(|l| l.quiet < tok) {
            // It may still wait for the end of a silence before this one (the lid, then sleep).
            let from = live.fades.map_or(began, |(until, _)| until.max(began));
            let left = (from + ANSWERS_WITHIN).saturating_duration_since(Instant::now());
            if left.is_zero() {
                eprintln!("pocket media: the film's process doesn't answer, so it is ended");
                // SAFETY: it is taken off `state` before it is collected, so the number still belongs to its group.
                unsafe { libc::kill(-live.pgid, libc::SIGKILL) };
                return;
            }
            s = self.said.wait_timeout(s, left).unwrap_or_else(|e| e.into_inner()).0;
        }
    }

    pub(super) fn word(&self, host: (u64, u64), word: &Word) {
        match *word {
            Word::Fades { us } => self.change(host, |l| {
                if l.fades.is_none_or(|(_, silent)| silent) {
                    l.fades = Some((Instant::now() + Duration::from_micros(us).min(FADES_WITHIN), false));
                }
            }),
            Word::Quiet { tok } => self.change(host, |l| {
                l.quiet = l.quiet.max(tok);
                l.fades = l.fades.map(|(until, _)| (until, true));
            }),
            Word::Stored { tok, durable } => self.stored(host, tok, durable),
            Word::Closed { tok } => self.change(host, |l| l.closed = l.closed.max(tok)),
            _ => {}
        }
    }

    pub(super) fn saved(&self) -> bool {
        let s = self.state();
        let tok = s.tok;
        let open = |s: &mut State| match &s.live {
            Some(l) => l.quiet < tok || l.stored.0 < tok || l.closed < tok,
            None => s.gone.as_ref().is_some_and(|g| g.kept.is_none()),
        };
        let (s, _) = self.said.wait_timeout_while(s, SAVES_WITHIN, open).unwrap_or_else(|e| e.into_inner());
        if let Some(live) = s.live.as_ref().filter(|l| l.closed < tok) {
            eprintln!("pocket media: the sound output doesn't close, so the film's process is ended");
            // SAFETY: as in `watch`.
            unsafe { libc::kill(-live.pgid, libc::SIGKILL) };
        }
        // One that began since then answers only for the silences after that.
        let gone = s.gone.as_ref().filter(|g| s.live.is_none() || g.tok == tok).is_none_or(|g| g.kept == Some(true));
        gone && s.live.as_ref().is_none_or(|l| l.stored.0 >= tok && l.stored.1)
    }

    pub(super) fn began(&self, host: (u64, u64), packets: Arc<Packets>, pgid: i32) {
        let mut s = self.state();
        // Of a silence before it there is nothing to confirm.
        let tok = s.tok;
        s.live = Some(Live { host, packets, pgid, quiet: tok, stored: (tok, true), closed: tok, fades: None, began: tok });
    }

    pub(super) fn ended(&self, host: (u64, u64)) {
        let mut s = self.state();
        let tok = s.tok;
        if let Some(l) = s.live.take_if(|l| l.host == host) {
            let kept = (l.stored.0 >= tok && l.stored.0 > l.began).then_some(l.stored.1);
            s.gone = Some(Gone { host, tok, kept });
        }
        drop(s);
        self.said.notify_all();
    }

    fn closed(&self, host: (u64, u64), durable: bool) {
        if let Some(gone) = self.state().gone.as_mut().filter(|g| g.host == host) {
            gone.kept.get_or_insert(durable);
        }
        self.said.notify_all();
    }

    fn stored(&self, host: (u64, u64), tok: u64, durable: bool) {
        self.change(host, |l| {
            if tok >= l.stored.0 {
                l.stored = (tok, durable);
            }
        });
        // Its answer may be read only after its end.
        if let Some(gone) = self.state().gone.as_mut().filter(|g| g.host == host && tok >= g.tok) {
            gone.kept = Some(durable);
        }
        self.said.notify_all();
    }

    fn change(&self, host: (u64, u64), change: impl FnOnce(&mut Live)) {
        if let Some(live) = self.state().live.as_mut().filter(|l| l.host == host) {
            change(live);
        }
        self.said.notify_all();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::wire::Packet;
    use std::os::unix::process::{CommandExt, ExitStatusExt};

    fn hushed(theirs: &Packets) -> u64 {
        let Ok(Packet::Message(bytes, files)) = theirs.recv() else { panic!("no order") };
        match wire::read_order(&bytes, &files, Some(7)).expect("reads").order {
            Order::Hush { tok } => tok,
            other => panic!("{other:?}"),
        }
    }

    fn sleeper() -> std::process::Child {
        std::process::Command::new("sleep").arg("60").process_group(0).spawn().unwrap()
    }

    #[test]
    fn a_process_that_confirms_lives_and_one_that_does_not_is_ended_in_time() {
        static Q: Quiet = Quiet::new();
        let mut child = sleeper();
        let (ours, theirs) = Packets::pair().unwrap();
        let theirs = Packets::from(theirs);
        let host = (7, 1);
        Q.began(host, Arc::new(ours), child.id() as i32);
        assert!(Q.saved(), "nothing to wait for");

        Q.now("a test");
        let tok = hushed(&theirs);
        assert_eq!(tok, Q.state().tok);
        Q.change(host, |l| (l.quiet, l.closed) = (tok, tok));
        Q.change((7, 0), |l| l.stored = (tok, true));
        assert!(!Q.saved(), "the word of another process doesn't count");
        Q.change(host, |l| l.stored = (tok, true));
        assert!(Q.saved());
        std::thread::sleep(ANSWERS_WITHIN + Duration::from_millis(100));
        assert!(child.try_wait().unwrap().is_none(), "it had answered");

        // An answer to the silence before is none to this one.
        Q.now("a test");
        let began = Instant::now();
        assert_eq!(hushed(&theirs), tok + 1);
        Q.change(host, |l| l.quiet = tok);
        let status = child.wait().unwrap();
        assert_eq!(status.signal(), Some(libc::SIGKILL));
        assert!((ANSWERS_WITHIN - Duration::from_millis(50)..Duration::from_millis(900)).contains(&began.elapsed()), "{:?}", began.elapsed());
        Q.ended(host);
        Q.closed(host, false);
        assert!(!Q.saved(), "it was ended before it said that its place is on the card");
        Q.now("a test");
        assert!(!Q.saved(), "and nobody says so later");
    }

    /// What `saved` says once the process is gone, by what it had said before.
    #[test]
    fn a_place_counts_as_saved_only_if_the_process_that_is_gone_said_so() {
        const SILENT: Option<(u64, bool)> = None;
        // (a silence at all, its answer before the end and after it, "bye": every place is on the card)
        let cases = [
            (true, SILENT, SILENT, false, false),
            (true, Some((1, true)), SILENT, false, true),
            (true, Some((1, false)), SILENT, true, false),
            (true, SILENT, Some((1, true)), false, true),
            (true, SILENT, SILENT, true, true),
            (false, SILENT, SILENT, true, true),
            (false, SILENT, SILENT, false, false),
        ];
        for (i, (silence, before, after, bye, saved)) in cases.into_iter().enumerate() {
            let q: &'static Quiet = Box::leak(Box::new(Quiet::new()));
            assert!(q.saved(), "nothing has ever played");
            let mut child = sleeper();
            let (ours, _theirs) = Packets::pair().unwrap();
            let host = (9, 1);
            q.began(host, Arc::new(ours), child.id() as i32);
            if silence {
                q.now("a test");
            }
            if let Some((tok, durable)) = before {
                q.stored(host, tok, durable);
            }
            child.kill().unwrap();
            q.ended(host);
            child.wait().unwrap();
            if let Some((tok, durable)) = after {
                q.stored(host, tok, durable);
            }
            q.closed(host, bye);
            assert_eq!(q.saved(), saved, "case {i}");
            // The next process answers for itself, and not for that one.
            let (ours, _theirs) = Packets::pair().unwrap();
            q.began((9, 2), Arc::new(ours), i32::MAX);
            assert_eq!(q.saved(), saved, "case {i}, with the next one");
            q.state().tok += 1;
            let tok = q.state().tok;
            q.change((9, 2), |l| (l.quiet, l.closed) = (tok, tok));
            q.stored((9, 2), tok, true);
            assert!(q.saved(), "case {i}, after its own silence");
        }
    }

    /// Silent and saved, and its output hangs as it closes: the device doesn't sleep with it.
    #[test]
    fn sleep_ends_a_process_whose_output_does_not_close() {
        static Q: Quiet = Quiet::new();
        let mut child = sleeper();
        let (ours, _theirs) = Packets::pair().unwrap();
        Q.began((6, 1), Arc::new(ours), child.id() as i32);
        Q.now("a test");
        let tok = Q.state().tok;
        Q.word((6, 1), &Word::Quiet { tok });
        Q.word((6, 1), &Word::Stored { tok, durable: true });
        let began = Instant::now();
        assert!(Q.saved(), "its place is on the card all the same");
        assert!((SAVES_WITHIN..SAVES_WITHIN + Duration::from_millis(500)).contains(&began.elapsed()));
        assert_eq!(child.wait().unwrap().signal(), Some(libc::SIGKILL));
        Q.ended((6, 1));
    }

    #[test]
    fn a_place_that_never_gets_to_the_card_holds_sleep_up_only_so_long() {
        static Q: Quiet = Quiet::new();
        let mut child = sleeper();
        let (ours, _theirs) = Packets::pair().unwrap();
        Q.began((8, 1), Arc::new(ours), child.id() as i32);
        Q.now("a test");
        let tok = Q.state().tok;
        Q.change((8, 1), |l| (l.quiet, l.closed) = (tok, tok));
        let began = Instant::now();
        assert!(!Q.saved());
        assert!((SAVES_WITHIN..SAVES_WITHIN + Duration::from_millis(500)).contains(&began.elapsed()));
        assert!(child.try_wait().unwrap().is_none());
        Q.ended((8, 1));
        child.kill().unwrap();
        child.wait().unwrap();
    }
}
