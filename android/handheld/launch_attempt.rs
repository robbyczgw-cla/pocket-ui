//! One start of a game on Android, from A to its one end. Java makes the game ready and hands it to Android; the shelf
//! gives its keys to the game meanwhile, so a start whose end nobody hears of leaves a shelf that takes no button.
//!
//! Everything that says whose turn it is stands in one table under one lock ([`Attempts`]): the start's number, how far
//! it got, whether its scene still holds it, the game that is out and why it was refused. Every start has a number, given
//! before Java is asked and named in every call and answer (`PocketBase.LaunchAttempts`); what is said about an earlier
//! start changes nothing. A start ends once, and with it in the same step the game it had out.
//!
//! Java asks the table right before `startActivity` ([`Attempts::take`]). Closing a start that isn't taken and taking one
//! that isn't closed exclude each other there, so a start the shelf gave up never opens, also when the call that tells
//! Java so fails, and one Android is being given is never given up: its result counts, and Java says it to the table too
//! ([`Attempts::taken`]).
//!
//! A start is never left unwatched: another app's has a limit for being made ready and is given up at it, a big game's
//! first copy may take as long as it needs.
//!
//! No Android in here: `app_android.rs` is the [`Shelf`], the host's tests are another one with a clock of their own.
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant};

/// How long another app's start may take to be made ready once the start's scene is over. Being handed over isn't
/// counted: Android has it then, and says how that ends.
pub const READY_WITHIN: Duration = Duration::from_secs(30);

/// Java not answering at all this long: the start is given up, whatever it is.
pub const HEARD_WITHIN: Duration = Duration::from_secs(5);

/// How far the start under way got.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Step {
    /// Java makes the game ready; until Android is given it, it can be given up.
    Preparing,
    /// Java is in `startActivity`.
    Handing,
    /// Android has the game.
    Handed,
    /// Android refused it, with Java's reason.
    Failed(String),
}

/// The start under way. `G`: what the view keeps of a game that is out. Numbers only go up, a closed start's is never open
/// again. The lock is held for a look or a change only, never over a call to Java or a file: Android's UI thread takes it.
pub struct Attempts<G>(Mutex<Table<G>>);

struct Table<G> {
    number: u64,
    /// None: the start `number` is over.
    step: Option<Step>,
    /// The start's scene still plays.
    held: bool,
    /// The game goes to another app.
    in_app: bool,
    game: Option<G>,
    refused: Option<Refused>,
}

/// A start that ended without its game, for the shelf to say.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refused {
    pub attempt: u64,
    pub why: Refusal,
    /// It was a start in another app.
    pub in_app: bool,
    /// The game counted as out.
    pub was_out: bool,
}

impl<G> Table<G> {
    fn open(&self, attempt: u64) -> bool {
        self.number == attempt && self.step.is_some()
    }

    fn close(&mut self) -> Option<G> {
        self.step = None;
        self.held = false;
        self.game.take()
    }
}

impl<G> Attempts<G> {
    pub const fn new() -> Self {
        Self(Mutex::new(Table { number: 0, step: None, held: false, in_app: false, game: None, refused: None }))
    }

    fn table(&self) -> MutexGuard<'_, Table<G>> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// A new start; the one before it is over, with all that was still to say about it.
    pub fn begin(&self, in_app: bool) -> u64 {
        let mut t = self.table();
        t.close();
        t.number += 1;
        t.step = Some(Step::Preparing);
        t.in_app = in_app;
        t.refused = None;
        t.number
    }

    /// The last start's number, over or not.
    pub fn current(&self) -> u64 {
        self.table().number
    }

    /// Whether `attempt` is the start under way.
    pub fn is(&self, attempt: u64) -> bool {
        self.table().open(attempt)
    }

    /// Does `then` if `attempt` is the start under way, before anything can end it.
    pub fn while_open(&self, attempt: u64, then: impl FnOnce()) -> bool {
        let t = self.table();
        let open = t.open(attempt);
        if open {
            then();
        }
        open
    }

    fn step(&self, attempt: u64) -> Option<Step> {
        let t = self.table();
        if t.open(attempt) { t.step.clone() } else { None }
    }

    /// The start under way isn't with Android yet.
    pub fn on_its_way(&self) -> bool {
        matches!(self.table().step, Some(Step::Preparing | Step::Handing))
    }

    fn hold(&self, attempt: u64) {
        let mut t = self.table();
        t.held = t.open(attempt);
    }

    /// The scene of `attempt` is over. `then` as for [`Self::while_open`], before anybody sees it released.
    pub fn let_go(&self, attempt: u64, then: impl FnOnce()) -> bool {
        let mut t = self.table();
        let open = t.open(attempt);
        if open {
            then();
            t.held = false;
        }
        open
    }

    /// No start's scene holds a game back.
    pub fn released(&self) -> bool {
        !self.table().held
    }

    /// The game of `attempt` is out: the shelf's buttons are its from here on. False: that start is over.
    pub fn out(&self, attempt: u64, game: G) -> bool {
        let mut t = self.table();
        let open = t.open(attempt);
        if open {
            t.game = Some(game);
        }
        open
    }

    /// A game is out.
    pub fn playing(&self) -> bool {
        self.table().game.is_some()
    }

    pub fn game(&self) -> Option<G>
    where
        G: Clone,
    {
        self.table().game.clone()
    }

    /// Java still makes `attempt` ready and nobody gave it up (`PocketBase.launchCurrent`).
    pub fn wanted(&self, attempt: u64) -> bool {
        self.step(attempt) == Some(Step::Preparing)
    }

    /// Java is about to give `attempt` to Android. False: it was given up, nothing opens. True: from here on its result
    /// counts ([`Self::taken`]).
    pub fn take(&self, attempt: u64) -> bool {
        let mut t = self.table();
        let wanted = t.open(attempt) && t.step == Some(Step::Preparing);
        if wanted {
            t.step = Some(Step::Handing);
        }
        wanted
    }

    /// How [`Self::take`]'s `startActivity` ended.
    pub fn taken(&self, attempt: u64, how: Result<(), String>) {
        let mut t = self.table();
        if t.open(attempt) && t.step == Some(Step::Handing) {
            t.step = Some(match how {
                Ok(()) => Step::Handed,
                Err(why) => Step::Failed(why),
            });
        }
    }

    /// Closes `attempt` without a word, unless Android is being given it or has it.
    fn give_up_quietly(&self, attempt: u64) -> bool {
        let mut t = self.table();
        let closes = t.open(attempt) && t.step == Some(Step::Preparing);
        if closes {
            t.close();
        }
        closes
    }

    /// Closes `attempt` and keeps the reason for the shelf ([`Self::take_refused`]). True for one caller only, never once a
    /// later start is here, and not while Android is being given it or has it.
    fn refuse(&self, attempt: u64, why: Refusal) -> bool {
        let mut t = self.table();
        let closes = t.open(attempt) && matches!(t.step, Some(Step::Preparing | Step::Failed(_)));
        if closes {
            let was_out = t.close().is_some();
            t.refused = Some(Refused { attempt, why, in_app: t.in_app, was_out });
        }
        closes
    }

    /// The last start's refusal, once. A later start took what was left of an earlier one's away, so this is never about
    /// another start than the last.
    pub fn take_refused(&self) -> Option<Refused> {
        self.table().refused.take()
    }

    /// The way back: the game that was out, with its start's number, and that start is over, however far it got.
    pub fn back(&self) -> Option<(u64, G)> {
        let mut t = self.table();
        t.game.as_ref()?;
        let number = t.number;
        t.close().map(|game| (number, game))
    }
}

/// Why a start ended without a game.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refusal {
    /// Java's reason: a sentence, or a word of `android_handheld::app_start_failed`.
    Said(String),
    /// The player stopped it (Cancel on the copy's bar).
    Stopped,
    /// Not ready within [`READY_WITHIN`].
    TimedOut,
    /// The call to Java failed.
    Unreachable(String),
}

/// What a start needs of the view and of Java.
pub trait Shelf {
    type Game;
    fn attempts(&self) -> &Attempts<Self::Game>;
    /// A launch method of `PocketBase` for this start.
    fn call(&self, name: &str, args: &[&str]) -> Result<String, String>;
    /// Java took the start: its game is out ([`Attempts::out`]), the shelf's keys and touches are the game's.
    fn game_out(&self);
    /// The start's scene lets the game go ([`Attempts::let_go`]).
    fn scene_over(&self);
    /// A start was refused (called once each): the shelf's own thread is to take the reason ([`Attempts::take_refused`]).
    /// Only a call to look: this one may come late, when the next start is under way.
    fn refused(&self);
    /// Android has the game.
    fn handed(&self);
    fn now(&self) -> Instant;
    /// A moment between two looks.
    fn pause(&self);
}

/// Asks Java for the start `attempt` with the method `name`; `hold` first keeps it back for the start's scene. False: it
/// is over already.
pub fn ask(shelf: &impl Shelf, attempt: u64, hold: Option<&str>, name: &str, args: &[&str]) -> bool {
    let held = hold.map_or(Ok(String::new()), |hold| {
        shelf.attempts().hold(attempt);
        shelf.call(hold, &[])
    });
    let said = match held {
        Ok(said) if said.is_empty() => shelf.call(name, args),
        refused => refused,
    };
    let refused = match said {
        Ok(said) if said.is_empty() => None,
        Ok(why) => Some(Refusal::Said(why)),
        Err(e) => Some(Refusal::Unreachable(e)),
    };
    // A call that failed on its way back may have left Java with the start, and Android with the game.
    if refused.is_some_and(|why| give_up(shelf, attempt, why)) {
        return false;
    }
    shelf.game_out();
    true
}

/// Watches the start `attempt` until it is handed over or closed, on a thread of its own. `playing`: the start's scene
/// is still on (None: there was none). `limit`: how long it may take to be ready after the scene.
pub fn follow(shelf: &impl Shelf, attempt: u64, playing: Option<&dyn Fn() -> bool>, limit: Option<Duration>) {
    if let Some(playing) = playing {
        // A start that fails meanwhile ends its scene; looked at now and then only, the scene has the time.
        let mut look = shelf.now();
        while playing() {
            if !shelf.attempts().is(attempt) {
                return;
            }
            if shelf.now() >= look {
                look = shelf.now() + Duration::from_millis(100);
                if let Ok(Some(why)) = ended(shelf) {
                    if give_up(shelf, attempt, why) {
                        return;
                    }
                }
            }
            shelf.pause();
        }
        if !shelf.attempts().is(attempt) {
            return;
        }
        shelf.scene_over();
        if let Err(e) = shelf.call("releaseLaunch", &[]) {
            if give_up(shelf, attempt, Refusal::Unreachable(e)) {
                return;
            }
        }
    }
    let began = shelf.now();
    let mut heard = began;
    // Each reason to give up counts only as long as Android isn't being given the game (`give_up`); then the next look goes on.
    loop {
        match shelf.attempts().step(attempt) {
            None => return,
            Some(Step::Handed) => return shelf.handed(),
            Some(Step::Failed(why)) => return refuse(shelf, attempt, Refusal::Said(why)),
            // Android has it in its hands: how that ends is what counts, however long it takes.
            Some(Step::Handing) => heard = shelf.now(),
            Some(Step::Preparing) => {
                let over = match ended(shelf) {
                    Ok(None) => {
                        heard = shelf.now();
                        limit.filter(|limit| heard - began >= *limit).map(|_| Refusal::TimedOut)
                    }
                    Ok(over) => over,
                    Err(e) => (shelf.now() - heard >= HEARD_WITHIN).then_some(Refusal::Unreachable(e)),
                };
                if over.is_some_and(|why| give_up(shelf, attempt, why)) {
                    return;
                }
            }
        }
        shelf.pause();
    }
}

/// The view goes behind (Home, the screen off): a start Android isn't being given yet is cancelled, so no game comes up
/// behind the player's back. True: the start `attempt` is closed, without a word on the shelf.
pub fn leave(shelf: &impl Shelf, attempt: u64) -> bool {
    if !shelf.attempts().is(attempt) {
        return false;
    }
    // One that failed a moment ago is said by its watch. Whatever else Java says, or if it can't be asked: the table decides.
    let failed = shelf.call("cancelLaunch", &[]).is_ok_and(|said| said.starts_with("failed\n"));
    !failed && shelf.attempts().give_up_quietly(attempt)
}

/// How the start ended in Java before Android was given it (`PocketBase.launchOutcome`); None: it hasn't.
fn ended(shelf: &impl Shelf) -> Result<Option<Refusal>, String> {
    let said = shelf.call("launchOutcome", &[])?;
    Ok(match said.split_once('\n').unwrap_or((&said, "")) {
        // Being handed over since the last look at the table: the next one sees it.
        ("preparing" | "handing" | "handed", _) => None,
        ("failed", why) => Some(Refusal::Said(why.into())),
        ("cancelled", _) => Some(Refusal::Stopped),
        // Accepted, and now Java knows nothing of it: no game will come of it.
        _ => Some(Refusal::Unreachable(format!("launchOutcome: {said}"))),
    })
}

/// Gives the start up unless Android is being given it. True: it is over. Closed first, then Java is told, to let go of
/// what it has: when that call fails, Java hears it as it asks ([`Attempts::wanted`], [`Attempts::take`]).
fn give_up(shelf: &impl Shelf, attempt: u64, why: Refusal) -> bool {
    if shelf.attempts().refuse(attempt, why) {
        let _ = shelf.call("cancelLaunch", &[]);
        shelf.refused();
    }
    !shelf.attempts().is(attempt)
}

/// A start that is no start: `why` is what the shelf says.
pub fn refuse(shelf: &impl Shelf, attempt: u64, why: Refusal) {
    if shelf.attempts().refuse(attempt, why) {
        shelf.refused();
    }
}

/// The word of `android_handheld::app_start_failed` for a start in another app: the shelf says it in the player's language.
pub fn app_word(why: &Refusal) -> &str {
    match why {
        Refusal::Said(said) if matches!(said.as_str(), "files" | "storage" | "nethersx2" | "duckstation" | "missing") => said,
        Refusal::Said(said) => pocket_ui::android_handheld::start_refused_word(said),
        _ => "open",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::{Cell, RefCell};

    /// What Java does with a start, at a time after it was asked (`PocketBase.LaunchAttempts` has the same steps).
    #[derive(Clone, Copy)]
    enum Does {
        /// The game is ready: `startActivity`, which takes that long.
        Ready(Duration),
        Fails(&'static str),
        CopyCancelled,
    }

    /// The shelf and Java with a clock that only the watch's own waiting moves.
    struct Phone {
        /// The game out is its start's number.
        attempts: Attempts<u64>,
        began: Instant,
        clock: Cell<Duration>,
        /// Java's start: its number and how it stands.
        java: RefCell<(u64, String)>,
        plans: RefCell<Vec<(Duration, u64, Does)>>,
        /// Calls by these names throw.
        broken: RefCell<Vec<&'static str>>,
        /// `launchApp` throws on its way back: Java has the start.
        broken_after: Cell<bool>,
        /// What the shelf's own thread does once, after a start was refused and before it hears of it.
        meanwhile: RefCell<Option<Box<dyn FnOnce(&Phone)>>>,
        /// How often the shelf gave its buttons to a game.
        outs: Cell<u32>,
        activities: RefCell<Vec<u64>>,
        handed: RefCell<Vec<u64>>,
        cancels: RefCell<Vec<u64>>,
        said: RefCell<Vec<(u64, Refusal)>>,
    }

    struct Start<'a>(&'a Phone, u64);

    const S: Duration = Duration::from_secs(1);

    impl Phone {
        fn new() -> Self {
            Phone {
                attempts: Attempts::new(),
                began: Instant::now(),
                clock: Cell::default(),
                java: RefCell::default(),
                plans: RefCell::default(),
                broken: RefCell::default(),
                broken_after: Cell::default(),
                meanwhile: RefCell::default(),
                outs: Cell::default(),
                activities: RefCell::default(),
                handed: RefCell::default(),
                cancels: RefCell::default(),
                said: RefCell::default(),
            }
        }
        /// The next start does `what` after `after`.
        fn plan(&self, after: Duration, what: Does) {
            self.plans.borrow_mut().push((self.clock.get() + after, self.attempts.current() + 1, what));
        }
        fn java_goes_on(&self) {
            let due: Vec<_> = {
                let mut plans = self.plans.borrow_mut();
                let now = self.clock.get();
                let (due, later) = plans.drain(..).partition(|(at, ..)| *at <= now);
                *plans = later;
                due
            };
            for (at, start, what) in due {
                let mut java = self.java.borrow_mut();
                let (current, stage) = &mut *java;
                match what {
                    _ if *current != start => {}
                    Does::Ready(_) if stage == "preparing" && !self.attempts.take(start) => *stage = "cancelled".into(),
                    Does::Ready(takes) if stage == "preparing" => {
                        self.activities.borrow_mut().push(start);
                        *stage = "handing".into();
                        self.plans.borrow_mut().push((at + takes, start, Does::Ready(Duration::ZERO)));
                    }
                    Does::Ready(_) if stage == "handing" => {
                        *stage = "handed".into();
                        self.attempts.taken(start, Ok(()));
                    }
                    Does::Fails(why) if stage == "preparing" => *stage = format!("failed\n{why}"),
                    Does::Fails(why) if stage == "handing" => {
                        *stage = format!("failed\n{why}");
                        self.attempts.taken(start, Err(why.into()));
                    }
                    Does::CopyCancelled if stage == "preparing" => *stage = "cancelled".into(),
                    _ => {}
                }
            }
        }
        /// A on a game, its scene `scene` long, watched to its end.
        fn start(&self, scene: Option<Duration>, limit: Option<Duration>) {
            let start = Start(self, self.attempts.begin(true));
            if ask(&start, start.1, scene.map(|_| "holdLaunch"), "launchApp", &["/game"]) {
                let over = self.clock.get() + scene.unwrap_or_default();
                let playing = || self.clock.get() < over;
                follow(&start, start.1, scene.is_some().then_some(&playing as &dyn Fn() -> bool), limit);
            }
        }
        /// A on a game, which is out; nobody watches it yet.
        fn press_a(&self) {
            let start = Start(self, self.attempts.begin(true));
            assert!(ask(&start, start.1, None, "launchApp", &["/game"]));
        }
        /// The shelf hears that a start ended without its game.
        fn hears(&self) {
            if let Some(refused) = self.attempts.take_refused() {
                self.said.borrow_mut().push((refused.attempt, refused.why));
            }
        }
        /// Home or the screen off.
        fn goes_behind(&self) {
            if self.attempts.playing() {
                let start = Start(self, self.attempts.current());
                leave(&start, start.1);
            }
        }
        fn comes_back(&self) {
            self.hears();
            self.attempts.back();
        }
        /// The game that has the buttons.
        fn game_out(&self) -> Option<u64> {
            self.attempts.game()
        }
        /// The D-pad moves the shelf.
        fn shelf_takes_buttons(&self) -> bool {
            self.game_out().is_none()
        }
        fn passes(&self, time: Duration) {
            self.clock.set(self.clock.get() + time);
            self.java_goes_on();
        }
    }

    impl Shelf for Start<'_> {
        type Game = u64;
        fn attempts(&self) -> &Attempts<u64> {
            &self.0.attempts
        }
        fn call(&self, name: &str, _: &[&str]) -> Result<String, String> {
            if self.0.broken.borrow().contains(&name) {
                return Err(format!("Android {name} failed"));
            }
            if name == "launchApp" {
                *self.0.java.borrow_mut() = (self.1, "preparing".into());
                if self.0.broken_after.get() {
                    self.0.java_goes_on();
                    return Err(format!("Android {name} failed"));
                }
                return Ok(String::new());
            }
            let mut java = self.0.java.borrow_mut();
            Ok(match name {
                "launchOutcome" if java.0 == self.1 => java.1.clone(),
                "launchOutcome" => "unknown".into(),
                "cancelLaunch" => {
                    self.0.cancels.borrow_mut().push(self.1);
                    if java.0 == self.1 && java.1 != "preparing" {
                        return Ok(java.1.clone());
                    }
                    if java.0 <= self.1 {
                        *java = (self.1, "cancelled".into());
                    }
                    "stopped".into()
                }
                _ => String::new(),
            })
        }
        fn game_out(&self) {
            self.0.attempts.out(self.1, self.1);
            self.0.outs.set(self.0.outs.get() + 1);
        }
        fn scene_over(&self) {
            self.0.attempts.let_go(self.1, || {});
        }
        fn refused(&self) {
            let meanwhile = self.0.meanwhile.borrow_mut().take();
            if let Some(meanwhile) = meanwhile {
                meanwhile(self.0);
            }
            self.0.hears();
        }
        fn handed(&self) {
            self.0.handed.borrow_mut().push(self.1);
        }
        fn now(&self) -> Instant {
            self.0.began + self.0.clock.get()
        }
        fn pause(&self) {
            self.0.passes(Duration::from_millis(25));
            assert!(self.0.clock.get() < 3600 * S, "still watched after an hour");
        }
    }

    #[test]
    fn a_start_android_never_gets_ready_gives_the_shelf_its_buttons_back() {
        for scene in [None, Some(3 * S)] {
            let phone = Phone::new();
            // The look for the app hangs past the limit, then fails.
            phone.plan(50 * S, Does::Fails("Install and configure the emulator first: org.ppsspp.ppsspp"));
            phone.start(scene, Some(READY_WITHIN));
            assert!(phone.shelf_takes_buttons(), "the D-pad moves the shelf again");
            assert_eq!(*phone.said.borrow(), [(1, Refusal::TimedOut)]);
            assert!(phone.clock.get() < scene.unwrap_or_default() + READY_WITHIN + S);
            // The same game again: it starts, and the old answer coming in meanwhile is nothing to it.
            phone.plan(25 * S, Does::Ready(S));
            phone.start(None, Some(READY_WITHIN));
            assert_eq!(phone.game_out(), Some(phone.attempts.current()), "the new game has the buttons");
            assert_eq!(phone.activities.borrow().len(), 1);
            assert_eq!(phone.handed.borrow().len(), 1);
            assert_eq!(phone.said.borrow().len(), 1, "one failure, said once");
        }
    }

    #[test]
    fn a_failure_before_the_limit_says_javas_reason_and_ends_the_scene() {
        let phone = Phone::new();
        phone.plan(READY_WITHIN - S, Does::Fails("files"));
        phone.start(None, Some(READY_WITHIN));
        assert_eq!(*phone.said.borrow(), [(1, Refusal::Said("files".into()))]);
        // Known while the scene plays: the shelf is back then, not after it.
        let phone = Phone::new();
        phone.plan(S, Does::Fails("No compatible emulator installed (com.armsx2)"));
        phone.start(Some(5 * S), Some(READY_WITHIN));
        assert!(phone.shelf_takes_buttons() && phone.clock.get() < 2 * S);
        assert_eq!(app_word(&phone.said.borrow()[0].1), "missing");
    }

    #[test]
    fn a_hand_over_begun_at_the_limit_is_followed_to_its_end() {
        let phone = Phone::new();
        // Ready just before the limit, and Android takes its time with it.
        phone.plan(READY_WITHIN - Duration::from_millis(5), Does::Ready(20 * S));
        phone.start(None, Some(READY_WITHIN));
        assert_eq!(*phone.handed.borrow(), [1]);
        assert!(phone.said.borrow().is_empty() && !phone.shelf_takes_buttons(), "the game is out");
        // And one Android refuses in the end is no game.
        let phone = Phone::new();
        phone.plan(S, Does::Ready(20 * S));
        phone.plan(5 * S, Does::Fails("open"));
        phone.start(None, Some(READY_WITHIN));
        assert_eq!(*phone.said.borrow(), [(1, Refusal::Said("open".into()))]);
        assert!(phone.shelf_takes_buttons());
    }

    #[test]
    fn a_big_games_first_copy_may_take_its_time() {
        let phone = Phone::new();
        phone.plan(600 * S, Does::Ready(Duration::ZERO));
        phone.start(Some(2 * S), None);
        assert_eq!(*phone.handed.borrow(), [1]);
        assert!(phone.said.borrow().is_empty());
        // Its bar's Cancel ends it without a reason.
        let phone = Phone::new();
        phone.plan(60 * S, Does::CopyCancelled);
        phone.start(None, None);
        assert_eq!(*phone.said.borrow(), [(1, Refusal::Stopped)]);
        assert!(phone.shelf_takes_buttons());
    }

    #[test]
    fn a_call_to_java_that_fails_is_no_start() {
        for broken in ["holdLaunch", "launchApp", "releaseLaunch", "launchOutcome"] {
            let phone = Phone::new();
            phone.broken.borrow_mut().push(broken);
            phone.start(Some(S), None);
            assert!(phone.shelf_takes_buttons(), "{broken}");
            let asked = matches!(broken, "releaseLaunch" | "launchOutcome");
            assert_eq!(phone.outs.get(), u32::from(asked), "{broken}: a game Java never took is never out");
            assert!(matches!(phone.said.borrow()[..], [(1, Refusal::Unreachable(_))]), "{broken}");
            // Nothing of it comes up later.
            phone.plans.borrow_mut().push((phone.clock.get(), 1, Does::Ready(Duration::ZERO)));
            phone.passes(S);
            assert!(phone.activities.borrow().is_empty(), "{broken}");
            phone.broken.borrow_mut().clear();
            phone.plan(S, Does::Ready(Duration::ZERO));
            phone.start(None, None);
            assert_eq!(phone.handed.borrow().len(), 1, "{broken}: the next start is a start");
        }
    }

    #[test]
    fn a_start_given_up_never_opens_though_java_could_not_be_told() {
        // Java's cancel can't be reached, and the look for the app comes back after the shelf gave the start up.
        let phone = Phone::new();
        phone.broken.borrow_mut().push("cancelLaunch");
        phone.plan(READY_WITHIN + 10 * S, Does::Ready(S));
        phone.start(None, Some(READY_WITHIN));
        assert!(phone.shelf_takes_buttons());
        phone.passes(20 * S);
        assert!(phone.activities.borrow().is_empty(), "no game comes up over the shelf");
        // Nor over Android's home screen.
        phone.press_a();
        phone.goes_behind();
        assert!(phone.shelf_takes_buttons(), "Home ends the start");
        phone.plans.borrow_mut().push((phone.clock.get(), 2, Does::Ready(Duration::ZERO)));
        phone.passes(S);
        assert!(phone.activities.borrow().is_empty(), "no game comes up over the home screen");
        phone.plan(S, Does::Ready(Duration::ZERO));
        phone.start(None, Some(READY_WITHIN));
        assert_eq!((&phone.activities.borrow()[..], &phone.handed.borrow()[..]), (&[3][..], &[3][..]), "the next start is a start");
    }

    #[test]
    fn a_game_android_is_being_given_is_out_though_java_does_not_answer() {
        // Java stops answering while Android opens the app, which takes longer than Java may be silent.
        let phone = Phone::new();
        phone.broken.borrow_mut().extend(["launchOutcome", "cancelLaunch"]);
        phone.plan(S, Does::Ready(3 * HEARD_WITHIN));
        phone.start(None, Some(READY_WITHIN));
        assert_eq!(*phone.activities.borrow(), [1]);
        assert!(!phone.shelf_takes_buttons() && phone.said.borrow().is_empty(), "the game is out, the shelf doesn't say it isn't");
        assert_eq!(*phone.handed.borrow(), [1]);
        // The call that starts it fails on its way back: Android has the game all the same.
        let phone = Phone::new();
        phone.broken_after.set(true);
        phone.plan(Duration::ZERO, Does::Ready(S));
        phone.start(None, Some(READY_WITHIN));
        assert_eq!(*phone.activities.borrow(), [1]);
        assert!(!phone.shelf_takes_buttons() && phone.said.borrow().is_empty(), "the game is out");
    }

    #[test]
    fn a_refusal_heard_late_leaves_the_next_start_alone() {
        let phone = Phone::new();
        // The first start's time is up. Before the shelf hears of it the player went Home, came back and started a game.
        *phone.meanwhile.borrow_mut() = Some(Box::new(|phone| {
            phone.goes_behind();
            phone.comes_back();
            phone.press_a();
        }));
        phone.start(None, Some(READY_WITHIN));
        let next = phone.attempts.current();
        assert_eq!(phone.game_out(), Some(next), "the next game keeps the buttons");
        assert_eq!(*phone.java.borrow(), (next, "preparing".into()), "and Java goes on with it");
        assert!(phone.said.borrow().iter().all(|(start, _)| *start == 1), "nothing is said about it: {:?}", phone.said.borrow());
    }

    #[test]
    fn home_as_a_start_ends_cancels_no_start_to_come() {
        let phone = Phone::new();
        *phone.meanwhile.borrow_mut() = Some(Box::new(|phone| phone.goes_behind()));
        phone.start(None, Some(READY_WITHIN));
        assert!(phone.cancels.borrow().iter().all(|start| *start == 1), "only the start there was: {:?}", phone.cancels.borrow());
        assert_eq!(*phone.said.borrow(), [(1, Refusal::TimedOut)], "said once");
    }

    #[test]
    fn leaving_cancels_only_a_start_android_does_not_have() {
        let phone = Phone::new();
        let first = Start(&phone, phone.attempts.begin(true));
        assert!(ask(&first, first.1, Some("holdLaunch"), "launchApp", &[]));
        assert!(!phone.attempts.released());
        assert!(leave(&first, first.1), "Home during the scene");
        assert!(phone.shelf_takes_buttons() && phone.attempts.released());
        follow(&first, first.1, None, Some(READY_WITHIN));
        refuse(&first, first.1, Refusal::Said("open".into()));
        assert!(phone.said.borrow().is_empty() && phone.handed.borrow().is_empty(), "its watch has nothing more to say");
        // Handed over: the view goes behind the game, that is no cancel.
        phone.plan(S, Does::Ready(Duration::ZERO));
        phone.start(None, Some(READY_WITHIN));
        let second = Start(&phone, phone.attempts.current());
        assert!(!leave(&second, second.1) && !phone.shelf_takes_buttons());
        refuse(&first, first.1, Refusal::Stopped);
        assert!(!phone.shelf_takes_buttons() && phone.said.borrow().is_empty(), "an old start closes nothing of a new one");
        assert_eq!(phone.attempts.back(), Some((second.1, second.1)), "the way back is the second's");
        assert_eq!(phone.attempts.back(), None, "once");
    }

    /// Android's UI thread takes the start as the watch gives it up and the view goes behind: one of them has it.
    #[test]
    fn a_start_is_taken_or_given_up_never_both() {
        let attempts: Attempts<u64> = Attempts::new();
        let turn = std::sync::Barrier::new(3);
        let (mut taken, mut given_up) = (0, 0);
        for _ in 0..3000 {
            let start = attempts.begin(true);
            attempts.out(start, start);
            let (take, refused, left) = std::thread::scope(|s| {
                let take = s.spawn(|| (turn.wait(), attempts.take(start)).1);
                let refused = s.spawn(|| (turn.wait(), attempts.refuse(start, Refusal::TimedOut)).1);
                turn.wait();
                let left = attempts.give_up_quietly(start);
                (take.join().unwrap(), refused.join().unwrap(), left)
            });
            assert_eq!([take, refused, left].iter().filter(|won| **won).count(), 1, "{take} {refused} {left}");
            assert_eq!(attempts.playing(), take, "the game is out if Android has it");
            assert_eq!(attempts.take_refused().is_some(), refused);
            taken += u32::from(take);
            given_up += u32::from(refused || left);
        }
        assert_eq!(taken + given_up, 3000);
    }
}
