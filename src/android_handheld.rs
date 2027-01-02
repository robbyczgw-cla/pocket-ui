//! Android's handheld view (android/handheld/app_android.rs): where the games are on an Android handheld (the es_systems.cfg
//! made from these folders is `play_route_cfg::es_systems`) and the name the
//! Mobile view knows each one by. Plain functions over paths, so the Linux tests check them (the App's side is Android-only).
//!
//! - The games are in a `ROMs` folder (any case: Android's shared storage ignores it) on internal storage and on each card
//!   (`/storage/XXXX-XXXX/ROMs`), one folder per system, as ROCKNIX names them.
//! - A game's key is the one the Mobile view gave it before 0.9.1 (`game_key`): the storage provider's document id, `authority:id`,
//!   with the folders' real names, hashed; Gambatte folded in for Game Boy when it plays them. The same key is the same
//!   saves and moments in the player, whichever view started it.
use std::path::{Path, PathBuf};

pub mod continue_feed;
pub mod files;
pub mod mobile;
pub mod picked;

/// Android's external storage provider: the authority of every document id of shared storage and cards.
pub const STORAGE_AUTHORITY: &str = "com.android.externalstorage.documents";

/// A completed startup read can serve exactly one foreground transition, and only
/// if package, core, launcher and library inputs are still the same.
pub struct FrontReads(std::sync::Mutex<Option<String>>);

impl FrontReads {
    pub const fn new() -> Self {
        Self(std::sync::Mutex::new(None))
    }

    pub fn started(&self, generation: Option<String>) {
        *self.0.lock().unwrap_or_else(|e| e.into_inner()) = generation;
    }

    pub fn read_again(&self, current: Option<String>) -> bool {
        let start = self.0.lock().unwrap_or_else(|e| e.into_inner()).take();
        start.is_none() || start != current
    }
}

impl Default for FrontReads {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod front_reads_tests {
    use super::FrontReads;

    #[test]
    fn hardened_first_front_retries_failed_interrupted_and_changed_reads() {
        for (start, current) in [(None, Some("A")), (Some("A"), None), (Some("A"), Some("B"))] {
            let reads = FrontReads::new();
            reads.started(start.map(str::to_owned));
            assert!(reads.read_again(current.map(str::to_owned)), "{start:?} to {current:?}");
        }
        let reads = FrontReads::new();
        reads.started(Some("A".into()));
        reads.started(None);
        assert!(reads.read_again(Some("A".into())));
    }

    /// A cold start reads the phone once before its first frame; every later return to the front reads it again.
    #[test]
    fn a_cold_start_reads_the_phone_once_and_every_return_reads_it_again() {
        let reads = std::cell::Cell::new(0);
        let read = || reads.set(reads.get() + 1);
        let front = FrontReads::new();
        // The start (`android_main`), then its window (`adopt_window` → `android_resumed`).
        read();
        front.started(Some("one".into()));
        if front.read_again(Some("one".into())) {
            read();
        }
        assert_eq!(reads.get(), 1, "one read for the cold start");
        // Back from a game, from Home, from another app: each reads again.
        for n in 2..5 {
            if front.read_again(Some("one".into())) {
                read();
            }
            assert_eq!(reads.get(), n);
        }
        // A front before the start read anything (no start in this process): read.
        let fresh = FrontReads::new();
        assert!(fresh.read_again(Some("one".into())) && fresh.read_again(Some("one".into())));
    }
}

/// Single-entry guard for `android_main` in the `:handheld` process.
///
/// `winit::EventLoop` can only be created once per process; if Android ever enters
/// `android_main` a second time in the same process, claiming the slot returns `false`
/// so the duplicate entry exits cleanly instead of panicking with `SIGABRT`.
pub struct MainEntryGuard(std::sync::atomic::AtomicBool);

impl MainEntryGuard {
    pub const fn new() -> Self {
        Self(std::sync::atomic::AtomicBool::new(false))
    }

    /// Claims the process's single native entry slot.
    /// Returns `true` for the first caller and `false` for every subsequent caller.
    pub fn try_enter(&self) -> bool {
        self.0
            .compare_exchange(
                false,
                true,
                std::sync::atomic::Ordering::AcqRel,
                std::sync::atomic::Ordering::Acquire,
            )
            .is_ok()
    }
}

impl Default for MainEntryGuard {
    fn default() -> Self {
        Self::new()
    }
}

/// Coordinates secondary-display game sessions in the `:handheld` process by `launch_id`, rejecting duplicate, stale,
/// or foreign end notifications and keeping top-display dark mode in sync with the actual launch route reported by Java.
pub struct SecondaryLaunchTracker {
    state: std::sync::Mutex<SecondaryLaunchState>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct SecondaryLaunchState {
    secondary: bool,
    launch_id: u64,
}

impl SecondaryLaunchTracker {
    pub const fn new() -> Self {
        Self { state: std::sync::Mutex::new(SecondaryLaunchState { secondary: false, launch_id: 0 }) }
    }

    /// Records the actual launch route reported by `HandheldActivity.startGame`:
    /// - `secondary == true && !failed && launch_id != 0`: secondary-display session is active under `launch_id`.
    /// - `secondary == false` (normal top launch, pre-check fallback, runtime fallback, or failure): clears secondary
    ///   state so the shelf never stays stuck dark or bound to a stale launch id.
    pub fn record_route(&self, secondary: bool, launch_id: u64, failed: bool) {
        let mut s = self.state.lock().unwrap_or_else(|p| p.into_inner());
        if secondary && !failed && launch_id != 0 {
            s.secondary = true;
            s.launch_id = launch_id;
        } else {
            s.secondary = false;
            s.launch_id = 0;
        }
    }

    /// Whether the shelf should stay dark while a secondary-display game is active.
    pub fn is_secondary_active(&self) -> bool {
        let s = self.state.lock().unwrap_or_else(|p| p.into_inner());
        s.secondary && s.launch_id != 0
    }

    /// Whether the shelf should stay dark on `android_resumed()` (sleep/wake, focus bounce) instead of prematurely
    /// consuming `PLAYING` and `playing_note`. Bound strictly to the active secondary session until confirmed
    /// teardown or process death arrives via `accept_ended(launch_id)` — never relies on flaky task queries.
    pub fn should_stay_dark_on_resume(&self, is_our_player: bool, has_playing: bool) -> bool {
        is_our_player && has_playing && self.is_secondary_active()
    }

    /// Active secondary launch id, or `0` when no secondary session is active.
    pub fn active_launch_id(&self) -> u64 {
        self.state.lock().unwrap_or_else(|p| p.into_inner()).launch_id
    }

    /// Accepts a `PlayerEnded(launch_id)` notification ONLY if it matches the currently active secondary launch id.
    /// Duplicates, stale launch ids from earlier games, or foreign/zero ids are ignored without touching active state.
    pub fn accept_ended(&self, launch_id: u64) -> bool {
        if launch_id == 0 {
            return false;
        }
        let mut s = self.state.lock().unwrap_or_else(|p| p.into_inner());
        if s.secondary && s.launch_id == launch_id {
            s.secondary = false;
            s.launch_id = 0;
            true
        } else {
            false
        }
    }

    /// Clears secondary state on cancel or confirmed session teardown.
    pub fn clear(&self) {
        let mut s = self.state.lock().unwrap_or_else(|p| p.into_inner());
        s.secondary = false;
        s.launch_id = 0;
    }
}

impl Default for SecondaryLaunchTracker {
    fn default() -> Self {
        Self::new()
    }
}

/// Carry the shelf's resolved title into the player; a filename is only a fallback for an unnamed launch.
pub fn player_title(name: &str, path: &Path) -> String {
    if name.trim().is_empty() {
        crate::library::display_name(path.file_stem().and_then(|s| s.to_str()).unwrap_or_default())
    } else {
        name.to_string()
    }
}

/// Where `PocketActivity.launchApp` keeps why another emulator app wasn't opened after it said "" (a word: `storage`, `open`).
pub const APP_START_ERROR: &str = "app-start-error";

/// What the shelf says when the Activity couldn't hand `name` to another emulator app after the start's scene (before,
/// that start only went to the log). `storage`: pocket-ui couldn't write its note of the game that plays (`LaunchNote`
/// FAILED), also when even the word couldn't be kept; `open`: Android refused to open the app; `files`: the RetroArch on the
/// device can't open a game by its path (`EmulatorIntents.readsSharedFiles`: the Google Play build uses Android's Storage
/// Access Framework since 2026), so it would only have shown a black screen; `nethersx2`: NetherSX2 without All files
/// access, which boots no disc from our content URI ("Please insert a … disc", RG556 02.12.2026); `duckstation`: DuckStation
/// without All files access and a game of several files (.cue with its .bin tracks, .m3u), which it can't put together from a
/// content URI (`FileAccess.wantsPath`). Said by `launchApp` at once (`start_refused_word`): `read`, the game's file can't be
/// read; `missing`, no app of the game's Runs on choice or its console is on the device any more; `busy`, a start before
/// it is still on its way; anything else is `open`.
pub fn app_start_failed(name: &str, why: Option<&str>) -> String {
    match why.map(str::trim) {
        Some("open") => format!("{name} didn't start: Android couldn't open the emulator app. Open it once from Android, then try again."),
        Some("files") => format!("{name} didn't start: this RetroArch can't open games from your folders. Allow it All files access in Android's settings, or install RetroArch from retroarch.com."),
        Some("nethersx2") => format!("{name} didn't start: NetherSX2 can't open games from your folders. Allow it All files access in Android's settings, or choose ARMSX2 on the game's Runs on page."),
        Some("duckstation") => format!("{name} didn't start: DuckStation can't open games made of several files (.cue, .m3u) from your folders. Allow it All files access in Android's settings, or choose another emulator on the game's Runs on page."),
        Some("read") => format!("{name} didn't start: pocket-ui can't read the game's file any more. Check that the storage it is on is still there, then try again."),
        Some("busy") => format!("{name} didn't start: another game is still on its way to its emulator app. Try again in a moment."),
        Some("missing") => format!("{name} didn't start: the emulator app for it isn't on this device any more. Install it again, or choose another emulator on the game's Runs on page."),
        _ => format!("{name} didn't start: pocket-ui couldn't write to the device's storage. Make some room and try again."),
    }
}

/// The word for `app_start_failed` when `PocketActivity.launchApp` refused the start at once (its answer: "Can't read <path>",
/// or why no app could take the game: "No compatible emulator installed (…)", "Install and configure the emulator first: …").
/// Before, that answer went only to the log and the shelf guessed at a missing BIOS (an Android analysis 02.12.2026).
pub fn start_refused_word(said: &str) -> &'static str {
    if said.starts_with("Can't read") {
        "read"
    } else if said.starts_with("Already opening a game") {
        "busy"
    } else if ["No compatible emulator installed", "Install and configure the emulator first", "No emulator profile"].iter().any(|w| said.starts_with(w)) {
        "missing"
    } else {
        "open"
    }
}

/// Whether this window coming into focus is the way back from a game handed to another emulator app: the start that handed
/// it (`handed`, the start's number) is the current one (`turn`), a game is still out (`playing`), and the window lost the
/// focus to it since that start (`left`: `Focused(false)` or a suspend). Without `left`, the first focus of a window just
/// made counted (RG556 03.12.2026: a cold tap on the Continue widget for a Dolphin game started Dolphin from the first
/// `resumed`, the hand-over was noted 25 ms later and the fresh window's first focus 66 ms after the start ended the game
/// "after 0 s": no play time, no way back).
pub fn back_from_app(handed: u64, turn: u64, playing: bool, left: bool) -> bool {
    handed != 0 && handed == turn && playing && left
}

/// Azahar (and Lime3DS, the same app under its old name) closes at once when a game comes before its first-start setup
/// ("DirectoryInitialization has to run at least once", night QA 27.11.2026): another app can't see that setup, so a game
/// that is back this soon gets the way out.
pub const AZAHAR_SETUP: &str = "Azahar closed right away. If it isn't set up yet, open Azahar once and finish its setup, then start the game again.";

/// A game back from Azahar sooner than this counts as one Azahar didn't open (the start's scene is counted in).
pub const AZAHAR_QUICK_RETURN: std::time::Duration = std::time::Duration::from_secs(20);

/// Any other emulator app back this soon (the start's scene counted in): most likely the game never came up (NetherSX2
/// without its BIOS, hakuX without its games folder, ARMSX2's first start), and that looked like a normal short session.
/// The line says the player is back, not that the app closed: coming back by Home or Recents leaves it running (RG Rotate
/// on Android, 05.12.2026).
pub const APP_SETUP: &str = "Back from the emulator app after a few seconds. If the game didn't start there, open that app once and finish its setup (BIOS, games folder), or choose another emulator on the game's Runs on page.";

/// A game back from an app other than Azahar sooner than this counts as one that didn't come up.
pub const APP_QUICK_RETURN: std::time::Duration = std::time::Duration::from_secs(15);

/// The sentence for a game back from another emulator app after `played`, if it was back that soon: Azahar's own (its
/// setup), any other app's general one. None for no app (`package` empty).
pub fn quick_return_hint(package: &str, played: std::time::Duration) -> Option<&'static str> {
    let azahar = matches!(package, "org.azahar_emu.azahar" | "io.github.lime3ds.android" | "io.github.azaharplus.android");
    if azahar {
        return (played < AZAHAR_QUICK_RETURN).then_some(AZAHAR_SETUP);
    }
    (!package.is_empty() && played < APP_QUICK_RETURN).then_some(APP_SETUP)
}

/// What the native loop knows as Android puts the handheld view in front again (`HandheldActivity.onResume` and
/// `onNewIntent`, `UserEvent::ViewInFront`). The view's `HandheldActivity` is the root of its task and our own player on
/// the top screen opens in that task above it, so the view in front means nothing of ours is over it any more.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct InFront {
    /// The native window was never taken away since the game was handed over (no `suspended`): Android's `resumed` with
    /// a new window, the usual way back, will not come.
    pub window_kept: bool,
    /// A game is out (`PLAYING`).
    pub playing: bool,
    /// The start's scene let the game go (`RELEASED`): before that the start is still the shelf's own.
    pub released: bool,
    /// The Activity has the start but hasn't handed it to Android yet (`launchOnItsWay`): the player is still to come.
    pub on_its_way: bool,
    /// The game went to another emulator app: its way back is the window's focus (`back_from_app`).
    pub other_app: bool,
    /// Our player runs on the lower screen while the view stays in front: its end comes as `PlayerEnded`.
    pub lower_screen: bool,
    /// Which hand-over to Android this start's confirmed route was (`LaunchRoute`, `HandheldActivity.HAND_OFFS`). None:
    /// no route yet, a failed one (its notice is the start's end), or only an earlier start's.
    pub routed: Option<u64>,
    /// The hand-overs to Android there had been when the view in front was said (`nativeViewInFront`).
    pub said_after: u64,
}

/// Whether the view in front again is the way back from our own player although its window was never taken: Home pressed
/// while the player was still opening (Android ends the player before it ever covered the view), or a player that ended
/// before its first frame. Without this the shelf kept the game "out" and gave every button and touch to a game that
/// wasn't there (the whole view seemed frozen until Android took its window away).
///
/// Only a view in front said after this start's confirmed hand-over counts: one said before it (an `onResume` or
/// `onNewIntent` still queued as the start was handed over) never ends the start, and a start whose route failed ends
/// with its own notice, never as a quiet way back.
pub fn way_back_in_front(s: InFront) -> bool {
    s.window_kept
        && s.playing
        && s.released
        && !s.on_its_way
        && !s.other_app
        && !s.lower_screen
        && s.routed.is_some_and(|hand_off| s.said_after >= hand_off)
}

#[cfg(test)]
mod way_back_in_front_tests {
    use super::{way_back_in_front, InFront};
    use std::collections::VecDeque;

    /// What `HandheldActivity` says to the native loop, in the order it said it (one queue, as the loop's proxy).
    enum Said {
        /// `nativeViewInFront(handOffs)`.
        InFront(u64),
        /// `nativeLaunchRoute`: the hand-over's number, and whether `startActivity` failed.
        Route { hand_off: u64, failed: bool },
    }

    /// The Activity's side and the native loop's side of the handheld view, event by event: Android's calls on the UI
    /// thread queue what they say, the loop takes it later (`run`). Counts the ways back (the window's `resumed`, or the
    /// view in front again) and the start failures said on the shelf.
    #[derive(Default)]
    struct View {
        // The Activity (UI thread).
        hand_offs: u64,
        queue: VecDeque<Said>,
        on_its_way: bool,
        // The native loop.
        window: bool,
        playing: bool,
        released: bool,
        turn: u64,
        routed: Option<(u64, u64)>,
        way_backs: u32,
        notices: Vec<&'static str>,
        shelf_inputs: u32,
    }

    impl View {
        fn shelf() -> Self {
            View { window: true, released: true, ..Default::default() }
        }
        /// The loop starts a game (`PLAYING`, a new `LAUNCH_TURN`) with its scene; the Activity has it on its way.
        fn start(&mut self) {
            self.playing = true;
            self.released = false;
            self.turn += 1;
            self.on_its_way = true;
        }
        fn release(&mut self) {
            self.released = true;
        }
        /// `startGame`: a new hand-over number, `startActivity`, the route said; the start is no longer on its way.
        fn hand_over(&mut self, fails: bool) {
            self.hand_offs += 1;
            self.queue.push_back(Said::Route { hand_off: self.hand_offs, failed: fails });
            self.on_its_way = false;
        }
        /// `onResume` / `onNewIntent`.
        fn android_in_front(&mut self) {
            self.queue.push_back(Said::InFront(self.hand_offs));
        }
        /// The loop takes what was said (`android_launch_route`, `android_view_in_front`).
        fn run(&mut self) {
            while let Some(said) = self.queue.pop_front() {
                match said {
                    Said::Route { hand_off, failed } => {
                        self.routed = (!failed).then_some((self.turn, hand_off));
                        if failed && std::mem::take(&mut self.playing) {
                            self.notices.push("Game couldn't start");
                        }
                    }
                    Said::InFront(said_after) => {
                        let turn = self.turn;
                        let s = InFront {
                            window_kept: self.window,
                            playing: self.playing,
                            released: self.released,
                            on_its_way: self.on_its_way,
                            routed: self.routed.filter(|(t, _)| *t == turn).map(|(_, h)| h),
                            said_after,
                            ..Default::default()
                        };
                        if way_back_in_front(s) {
                            self.take_way_back();
                        }
                    }
                }
            }
        }
        fn window_gone(&mut self) {
            self.window = false;
        }
        /// `resumed`: a new window, and with it the way back of a game still out (`android_resumed`).
        fn window_made(&mut self) {
            self.window = true;
            self.take_way_back();
        }
        fn take_way_back(&mut self) {
            if std::mem::take(&mut self.playing) {
                self.way_backs += 1;
            }
        }
        /// A button or a touch: the shelf takes it only with no game out (with one out it goes to the game).
        fn press(&mut self) {
            if !self.playing {
                self.shelf_inputs += 1;
            }
        }
    }

    /// The Retroid Pocket Duo: the player was started and Home came 76 ms later, before the player ever covered the view.
    /// Android ended the player and put the view in front, but its window was never taken, so no `resumed` came.
    #[test]
    fn home_right_after_the_player_opened_brings_the_shelf_back() {
        let mut v = View::shelf();
        v.start();
        v.release();
        v.hand_over(false);
        v.android_in_front();
        v.run();
        assert_eq!(v.way_backs, 1, "the view in front again with its window kept is the way back");
        assert!(!v.playing, "no game is out any more: buttons and touch reach the shelf");
        // Home pressed a second time on the shelf: nothing more.
        v.android_in_front();
        v.run();
        assert_eq!(v.way_backs, 1);
    }

    /// After that way back the shelf is the shelf again: buttons and touch reach it, and the next game starts and is out.
    #[test]
    fn after_home_the_shelf_takes_buttons_and_touch_again() {
        let mut v = View::shelf();
        v.start();
        v.release();
        v.hand_over(false);
        v.press();
        v.run();
        assert_eq!(v.shelf_inputs, 0, "with the game out the press goes to it");
        v.android_in_front();
        v.run();
        for _ in 0..3 {
            v.press();
        }
        assert_eq!(v.shelf_inputs, 3, "back from Home every press reaches the shelf");
        v.start();
        v.release();
        v.hand_over(false);
        v.run();
        assert!(v.playing, "the next start is out again");
    }

    /// An `onResume`/`onNewIntent` said before a start was handed over (still in the queue as the Activity handed it to
    /// Android) never ends that start: its player is still to come.
    #[test]
    fn a_view_in_front_said_before_the_hand_over_never_ends_the_start() {
        let mut v = View::shelf();
        v.android_in_front();
        v.start();
        v.release();
        v.android_in_front();
        v.hand_over(false);
        v.run();
        assert_eq!((v.way_backs, v.playing), (0, true), "both were said before the hand-over");
        // Also when the earlier start's route is the one the loop knows (a second game after one that came back).
        let mut v = View::shelf();
        v.start();
        v.release();
        v.hand_over(false);
        v.window_gone();
        v.run();
        v.window_made();
        assert_eq!(v.way_backs, 1);
        v.start();
        v.release();
        v.android_in_front();
        v.hand_over(false);
        v.run();
        assert_eq!((v.way_backs, v.playing), (1, true), "said before the second hand-over");
        // Said after it: that is the way back.
        v.android_in_front();
        v.run();
        assert_eq!((v.way_backs, v.playing), (2, false));
    }

    /// A start whose `startActivity` failed ends with its notice, also when a view in front was said before the route.
    #[test]
    fn a_failed_start_keeps_its_notice_with_a_view_in_front_before_its_route() {
        let mut v = View::shelf();
        v.start();
        v.release();
        v.android_in_front();
        v.hand_over(true);
        v.android_in_front();
        v.run();
        assert_eq!(v.notices, ["Game couldn't start"], "the failure is said on the shelf");
        assert_eq!(v.way_backs, 0, "never a quiet way back instead");
        assert!(!v.playing);
    }

    /// The usual way: the player covered the view, its window went, Home brings it back. The way back runs once, with the
    /// new window, whichever of the two Android reports first.
    #[test]
    fn a_game_that_covered_the_view_comes_back_once_with_its_new_window() {
        for in_front_first in [true, false] {
            let mut v = View::shelf();
            v.start();
            v.release();
            v.hand_over(false);
            v.run();
            v.window_gone();
            if in_front_first {
                v.android_in_front();
                v.run();
                assert_eq!(v.way_backs, 0, "no window yet: the new window's `resumed` brings the way back");
                v.window_made();
            } else {
                v.window_made();
                v.android_in_front();
                v.run();
            }
            assert_eq!(v.way_backs, 1, "in front first: {in_front_first}");
        }
    }

    /// Home during the start's scene, or while the Activity still holds the start: the start goes on (the player comes),
    /// no way back from a game that isn't out yet.
    #[test]
    fn a_start_not_yet_handed_to_android_is_not_ended_by_the_view_in_front() {
        let mut v = View::shelf();
        v.start();
        v.android_in_front();
        v.run();
        assert_eq!((v.way_backs, v.playing), (0, true), "the start's scene");
        v.release();
        v.android_in_front();
        v.run();
        assert_eq!((v.way_backs, v.playing), (0, true), "the Activity's start still queued");
        v.hand_over(false);
        v.android_in_front();
        v.run();
        assert_eq!(v.way_backs, 1);
    }

    /// The view in front with no game out (a dialog of Android's over it, Home on the shelf): nothing happens.
    #[test]
    fn no_game_out_no_way_back() {
        let mut v = View::shelf();
        v.android_in_front();
        v.run();
        assert_eq!(v.way_backs, 0);
    }

    /// Other emulator apps and our player on the lower screen have their own way back (the focus, `PlayerEnded`); with no
    /// confirmed route, or one said before it, there is none.
    #[test]
    fn other_apps_the_lower_screen_and_unrouted_starts_keep_their_own_way() {
        let out = InFront { window_kept: true, playing: true, released: true, routed: Some(4), said_after: 4, ..Default::default() };
        assert!(way_back_in_front(out));
        assert!(way_back_in_front(InFront { said_after: 5, ..out }));
        assert!(!way_back_in_front(InFront { other_app: true, ..out }));
        assert!(!way_back_in_front(InFront { lower_screen: true, ..out }));
        assert!(!way_back_in_front(InFront { routed: None, ..out }));
        assert!(!way_back_in_front(InFront { said_after: 3, ..out }));
    }
}

#[cfg(test)]
mod back_from_app_tests {
    use super::back_from_app;

    /// The cold tap on the device: the hand-over is noted, then the new window gets its first focus without ever having lost
    /// it: no way back. The rule before (handed, current, playing) said yes here.
    #[test]
    fn a_new_window_s_first_focus_is_no_way_back_from_the_emulator_app() {
        let (turn, playing) = (1, true);
        assert!(!back_from_app(turn, turn, playing, false), "first focus of a fresh window, the app not yet in front");
        assert!(back_from_app(turn, turn, playing, true), "the app had the focus, this window has it again: the way back");
    }

    #[test]
    fn only_the_current_hand_over_of_a_game_still_out_counts() {
        assert!(!back_from_app(0, 0, true, true), "nothing handed");
        assert!(!back_from_app(1, 2, true, true), "an older start's hand-over");
        assert!(!back_from_app(2, 2, false, true), "no game out any more (its end was taken)");
    }
}

#[cfg(test)]
mod app_start_tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn a_start_another_app_never_got_says_why_in_every_language() {
        let storage = app_start_failed("Mars3D", Some("storage"));
        let open = app_start_failed("Mars3D", Some("open\n"));
        let files = app_start_failed("Mars3D", Some("files"));
        let nether = app_start_failed("Mars3D", Some("nethersx2"));
        let duck = app_start_failed("Mars3D", Some("duckstation"));
        let read = app_start_failed("Mars3D", Some(start_refused_word("Can't read /storage/1234-ABCD/ROMs/n3ds/Mars3D.3ds")));
        let missing = app_start_failed("Mars3D", Some(start_refused_word("Install and configure the emulator first: org.ppsspp.ppsspp")));
        assert!(read.contains("can't read the game's file"), "{read}");
        assert!(missing.contains("isn't on this device") && missing.contains("Runs on"), "{missing}");
        assert_eq!(start_refused_word("No compatible emulator installed (com.armsx2)"), "missing");
        assert_eq!(start_refused_word("Already opening a game"), "busy");
        assert_eq!(start_refused_word("Invalid RetroArch core"), "open", "anything else: Android couldn't open it");
        let busy = app_start_failed("Mars3D", Some("busy"));
        assert!(busy.contains("still on its way"), "{busy}");
        assert!(duck.starts_with("Mars3D didn't start") && duck.contains("DuckStation") && duck.contains(".cue") && duck.contains("All files access"), "{duck}");
        assert!(nether.contains("NetherSX2") && nether.contains("ARMSX2") && nether.contains("All files access"), "{nether}");
        assert!(files.starts_with("Mars3D didn't start") && files.contains("All files access") && files.contains("retroarch.com"), "{files}");
        assert!(storage.starts_with("Mars3D didn't start") && storage.contains("storage"));
        assert!(open.contains("Android couldn't open the emulator app"));
        assert_eq!(app_start_failed("Mars3D", None), storage, "even the word not kept: storage");
        for lang in crate::i18n::Lang::ALL.iter().copied().filter(|l| *l != crate::i18n::Lang::En) {
            let _l = crate::i18n::for_this_thread(lang);
            for line in [storage.as_str(), open.as_str(), files.as_str(), nether.as_str(), duck.as_str(), read.as_str(), missing.as_str(), busy.as_str(), AZAHAR_SETUP, APP_SETUP] {
                let said = crate::i18n::tr(line);
                assert_ne!(said, line, "{lang:?} has no line for {line}");
                if line != AZAHAR_SETUP && line != APP_SETUP { assert!(said.contains("Mars3D"), "{lang:?}: the game's name stays in {said}"); }
            }
        }
    }

    #[test]
    fn a_quick_return_from_an_emulator_app_asks_for_its_setup() {
        for package in ["org.azahar_emu.azahar", "io.github.lime3ds.android", "io.github.azaharplus.android"] {
            assert_eq!(quick_return_hint(package, Duration::from_secs(2)), Some(AZAHAR_SETUP), "{package}");
            assert_eq!(quick_return_hint(package, Duration::from_secs(5 * 60)), None, "{package}: a real session");
        }
        // Any other app back at once: NetherSX2 without a BIOS, hakuX without its games folder looked like a short session
        // (an Android analysis 02.12.2026).
        for package in ["xyz.aethersx2.android", "come.nanodata.armsx2", "com.rfandango.haku_x", "org.ppsspp.ppsspp", "com.github.stenzek.duckstation"] {
            assert_eq!(quick_return_hint(package, Duration::from_secs(4)), Some(APP_SETUP), "{package}");
            assert_eq!(quick_return_hint(package, Duration::from_secs(16)), None, "{package}: a short real session");
        }
        assert_eq!(quick_return_hint("", Duration::from_secs(2)), None, "no app");
    }
}

#[cfg(test)]
mod player_title_tests {
    #[test]
    fn pause_menu_keeps_the_shelf_title_for_every_kind_of_name() {
        for (file, title) in [
            ("snes/Donkey Kong 1 - Country.sfc", "Donkey Kong Country"),
            ("psx/SCES_003.44.bin", "Crash Bandicoot"),
            ("gba/Supar Mario.gba", "Super Mario Advance"),
            ("gb/Tetris (World).gb", "Mein Tetris — 日本語"),
            ("megadrive/game.zip", "Streets of Rage 2"),
        ] {
            assert_eq!(super::player_title(title, std::path::Path::new(file)), title, "{file}");
        }
        assert_eq!(super::player_title("", std::path::Path::new("Tetris (World).gb")), "Tetris");
    }
}

pub use crate::android_volumes::{child_ci, is_card, is_long_volume, is_rocknix_storage};

/// The BIOS files for `system` in the `bios` folder (any case) of each of `roots`: `(file, name)`, the name as the player's
/// own BIOS folder keeps it (`document_library::bios_file`, Dreamcast's under `dc/`; `BiosFiles.java` takes only those),
/// the exact size only, the first of a name wins. Dreamcast's files are also read from `bios/dc`, where ROCKNIX's Flycast
/// keeps them, so a ROCKNIX card or folder copied over plays the same. Only a search: nothing is moved or copied here.
pub fn bios_files(system: &str, roots: &[PathBuf]) -> Vec<(PathBuf, String)> {
    let mut out: Vec<(PathBuf, String)> = Vec::new();
    for root in roots {
        let Some(bios) = child_ci(root, "bios") else { continue };
        let mut dirs = vec![bios.clone()];
        if system == "dreamcast" {
            dirs.extend(child_ci(&bios, "dc"));
        }
        for dir in dirs {
            let Ok(entries) = std::fs::read_dir(&dir) else { continue };
            for e in entries.flatten() {
                let Some((s, name, size)) = crate::document_library::bios_file(&e.file_name().to_string_lossy()) else { continue };
                let matches = s == system
                    || (system == "pcengine" && s == "pcenginecd")
                    || (matches!(system, "megacd" | "megacdjp") && s == "segacd");
                if matches && e.metadata().is_ok_and(|m| m.is_file() && m.len() == size as u64) && !out.iter().any(|(_, n)| *n == name) {
                    out.push((e.path(), name));
                }
            }
        }
    }
    out
}

/// Why each entry of `storage`, and each volume Android reports, is or isn't read for games, one line each, for the log (a
/// tester's report says which card was seen and why it was left out).
pub fn storage_report(storage: &Path) -> Vec<String> {
    storage_report_with(storage, &crate::android_volumes::reported())
}

/// [`storage_report`] with the volumes Android `reported`.
pub fn storage_report_with(storage: &Path, reported: &[PathBuf]) -> Vec<String> {
    let mut out = Vec::new();
    let mut paths: Vec<PathBuf> = match std::fs::read_dir(storage) {
        Ok(d) => d.filter_map(|e| e.ok()).map(|e| e.path()).collect(),
        Err(e) => {
            out.push(format!("{} can't be listed ({e}): only the volumes Android reports are known", storage.display()));
            Vec::new()
        }
    };
    paths.extend(reported.iter().filter(|r| !paths.contains(r)).cloned().collect::<Vec<_>>());
    paths.sort();
    let used = crate::android_volumes::merged(storage, reported);
    out.extend(paths.iter().map(|path| {
        let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let outside = path.parent() != Some(storage);
        let top = if name == "emulated" { storage.join("emulated/0") } else { path.clone() };
        let roms = || child_ci(&top, "roms");
        let why = match name.as_str() {
            "self" => "skipped: Android's link to internal storage".to_string(),
            "emulated" => roms().map_or("internal storage, no ROMs folder".to_string(), |r| format!("internal storage, reads {}", r.display())),
            n if !outside && is_card(n) => roms().map_or("card (FAT/exFAT), no ROMs folder at its top".to_string(), |r| format!("card (FAT/exFAT), reads {}", r.display())),
            n if !is_card(n) && (outside || is_long_volume(n) || reported.contains(path)) && is_rocknix_storage(path) => "card with a long id and ROCKNIX's .config: left to ROCKNIX (the first start offers its games)".to_string(),
            n if !outside && is_long_volume(n) => roms().map_or("card with a long id (ext4/NTFS), no ROMs folder at its top".to_string(), |r| format!("card with a long id (ext4/NTFS), reads {}", r.display())),
            _ if used.contains(path) => roms().map_or("card Android reports, no ROMs folder at its top".to_string(), |r| format!("card Android reports, reads {}", r.display())),
            _ if reported.contains(path) => "skipped: Android reports it, but it is another card's second mount or no usable folder".to_string(),
            _ if !path.is_dir() => "skipped: not a folder".to_string(),
            _ => "skipped: not a card's name".to_string(),
        };
        if outside { format!("{}: {why}", path.display()) } else { format!("{name}: {why}") }
    }));
    out
}

/// The `ROMs` folders under `storage` (`/storage`): internal storage's first, then each card's in name order: FAT/exFAT
/// cards (`1234-ABCD`), cards with a longer id (ext4, NTFS) and the volumes Android reports, except a ROCKNIX card's
/// partition (`is_rocknix_storage`).
pub fn roms_roots(storage: &Path) -> Vec<PathBuf> {
    roms_roots_with(storage, &crate::android_volumes::reported())
}

/// [`roms_roots`] with the volumes Android `reported`.
pub fn roms_roots_with(storage: &Path, reported: &[PathBuf]) -> Vec<PathBuf> {
    let mut roots: Vec<PathBuf> = child_ci(&storage.join("emulated/0"), "roms").into_iter().collect();
    roots.extend(crate::android_volumes::merged(storage, reported).iter().filter_map(|card| child_ci(card, "roms")));
    roots
}

/// The storage provider's document id of a file on shared storage or a card ("primary:ROMs/gba/x.gba",
/// "1234-ABCD:ROMs/gba/x.gba"); None elsewhere.
pub fn document_id(path: &Path) -> Option<String> {
    // A game of a folder read through Android: its placeholder names its document (`picked`).
    if let Some(id) = picked::placeholder_id(path) {
        return Some(id);
    }
    let path = path.to_str()?;
    if let Some(rest) = path.strip_prefix("/storage/emulated/0/") {
        return Some(format!("primary:{rest}"));
    }
    let Some(rest) = path.strip_prefix("/storage/") else {
        // A card mounted elsewhere, as Android reported it: the storage provider names it by its folder too.
        return crate::android_volumes::split(Path::new(path)).filter(|(_, inner)| !inner.is_empty()).map(|(volume, inner)| format!("{volume}:{inner}"));
    };
    let (volume, inner) = rest.split_once('/')?;
    (volume != "emulated" && volume != "self").then(|| format!("{volume}:{inner}"))
}

/// The Mobile view's key of the game at `path` (`ui::game_key`): FNV-1a of `authority:document id`, and Gambatte folded in
/// for a Game Boy or Game Boy Color game when Gambatte plays them (`gambatte`).
pub fn game_key(path: &Path, system: &str, gambatte: bool) -> Option<String> {
    Some(document_key(&document_id(path)?, system, gambatte))
}

/// [`game_key`] of a document id (a picked folder's game, its id read with its URI: `picked::document`).
pub fn document_key(id: &str, system: &str, gambatte: bool) -> String {
    let key = format!("{STORAGE_AUTHORITY}:{id}");
    let mut hash = fnv(0xcbf29ce484222325, &key);
    if gambatte && matches!(system, "gb" | "gbc") {
        hash = fnv(hash, "gambatte");
    }
    format!("{hash:016x}")
}

/// Whether a game started with `core` gets Gambatte's key ([`game_key`]): Gambatte's, and armGBA's while Settings → Game
/// Boy core says Gambatte, as the Mobile view keys every Game Boy game by that setting (`ui::game_key`). So armGBA shares
/// the in-game save of the core the setting starts, and both views find its moments in one folder.
pub fn gambatte_key(core: &str, gambatte_setting: bool) -> bool {
    core == "gambatte" || (core == crate::armgba::CORE && gambatte_setting)
}

fn fnv(start: u64, s: &str) -> u64 {
    s.bytes().fold(start, |h, b| (h ^ u64::from(b)).wrapping_mul(0x100000001b3))
}


/// A game's moments in the player: `states/<key>/<stem>` under the app's data (`frozen_phone::base`). The Linux pages ask
/// for `<states>/<system>/<stem>` (`slots::base_at`); this answers with the player's folder of that game, so the open case,
/// Continue and the card's slots read what the player wrote, and the other way round. The key is the player's own
/// ([`game_key`] of the file): asked with the ROM, two files with one name in a system (internal storage and the card) are
/// two games (the shelf kept the first one's key for both). Asked by name only, a name two
/// files share answers None: no moment is better than the other game's.
#[derive(Debug, Default)]
pub struct StateKeys {
    gambatte: bool,
    /// (system, stem) → the key of the one file with that name; None when two files share it.
    keys: std::collections::HashMap<(String, String), Option<String>>,
}

impl StateKeys {
    /// Rebuild the name index at expiry or when a different core owns the moments.
    pub fn current(cache: &mut Option<(std::time::Instant, StateKeys)>, now: std::time::Instant,
                   gambatte: bool, load: impl FnOnce() -> StateKeys) -> &StateKeys {
        if cache.as_ref().is_none_or(|(at, keys)| keys.gambatte() != gambatte
            || now.duration_since(*at) >= std::time::Duration::from_secs(5)) {
            *cache = Some((now, load()));
        }
        &cache.as_ref().unwrap().1
    }

    /// The keys of `games` (system id, file), for lookups by name only.
    pub fn of(games: &[(String, PathBuf)], gambatte: bool) -> Self {
        let mut keys: std::collections::HashMap<(String, String), Option<String>> = std::collections::HashMap::new();
        for (system, path) in games {
            let (Some(stem), Some(key)) = (path.file_stem().and_then(|s| s.to_str()), game_key(path, system, gambatte)) else { continue };
            keys.entry((system.clone(), stem.to_string()))
                .and_modify(|known| if known.as_deref() != Some(key.as_str()) { *known = None })
                .or_insert(Some(key));
        }
        StateKeys { gambatte, keys }
    }

    /// Whether Gambatte's keys were used (Settings → Game Boy core): the keys are made again when that changes.
    pub fn gambatte(&self) -> bool {
        self.gambatte
    }

    /// `states/<key>/<stem>` under the player's data: by the file itself when `rom` is a shared-storage path (the key the
    /// player uses at launch), else by the name when exactly one game has it; None otherwise.
    pub fn base(&self, player_data: &Path, system: &str, stem: &str, rom: Option<&Path>) -> Option<PathBuf> {
        let key = match rom.and_then(|rom| game_key(rom, system, self.gambatte)) {
            Some(key) => key,
            None => self.keys.get(&(system.to_string(), stem.to_string()))?.clone()?,
        };
        Some(player_data.join("states").join(key).join(stem))
    }
}

/// Computes `states/<key>/<stem>` directly from a known shared-storage `rom` path without loading [`StateKeys`].
pub fn direct_state_base(player_data: &Path, system: &str, stem: &str, rom: &Path, gambatte: bool) -> Option<PathBuf> {
    let key = game_key(rom, system, gambatte)?;
    Some(player_data.join("states").join(key).join(stem))
}

/// Stateful resolver used by Android's `state_base`: computes `states/<key>/<stem>` directly whenever `rom`
/// is a shared-storage path, caching the Gambatte setting for 5 s and only scanning the full library into
/// [`StateKeys`] when a lookup lacks a direct ROM path.
#[derive(Default)]
pub struct StateBaseLookup {
    gambatte: Option<(std::time::Instant, bool)>,
    keys: Option<(std::time::Instant, StateKeys)>,
}

impl StateBaseLookup {
    pub const fn new() -> Self {
        Self { gambatte: None, keys: None }
    }

    pub fn forget_keys(&mut self) {
        self.keys = None;
    }

    pub fn set_core(&mut self, gambatte: bool) {
        self.gambatte = Some((std::time::Instant::now(), gambatte));
    }

    pub fn core(&mut self, read: impl FnOnce() -> bool) -> bool {
        if let Some((at, value)) = self.gambatte {
            if at.elapsed() < std::time::Duration::from_secs(5) { return value; }
        }
        let value = read();
        self.set_core(value);
        value
    }

    pub fn resolve(
        &mut self,
        player_data: &Path,
        system: &str,
        stem: &str,
        rom: Option<&Path>,
        read_gambatte: impl FnOnce() -> bool,
        load_keys: impl FnOnce(bool) -> StateKeys,
    ) -> Option<PathBuf> {
        let gambatte = self.core(read_gambatte);
        if let Some(base) = rom.and_then(|p| direct_state_base(player_data, system, stem, p, gambatte)) {
            return Some(base);
        }
        StateKeys::current(&mut self.keys, std::time::Instant::now(), gambatte, || load_keys(gambatte))
            .base(player_data, system, stem, rom)
    }
}

#[cfg(test)]
mod state_base_lookup_tests {
    use super::*;

    #[test]
    fn state_base_lookup_resolves_rom_paths_without_scanning_library() {
        let player = Path::new("/data/user/0/xyz.pocketui.app/files");
        let mut lookup = StateBaseLookup::new();
        let mut gambatte_reads = 0usize;
        let mut library_scans = 0usize;

        for i in 0..500usize {
            let rom = PathBuf::from(format!("/storage/emulated/0/ROMs/gba/Game{i}.gba"));
            let stem = format!("Game{i}");
            let base = lookup.resolve(
                player,
                "gba",
                &stem,
                Some(&rom),
                || {
                    gambatte_reads += 1;
                    true
                },
                |g| {
                    library_scans += 1;
                    StateKeys::of(&[], g)
                },
            );
            let expected = direct_state_base(player, "gba", &stem, &rom, true).unwrap();
            assert_eq!(base.as_ref(), Some(&expected));
        }
        assert_eq!(library_scans, 0, "known ROM paths must never trigger a full library scan");
        assert_eq!(gambatte_reads, 1, "gambatte setting is read once across the batch");

        // Fallback lookup without a ROM path loads StateKeys once and reuses it.
        let rom0 = PathBuf::from("/storage/emulated/0/ROMs/gb/Tetris.gb");
        let by_name = lookup.resolve(
            player,
            "gb",
            "Tetris",
            None,
            || {
                gambatte_reads += 1;
                true
            },
            |g| {
                library_scans += 1;
                StateKeys::of(&[("gb".into(), rom0.clone())], g)
            },
        );
        assert_eq!(by_name, direct_state_base(player, "gb", "Tetris", &rom0, true));
        assert_eq!(library_scans, 1);
        lookup.set_core(false);
        let changed = lookup.resolve(player, "gb", "Tetris", None, || panic!("already published"),
            |g| StateKeys::of(&[("gb".into(), rom0.clone())], g));
        assert_eq!(changed, direct_state_base(player, "gb", "Tetris", &rom0, false));
        assert_ne!(changed, by_name);
    }
}

/// What the player is handed for a game the handheld view starts (`launchPath`'s `settings`): the Mobile view's file
/// (`launcher.json`, which also holds what only the Mobile view has) with the handheld view's own choices over it. What
/// the handheld view's Settings say is what the game shows; a look the handheld view never changed is the start look.
pub fn launch_settings(launcher: &str, view: &serde_json::Value, picture: Option<GamePicture>, cheat_text: &str, moment: bool) -> String {
    let mut prefs = serde_json::from_str::<serde_json::Value>(launcher).ok().filter(|v| v.is_object()).unwrap_or_else(|| serde_json::json!({}));
    for key in VIEW_KEYS {
        match view.get(key) {
            Some(v) => prefs[key] = v.clone(),
            None => {
                prefs.as_object_mut().map(|o| o.remove(key));
            }
        }
    }
    if view.get("language").is_none() {
        // Follows the phone, as the handheld view does when no language was chosen (the older spelling too).
        prefs.as_object_mut().map(|o| o.remove("german"));
    }
    match view.get("animations").and_then(|a| a.as_str()).map(str::to_ascii_lowercase).as_deref() {
        Some("cozy") => prefs["cozy"] = true.into(),
        Some("quick") => prefs["cozy"] = false.into(),
        _ => {
            prefs.as_object_mut().map(|o| o.remove("cozy"));
        }
    }
    // The game's settings as this view keeps them (`options::GameSettings`): their effective values for what no file has,
    // and where its files are, so the player's pause menu reads and writes them as pocket-core's does on Linux.
    for key in ["picture", "settings_dir", "settings_rom"] {
        prefs.as_object_mut().map(|o| o.remove(key));
    }
    if let Some(p) = picture {
        prefs["picture"] = serde_json::to_value(&p.values).unwrap_or_default();
        prefs["settings_dir"] = p.dir.to_string_lossy().into_owned().into();
        prefs["settings_rom"] = p.rom.to_string_lossy().into_owned().into();
    }
    // The player shows the handhelds' pause menu for a game from this view (`pause_list`), not the Mobile view's sheet.
    prefs["pause_menu"] = "handheld".into();
    // Settings › Controls › Game rumble: the view keeps it in its own folder (`files/handheld/haptics.json`), the player reads
    // the app's (`files/haptics.json`); the view's choice goes with the start and wins there (`rumble::player_games_rumble`).
    match view.get("games_rumble").and_then(|v| v.as_bool()) {
        Some(on) => prefs["games_rumble"] = on.into(),
        None => {
            prefs.as_object_mut().map(|o| o.remove("games_rumble"));
        }
    }
    // Dual-screen Android handheld: lets the `:player` process know whether `Options › Picture › Play on` should be shown.
    match view.get("play_on_available").and_then(|v| v.as_bool()) {
        Some(on) => prefs["play_on_available"] = on.into(),
        None => {
            prefs.as_object_mut().map(|o| o.remove("play_on_available"));
        }
    }
    // Kids Mode: lets the `:player` process disable save-slot writes/loads cleanly when locked.
    match view.get("kids_mode").and_then(|v| v.as_bool()) {
        Some(on) => prefs["kids_mode"] = on.into(),
        None => {
            prefs.as_object_mut().map(|o| o.remove("kids_mode"));
        }
    }
    prefs["cheat_text"] = cheat_text.into();
    prefs["frozen_shown"] = moment.into();
    prefs.to_string()
}

/// The handheld view's settings (`settings.json`) that the player shows too: its language, the look of its menus, Console
/// boot screen (`boot_screen`), Mono audio (`mono_audio`), Headphone pause (`headphone_pause_off`), where the pads' A sits in games (`game_buttons`), and Lower
/// screen (`second_screen_off`, `second_screen_external`: a DS game on two displays, `ds_dual`). The same names and
/// shapes as the Mobile view's file (`Preferences`), so a value copies as it is.
const VIEW_KEYS: [&str; 17] = ["language", "text_size", "colours", "font", "retro_colours", "retro_letters", "prompts", "motion", "extras", "gba_model", "boot_screen", "mono_audio", "headphone_pause_off", "game_buttons", "second_screen_off", "second_screen_external", "dock_external_p1"];

/// A game's settings for the player (`launch_settings`): their effective values (`options::GameSettings::effective`) and
/// the folder and ROM whose `game_settings` files hold them.
pub struct GamePicture {
    pub values: std::collections::BTreeMap<String, String>,
    pub dir: PathBuf,
    pub rom: PathBuf,
}

impl GamePicture {
    pub fn load(data: &Path, system: &str, rom: &Path) -> Self {
        GamePicture { values: crate::options::GameSettings::load(data, system, rom).effective(), dir: data.to_path_buf(), rom: rom.to_path_buf() }
    }
}

/// A game's cheats for the player (`launch_settings`' `cheat_text`), as Linux's Options › Cheats lists them
/// (`cheats::launch_text`): the player's own `.cht` first (beside the game, in a `cheats` folder there, or in
/// `cheats/<system>/` one folder up), then the database's from Settings › Games › Box art & downloads › Cheats
/// (`cheat_data::android_pack`). None in Hardcore, whose player offers no cheats either (`achievements::hardcore`).
pub fn launch_cheats(data: &Path, system: &str, rom: &Path, hardcore: bool) -> String {
    if hardcore {
        return String::new();
    }
    crate::cheats::launch_text(system, rom, &[crate::cheat_data::android_pack(data)], crate::cheats::LAUNCH_MAX)
}

/// The handheld view keeps RetroAchievements' tallies and badges (`<data>/achievements`) in its own data folder; the player
/// keeps them in the app's. One folder for both, so the player scores into the tallies the shelf reads. Whatever the handheld
/// view had already is moved over, none of it is lost. (The sign-in is a file of its own: `achievements::account::share_in`.)
pub fn share_account(view_data: &Path, player_data: &Path) -> std::io::Result<()> {
    let (own, shared) = (view_data.join("achievements"), player_data.join("achievements"));
    std::fs::create_dir_all(&shared)?;
    match std::fs::symlink_metadata(&own) {
        Ok(m) if m.file_type().is_symlink() => return Ok(()),
        Ok(_) => {
            // What the view had moves over; a file the player has too stays the player's (its sign-in is the newer one).
            for e in std::fs::read_dir(&own)?.filter_map(|e| e.ok()) {
                let to = shared.join(e.file_name());
                if !to.exists() {
                    std::fs::rename(e.path(), to)?;
                }
            }
            std::fs::remove_dir_all(&own)?;
        }
        Err(_) => std::fs::create_dir_all(view_data)?,
    }
    std::os::unix::fs::symlink(&shared, &own)
}

/// The Mobile view's play history (`launcher.json`'s `played`, when each game was last started, and `play_secs`, by the
/// storage provider's document) in this view's recent games, for the games in this view's folders (`es_systems`, the
/// es_systems.cfg made here): a game played in Mobile is no "Not played yet" here, and its time goes on from Mobile's.
/// What was taken is noted in `mobile-history.json` in `view_data`, so the next start takes only what Mobile added since:
/// time played on both sides adds up, and the newer last start wins. A missing or broken file, another app's folder or a
/// game that isn't here takes nothing. Returns how many games got something; the caller saves the list.
pub fn take_mobile_history(recents: &mut crate::recents::Recents, view_data: &Path, launcher: &str, es_systems: &str) -> usize {
    let (changed, note) = stage_mobile_history(recents, view_data, launcher, es_systems);
    note.keep();
    changed
}

/// What [`take_mobile_history`] took, to be noted in `mobile-history.json` once the recent games holding it are saved
/// (`keep`): a start that ends before that takes it again, never loses it.
#[must_use]
pub struct MobileNote(Option<(PathBuf, std::collections::BTreeMap<String, (u64, u64)>)>);

impl MobileNote {
    pub fn keep(self) {
        if let Some((path, taken)) = self.0 {
            let _ = crate::fsutil::write_json(&path, &taken);
        }
    }
}

/// [`take_mobile_history`] without noting it yet: the caller keeps the note after saving the list.
pub fn stage_mobile_history(recents: &mut crate::recents::Recents, view_data: &Path, launcher: &str, es_systems: &str) -> (usize, MobileNote) {
    let Ok(prefs) = serde_json::from_str::<serde_json::Value>(launcher) else { return (0, MobileNote(None)) };
    let Some(played) = prefs["played"].as_object() else { return (0, MobileNote(None)) };
    let note = view_data.join("mobile-history.json");
    let mut taken: std::collections::BTreeMap<String, (u64, u64)> = crate::fsutil::read_json_or_backup(&note).unwrap_or_default();
    let systems = system_dirs(es_systems);
    // A game of a folder read through Android is its placeholder (`picked`), any other the file itself.
    let picked = picked::Index::load(view_data);
    let document_path = |id: &str| picked::path_of_document(view_data, &picked, id);
    let mut changed = 0;
    for (key, at) in played {
        let Some(at) = at.as_u64() else { continue };
        let secs = prefs["play_secs"][key].as_u64().unwrap_or(0);
        let (was_at, was_secs) = taken.get(key).copied().unwrap_or_default();
        let add = secs.saturating_sub(was_secs);
        if at <= was_at && add == 0 {
            continue;
        }
        let Some(path) = key.strip_prefix(STORAGE_AUTHORITY).and_then(|k| k.strip_prefix(':')).and_then(document_path) else { continue };
        // The system whose folder holds the file (the nearest, for a game in a folder of its own).
        let Some((system, _)) = systems.iter().filter(|(_, dir)| path.starts_with(dir)).max_by_key(|(_, dir)| dir.as_os_str().len()) else { continue };
        let name = crate::library::display_name(path.file_stem().and_then(|s| s.to_str()).unwrap_or_default());
        recents.take_over(system, &name, &path, at, add);
        taken.insert(key.clone(), (at.max(was_at), secs.max(was_secs)));
        changed += 1;
    }
    (changed, MobileNote((changed > 0).then_some((note, taken))))
}

/// Every game the Mobile view has played, as files: the keys of `mobile-history.json` that [`take_mobile_history`] keeps
/// (all of them, while the recent games keep only 20). Sealed new games asks it, so a game played in the Mobile view is
/// never in its film on this view's shelf. Missing or broken note: none.
pub fn mobile_played(view_data: &Path) -> std::collections::HashSet<PathBuf> {
    let taken: std::collections::BTreeMap<String, (u64, u64)> = crate::fsutil::read_json_or_backup(&view_data.join("mobile-history.json")).unwrap_or_default();
    let picked = picked::Index::load(view_data);
    taken.keys().filter_map(|key| key.strip_prefix(STORAGE_AUTHORITY).and_then(|k| k.strip_prefix(':')).and_then(|id| picked::path_of_document(view_data, &picked, id))).collect()
}

/// The systems' names and folders in an es_systems.cfg.
fn system_dirs(es_systems: &str) -> Vec<(String, PathBuf)> {
    let tag = |s: &str, t: &str| s.split(&format!("<{t}>")).nth(1).and_then(|r| r.split(&format!("</{t}>")).next()).map(|v| v.replace("&lt;", "<").replace("&gt;", ">").replace("&amp;", "&"));
    es_systems.split("<system>").skip(1).filter_map(|s| Some((tag(s, "name")?, PathBuf::from(tag(s, "path")?)))).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::TestDir;

    fn dirs(root: &Path, list: &[&str]) {
        for d in list {
            std::fs::create_dir_all(root.join(d)).unwrap();
        }
    }

    /// A card's games were not read at all (only /storage/emulated/0/ROMs): every card with a ROMs
    /// folder is a root, after internal storage.
    #[test]
    fn the_roms_folders_on_internal_storage_and_on_every_card_are_roots() {
        let s = TestDir::new("android-roots");
        dirs(&s, &["emulated/0/ROMs/gba", "1234-ABCD/roms/snes", "1234-ABCD/.config/someapp", "5678-EF01/Music", "self/primary", "416aa52f-5e6c-43bf-a961-0131731c1bef/roms/gba", "416aa52f-5e6c-43bf-a961-0131731c1bef/.config/system", "9b2f1e3d-4a5b-6c7d-8e9f-0a1b2c3d4e5f/roms/nes", "9b2f1e3d-4a5b-6c7d-8e9f-0a1b2c3d4e5f/.config/otherapp"]);
        let roots = roms_roots(&s);
        assert_eq!(roots, vec![s.join("emulated/0/ROMs"), s.join("1234-ABCD/roms"), s.join("9b2f1e3d-4a5b-6c7d-8e9f-0a1b2c3d4e5f/roms")], "ROCKNIX's partition (.config/system) is ROCKNIX's; another app's .config makes no card ROCKNIX's");
    }

    /// Discord #testers 05.12.2026 (Odin 2 Portal, Thor): a ROMs folder moved onto the SD card was never read. A card that
    /// isn't FAT shows under a long id (ext4 UUID, NTFS serial); without ROCKNIX's .config it is the player's card now. The
    /// log line for each /storage entry says what was read and why something wasn't.
    #[test]
    fn a_card_with_a_long_id_is_read_unless_it_is_rocknix_s() {
        let s = TestDir::new("android-roots-long");
        dirs(&s, &["emulated/0/", "9c1f2e3d-4a5b-6c7d-8e9f-0a1b2c3d4e5f/ROMs/psx", "0123456789ABCDEF/Roms/gba", "self/primary", "abc"]);
        let roots = roms_roots(&s);
        assert_eq!(roots, vec![s.join("0123456789ABCDEF/Roms"), s.join("9c1f2e3d-4a5b-6c7d-8e9f-0a1b2c3d4e5f/ROMs")]);
        let report = storage_report(&s).join("\n");
        for want in ["0123456789ABCDEF: card with a long id (ext4/NTFS), reads", "emulated: internal storage, no ROMs folder", "self: skipped", "abc: skipped: not a card's name"] {
            assert!(report.contains(want), "{want}:\n{report}");
        }
        assert!(!is_long_volume("--------") && !is_long_volume("1234-ABCD") && is_long_volume("0123456789ABCDEF"));
    }

    /// The games of a card Android reports are read like any card's: with a /storage that can't be listed, under a label, and
    /// mounted elsewhere. ROCKNIX's partition stays out, and the log says why each one is or isn't read.
    #[test]
    fn a_card_android_reports_is_read_for_games() {
        let s = TestDir::new("android-roots-reported");
        dirs(&s, &["storage/1234-ABCD/ROMs/gba", "storage/SDCARD1/Roms/snes", "mnt/CARD/roms/nes", "storage/LINUX/roms", "storage/LINUX/.config/system", "storage/EMPTY"]);
        let reported: Vec<PathBuf> = ["storage/1234-ABCD", "storage/SDCARD1", "mnt/CARD", "storage/LINUX", "storage/EMPTY"].iter().map(|p| s.join(p)).collect();
        let want = [s.join("mnt/CARD/roms"), s.join("storage/1234-ABCD/ROMs"), s.join("storage/SDCARD1/Roms")];
        let closed = s.join("closed");
        assert_eq!(roms_roots_with(&closed, &reported), want, "/storage can't be listed");
        assert_eq!(roms_roots_with(&s.join("storage"), &reported), want, "and with the listing");
        assert_eq!(roms_roots_with(&closed, &[]), Vec::<PathBuf>::new());
        let report = storage_report_with(&closed, &reported).join("\n");
        assert!(report.contains("can't be listed"), "{report}");
        let report = storage_report_with(&s.join("storage"), &reported).join("\n");
        for want in ["SDCARD1: card Android reports, reads", "EMPTY: card Android reports, no ROMs folder", "LINUX: card with a long id and ROCKNIX's .config: left to ROCKNIX", "mnt/CARD: card Android reports, reads"] {
            assert!(report.contains(want), "{want}:\n{report}");
        }
    }

    const MANIFEST: &str = include_str!("../android/AndroidManifest.xml");
    const POCKET: &str = include_str!("../android/java/xyz/pocketui/app/PocketBase.java");
    const HANDHELD: &str = include_str!("../android/java/xyz/pocketui/app/HandheldActivity.java");

    fn activity_tag(name: &str) -> &'static str {
        let at = MANIFEST.find(&format!("android:name=\".{name}\"")).unwrap_or_else(|| panic!("{name} in the manifest"));
        let end = MANIFEST[at..].find('>').unwrap() + at;
        &MANIFEST[at..end]
    }

    /// The Chinese font files reach the app: the APK carries them in assets/fonts (build-apk.sh, apk_audit.py), and
    /// every activity that starts native code copies them to files/fonts first (`ShippedFonts`), where
    /// `text_fallback::shipped_dir` looks once per process; afterwards would be too late.
    #[test]
    fn the_chinese_fonts_are_copied_out_of_the_apk_before_the_native_code_starts() {
        const PLAYER: &str = include_str!("../android/java/xyz/pocketui/app/PlayerActivity.java");
        const FONTS: &str = include_str!("../android/java/xyz/pocketui/app/ShippedFonts.java");
        const BUILD: &str = include_str!("../scripts/android/build-apk.sh");
        const AUDIT: &str = include_str!("../scripts/android/apk_audit.py");
        for (name, src) in [("PocketBase", &POCKET[POCKET.find("abstract class PocketBase").unwrap()..]), ("PlayerActivity", PLAYER)] {
            let create = &src[src.find("protected void onCreate(").unwrap_or_else(|| panic!("{name} onCreate"))..];
            let (install, sup) = (create.find("ShippedFonts.install(this)"), create.find("super.onCreate("));
            assert!(install.is_some() && install < sup, "{name}: the fonts before super.onCreate");
        }
        assert!(FONTS.contains("\"fonts\"") && FONTS.contains("assets.list(\"fonts\")") && FONTS.contains("renameTo"));
        assert!(BUILD.contains("scripts/shipped-fonts.sh \"$OUT/apk/assets\""));
        for f in ["FusionPixel12-zh_hans-CJK.otf", "NotoSansSC-Regular-CJK.otf", "FusionPixel12-ja-CJK.otf", "NotoSansJP-Regular-CJK.otf", "Galmuri11-KSX1001.ttf", "NotoSansKR-Regular-KSX1001.otf"] {
            assert!(AUDIT.contains(&format!("assets/fonts/{f}")), "{f}");
            assert!(include_str!("../scripts/shipped-fonts.sh").contains(f), "{f}");
        }
    }

    /// The player's dialogs (`inLanguage`): every language of the row counts as chosen, so one without lines there
    /// (Korean, 21.11.2026) is English, never the phone's: on a German phone, Korean chosen gave German dialogs.
    #[test]
    fn the_players_dialogs_take_every_language_of_the_row_as_chosen() {
        let at = POCKET.find("private static String inLanguage(").expect("inLanguage");
        let chosen = POCKET[at..].lines().find(|l| l.contains("boolean chosen=")).expect("the chosen line");
        for lang in crate::i18n::Lang::ALL {
            let code = serde_json::to_string(&lang).unwrap();
            let code = code.trim_matches('"');
            // A variable of its own (`de||es||…`) or the setting written out (`\"language\":\"ko\"`).
            let named = chosen.contains(&format!("{code}||")) || chosen.contains(&format!("\\\"language\\\":\\\"{code}\\\""));
            assert!(named, "{lang:?} ({code}) is not taken as chosen: {chosen}");
        }
    }

    /// Android can't take a view down and make it again in its process (its native loop never ends): a pad paired, a new
    /// language or keyboard is followed by the view itself (an ANR when a pad was paired).
    #[test]
    fn both_views_follow_a_paired_pad_and_a_new_language_themselves() {
        for name in ["HandheldActivity"] {
            let tag = activity_tag(name);
            for change in ["keyboard|", "navigation", "locale", "layoutDirection", "orientation", "screenSize"] {
                assert!(tag.contains(change), "{name} configChanges lacks {change}: {tag}");
            }
        }
    }

    /// The first start speaks the device's language (a German Odin 2 Mini welcomed in English, 13.11.): the view's start sets
    /// `LANG` from the Activity's `language()` (Android's locale) before anything reads settings, and only when none is set, so
    /// `i18n::system_default` takes it while settings.json has no language and a choice made in Settings still wins.
    #[test]
    fn the_handheld_view_starts_in_the_device_s_language() {
        const MAIN: &str = include_str!("../android/handheld/app_android.rs");
        let start = &MAIN[MAIN.find("fn android_main(").expect("android_main")..];
        let lang = start.find(r#"bridge("language", &[])"#).expect("the view asks Android for its language");
        let set = start.find(r#"std::env::set_var("LANG", lang)"#).expect("and puts it in LANG");
        let data = start.find(r#"bridge("dataPath""#).expect("the data path");
        assert!(lang < set && set < data, "LANG is set before the data (and settings) are read");
        assert!(start[..lang].contains(r#"std::env::var_os("LANG").is_none_or"#), "only where no LANG is set");
        assert!(POCKET.contains("public String language()"), "the Activity's base answers language()");
        assert_eq!(crate::i18n::Lang::from_locale("de"), crate::i18n::Lang::De);
        assert_eq!(crate::i18n::Lang::from_locale("es"), crate::i18n::Lang::Es);
    }

    /// A phone's camera hole (19.11.2026, 20:9 phones at 2400x1080 in landscape: it stood over the pause menu's and the game
    /// info's left edge): the Linux pages fill their window edge to edge with no safe insets, so the Handheld view's window
    /// keeps out of the hole's edge (`LAYOUT_IN_DISPLAY_CUTOUT_MODE_NEVER`). A panel without a hole (Mini V2) is unchanged.
    /// The Mobile view lays out into the safe insets and keeps the edges round the hole.
    #[test]
    fn the_handheld_view_keeps_out_of_a_camera_hole() {
        let base = &POCKET[POCKET.find("abstract class PocketBase").expect("PocketBase")..];
        assert!(base.contains("attrs.layoutInDisplayCutoutMode = cutoutMode();"), "the window's cutout mode is the view's own");
        let mode = |java: &str| {
            let at = java.find("protected int cutoutMode()").expect("cutoutMode");
            java[at..at + java[at..].find('}').unwrap()].to_string()
        };
        assert!(mode(HANDHELD).contains("LAYOUT_IN_DISPLAY_CUTOUT_MODE_NEVER"), "the Handheld view: {}", mode(HANDHELD));
        assert!(HANDHELD.contains("extends PocketBase"));
    }

    /// A view that ends ends its process before NativeActivity's onDestroy waits for the native loop (before: the
    /// Mobile view after a switch, the handheld view taken down by Android).
    #[test]
    fn both_views_end_their_process_before_native_activity_s_on_destroy() {
        for (name, java) in [("HandheldActivity", HANDHELD)] {
            let start = java.find("protected void onDestroy()").unwrap_or_else(|| panic!("{name} has an onDestroy"));
            let body = &java[start..];
            let body = &body[..body.find("super.onDestroy()").unwrap_or_else(|| panic!("{name} calls super.onDestroy"))];
            assert!(body.contains("Views.endProcess(this)"), "{name} ends its process first: {body}");
        }
        assert!(!HANDHELD[HANDHELD.find("protected void onDestroy()").unwrap()..].split("super.onDestroy()").next().unwrap().contains("isFinishing()"),
            "the handheld view ends its process whether it was finished or taken down");
    }

    /// The launcher's icon or Home while a game of the handheld view is paused brings that task back as it was (before,
    /// starting the singleTask view cleared the player away): the launcher entry is an alias of the singleTask view itself.
    #[test]
    fn the_launcher_entry_brings_the_handheld_view_s_task_back_instead_of_starting_it() {
        let at = MANIFEST.find("<activity-alias android:name=\".PocketActivity\"").expect("the launcher entry");
        assert!(MANIFEST[at..].starts_with("<activity-alias android:name=\".PocketActivity\" android:targetActivity=\".HandheldActivity\""));
        assert!(activity_tag("HandheldActivity").contains("android:launchMode=\"singleTask\""));
    }

    /// NativeActivity reads `android.app.lib_name` from the component that started it. Started by the launcher's
    /// alias, an alias without it looked for libmain.so and the app closed at once: the alias and the Activity name one library.
    #[test]
    fn the_launcher_alias_names_the_handheld_library_as_the_activity_does() {
        let at = MANIFEST.find("<activity-alias android:name=\".PocketActivity\"").expect("the launcher entry");
        let alias = &MANIFEST[at..at + MANIFEST[at..].find("</activity-alias>").expect("closed")];
        let lib = "<meta-data android:name=\"android.app.lib_name\" android:value=\"pocket_handheld\" />";
        assert!(alias.contains(lib), "{alias}");
        assert!(MANIFEST.matches(lib).count() >= 2, "the Activity names it too");
        for filter in ["category.LAUNCHER", "category.LEANBACK_LAUNCHER", "category.HOME"] {
            assert!(alias.contains(filter), "the alias keeps {filter}");
        }
    }

    #[test]
    fn document_ids_of_internal_storage_and_cards() {
        assert_eq!(document_id(Path::new("/storage/emulated/0/Roms/GBA/x.gba")).as_deref(), Some("primary:Roms/GBA/x.gba"));
        assert_eq!(document_id(Path::new("/storage/1234-ABCD/ROMs/gba/x.gba")).as_deref(), Some("1234-ABCD:ROMs/gba/x.gba"));
        assert_eq!(document_id(Path::new("/data/x.gba")), None);
    }

    fn games() -> Vec<(String, PathBuf)> {
        vec![
            ("gba".into(), PathBuf::from("/storage/emulated/0/ROMs/gba/Ace Combat Advance.gba")),
            ("gb".into(), PathBuf::from("/storage/1234-ABCD/roms/GB/Tetris.gb")),
            ("snes".into(), PathBuf::from("/storage/emulated/0/ROMs/snes/ActRaiser.sfc")),
        ]
    }

    #[test]
    fn hardened_known_moments_follow_core_changes_and_moved_roms() {
        let data = TestDir::new("moving-moments");
        let now = std::time::Instant::now();
        let card = games()[1].1.clone();
        let moved = PathBuf::from("/storage/emulated/0/ROMs/GB/Tetris.gb");
        let mut cache = None;
        let mut lookup = |secs, gambatte, path: &Path| {
            let keys = StateKeys::current(&mut cache, now + std::time::Duration::from_secs(secs), gambatte,
                || StateKeys::of(&[("gb".into(), path.to_owned())], gambatte));
            keys.base(&data, "gb", "Tetris", None).unwrap()
        };
        let original = lookup(0, false, &card);
        let switched = lookup(1, true, &card);
        let relocated = lookup(7, true, &moved);
        assert_ne!(original, switched);
        assert_eq!(switched, data.join("states").join(game_key(&card, "gb", true).unwrap()).join("Tetris"));
        assert_eq!(relocated, data.join("states").join(game_key(&moved, "gb", true).unwrap()).join("Tetris"));
    }

    /// The shelf looked for moments in `/storage/roms/savestates/<system>/`, the player writes them in
    /// `states/<key>/`: every case stayed closed and the card had no slots, Continue only worked by the player's own key.
    /// What the player wrote is what the Linux pages read (the open case, Continue, the card's slots), and what they write
    /// is where the player looks.
    #[test]
    fn the_shelf_reads_the_moments_where_the_player_wrote_them() {
        let data = TestDir::new("handheld-states");
        let keys = StateKeys::of(&games(), false);
        let key = game_key(Path::new("/storage/emulated/0/ROMs/gba/Ace Combat Advance.gba"), "gba", false).unwrap();
        let base = keys.base(&data, "gba", "Ace Combat Advance", None).expect("a game of the shelf has its folder");
        assert_eq!(base, crate::frozen_phone::base(&data, &key, "Ace Combat Advance.gba"), "the player's own layout, states/<key>/<stem>");
        // The player quit: its auto moment and a slot it saved are on the card.
        std::fs::create_dir_all(base.parent().unwrap()).unwrap();
        std::fs::write(crate::slots::auto_path(&base), b"moment").unwrap();
        std::fs::write(crate::slots::state_path(&base, 2), b"slot").unwrap();
        let resolver = |system: &str, stem: &str, rom: Option<&Path>| keys.base(&data, system, stem, rom);
        let seen = crate::slots::base_with(Some(&resolver), "gba", "Ace Combat Advance", None);
        assert!(crate::slots::auto_candidates(&crate::slots::auto_path(&seen), false).iter().any(|f| f.is_file()), "the open case: the moment is found");
        let set = crate::states::StateSet::pocket_core(&seen);
        assert!(set.path(crate::states::Target::Auto).is_some(), "Continue and Load find the auto moment");
        assert!(set.filled()[2], "the card's third slot is filled");
        // A game the shelf doesn't have keeps Linux's folder.
        let other = crate::slots::base_with(Some(&resolver), "gba", "Unknown", None);
        assert_eq!(other, crate::slots::base("gba", "Unknown"));
    }

    /// armGBA's Game Boy key follows Settings → Game Boy core as the Mobile view's does (`ui::game_key`): under Gambatte it
    /// shares Gambatte's folder (its in-game save) and the shelf finds its moments where the player wrote them; otherwise
    /// mGBA's (the handheld view keyed it without Gambatte, the Mobile view with it).
    #[test]
    fn armgba_s_game_boy_key_follows_the_setting_in_both_views() {
        assert!(gambatte_key("gambatte", true) && gambatte_key("gambatte", false));
        assert!(gambatte_key("armgba", true) && !gambatte_key("armgba", false));
        assert!(!gambatte_key("mgba", true) && !gambatte_key("melondsds", true));
        let data = TestDir::new("handheld-states-armgba");
        let tetris = Path::new("/storage/1234-ABCD/roms/GB/Tetris.gb");
        for setting in [false, true] {
            let shelf = StateKeys::of(&games(), setting).base(&data, "gb", "Tetris", Some(tetris)).unwrap();
            let key = game_key(tetris, "gb", gambatte_key("armgba", setting)).unwrap();
            let player = crate::frozen_phone::base_for_core(&data, &key, "Tetris.gb", "armgba");
            assert_eq!(crate::frozen_phone::namespace(&shelf, "armgba"), player, "Gambatte setting {setting}");
            // The in-game save: the folder of the core the setting starts.
            let usual = game_key(tetris, "gb", gambatte_key(if setting { "gambatte" } else { "mgba" }, setting)).unwrap();
            assert_eq!(key, usual, "Gambatte setting {setting}");
        }
    }

    /// Game Boy's key follows Settings → Game Boy core, as the player's does: the moments move with it.
    #[test]
    fn game_boy_moments_follow_the_gambatte_choice() {
        let data = TestDir::new("handheld-states-gb");
        let (plain, gambatte) = (StateKeys::of(&games(), false), StateKeys::of(&games(), true));
        assert!(!plain.gambatte() && gambatte.gambatte());
        assert_ne!(plain.base(&data, "gb", "Tetris", None), gambatte.base(&data, "gb", "Tetris", None));
        assert!(plain.base(&data, "gb", "Tetris", None).is_some() && gambatte.base(&data, "gba", "Ace Combat Advance", None) == plain.base(&data, "gba", "Ace Combat Advance", None));
    }

    /// `Tetris.gb` in the Game Boy folder of internal storage and of the card are two games
    /// with two keys in the player. The shelf kept the first one's key for both, so the card's copy showed the other's
    /// moment (and Continue then opened a fresh game). Each file finds its own moments; by name only, a shared name
    /// finds none rather than the wrong one. The keys are the player's as before: nothing on disk moves.
    #[test]
    fn two_files_with_one_name_show_their_own_moments() {
        let data = TestDir::new("handheld-states-same-name");
        let inside = PathBuf::from("/storage/emulated/0/ROMs/gb/Tetris.gb");
        let card = PathBuf::from("/storage/1234-ABCD/roms/GB/Tetris.gb");
        let games = vec![("gb".to_string(), inside.clone()), ("gb".to_string(), card.clone())];
        let keys = StateKeys::of(&games, false);
        let resolver = |system: &str, stem: &str, rom: Option<&Path>| keys.base(&data, system, stem, rom);
        let base_inside = crate::slots::base_with(Some(&resolver), "gb", "Tetris", Some(&inside));
        let base_card = crate::slots::base_with(Some(&resolver), "gb", "Tetris", Some(&card));
        // Where the player writes each one (`frozen_phone::base` with the launch's key).
        let player = |rom: &Path| crate::frozen_phone::base(&data, &game_key(rom, "gb", false).unwrap(), "Tetris.gb");
        assert_eq!(base_inside, player(&inside));
        assert_eq!(base_card, player(&card));
        assert_ne!(base_inside, base_card, "two files, two games");
        // Only the internal copy was played: the card's copy has no Continue.
        std::fs::create_dir_all(base_inside.parent().unwrap()).unwrap();
        std::fs::write(crate::slots::auto_path(&base_inside), b"moment").unwrap();
        let has_auto = |base: &Path| crate::slots::auto_candidates(&crate::slots::auto_path(base), false).iter().any(|f| f.is_file());
        assert!(has_auto(&base_inside));
        assert!(!has_auto(&base_card), "the card's Tetris shows no moment of the other one");
        // Asked by name only, a name two files share answers no folder of either.
        assert_eq!(keys.base(&data, "gb", "Tetris", None), None);
        // The same file listed twice (a rescan) is still one game.
        let twice = StateKeys::of(&[("gb".to_string(), card.clone()), ("gb".to_string(), card.clone())], false);
        assert_eq!(twice.base(&data, "gb", "Tetris", None), Some(player(&card)));
    }

    fn view(json: &str) -> serde_json::Value {
        serde_json::from_str(json).unwrap()
    }

    /// The game shows what the handheld view's Settings say, not what the Mobile view's file holds: language, colours and
    /// text size are the handheld view's, a look it never changed is the start look; the Mobile view's own rows stay.
    #[test]
    fn the_player_gets_the_handheld_view_s_settings_over_the_mobile_view_s() {
        let launcher = r#"{"language":"de","colours":"Cool","text_size":"large","gameboy_gambatte":true,"muted":true,"cozy":false}"#;
        let out: serde_json::Value = serde_json::from_str(&launch_settings(
            launcher,
            &view(r#"{"language":"es","font":"Pixel","animations":"Cozy","boot_screen":true,"mono_audio":true,"headphone_pause_off":true,"game_buttons":"nintendo"}"#),
            Some(GamePicture { values: [("scaling".to_string(), "native".to_string()), ("effect".to_string(), "crt".to_string())].into_iter().collect(), dir: "/data/files/handheld".into(), rom: "/storage/emulated/0/ROMs/gba/Golden Sun.gba".into() }),
            "cheat0_desc = \"x\"",
            true,
        ))
        .unwrap();
        assert_eq!(out["language"], "es", "the handheld view's language");
        assert_eq!(out["font"], "Pixel");
        assert!(out.get("colours").is_none(), "colours the handheld view never changed are the start colours");
        assert!(out.get("text_size").is_none());
        assert_eq!(out["cozy"], true, "Animations: Cozy");
        assert_eq!(out["gameboy_gambatte"], true, "the Mobile view's own rows stay");
        assert_eq!(out["muted"], true);
        // Linux's values and where the view keeps them: the player reads and writes those very files (`game_settings`).
        assert_eq!(out["picture"], serde_json::json!({"scaling": "native", "effect": "crt"}));
        assert_eq!((out["settings_dir"].as_str(), out["settings_rom"].as_str()), (Some("/data/files/handheld"), Some("/storage/emulated/0/ROMs/gba/Golden Sun.gba")));
        assert_eq!(out["boot_screen"], true, "Console boot screen: the player runs it (`boot_screen`)");
        assert_eq!(out["mono_audio"], true, "Settings › Screen & sound › Mono audio: the player mixes to mono (`mono_audio`)");
        assert_eq!(out["headphone_pause_off"], true, "Settings › Screen & sound › Headphone pause: forwarded to player (`headphone_pause_off`)");
        assert_eq!(out["game_buttons"], "nintendo", "Settings › Controls › Buttons › Game buttons: the player's pads follow it");
        assert_eq!(out["cheat_text"], "cheat0_desc = \"x\"");
        assert_eq!(out["frozen_shown"], true, "the shelf showed the case open: no old-TV switch-on in the player");
        // A launcher file nobody wrote yet (a first start in this view) is still a start of the game.
        let bare: serde_json::Value = serde_json::from_str(&launch_settings("", &view("{}"), None, "", false)).unwrap();
        assert_eq!(bare["frozen_shown"], false);
        assert!(bare.get("picture").is_none() && bare.get("settings_dir").is_none());
        assert!(bare.get("boot_screen").is_none(), "Off unless the view switched it on");
        assert!(bare.get("games_rumble").is_none(), "no choice of the view: the player keeps its own file's");
    }

    /// Settings › Screen & sound › Lower screen Off on a dual-screen handheld hides the console deck below the shelf; a DS
    /// game in the player still takes the built-in lower panel for its lower screen (`ds_dual::lower_screen_settings`).
    #[test]
    fn lower_screen_off_in_the_handheld_view_hides_the_deck_but_keeps_the_ds_split() {
        let start = |view_json: &str| -> serde_json::Value { serde_json::from_str(&launch_settings("{}", &view(view_json), None, "", false)).unwrap() };
        assert_eq!(crate::ds_dual::lower_screen_settings(&start("{}")), (true, false));
        assert_eq!(crate::ds_dual::lower_screen_settings(&start(r#"{"second_screen_off":true}"#)), (true, false));
        assert_eq!(crate::ds_dual::lower_screen_settings(&start(r#"{"second_screen_external":true}"#)), (true, true));
        // The Mobile view's file never holds it: a value left there from an older start goes.
        let out: serde_json::Value = serde_json::from_str(&launch_settings(r#"{"second_screen_off":true}"#, &view("{}"), None, "", false)).unwrap();
        assert!(out.get("second_screen_off").is_none());
    }

    /// Settings › Controls › Game rumble Off in the handheld view (29.11.2026): the player read `haptics.json` from the app's
    /// files folder, the view writes it into its own (`files/handheld`), so nothing on Android ever switched every game's rumble
    /// off. No test followed the switch across the two processes. The view's choice goes with the start, and wins.
    #[test]
    fn game_rumble_off_in_the_handheld_view_reaches_the_player() {
        let s = TestDir::new("handheld-rumble");
        let (files, view_dir) = (s.join("files"), s.join("files/handheld"));
        std::fs::create_dir_all(&view_dir).unwrap();
        for (on, file) in [(false, None), (true, None), (false, Some(true)), (true, Some(false))] {
            match file {
                Some(f) => std::fs::write(crate::rumble::haptics_file(&files), format!("{{\"games\": {f}}}")).unwrap(),
                None => { let _ = std::fs::remove_file(crate::rumble::haptics_file(&files)); }
            }
            let out: serde_json::Value = serde_json::from_str(&launch_settings("{}", &view(&format!("{{\"games_rumble\": {on}}}")), None, "", false)).unwrap();
            assert_eq!(out["games_rumble"], on, "handed over as the view has it");
            assert_eq!(crate::rumble::player_games_rumble(&out, &files), on, "the view's {on} wins over the player's file {file:?}");
        }
        // A game from the Mobile view: no choice handed over, the player's own file (no file: on, as before).
        let _ = std::fs::remove_file(crate::rumble::haptics_file(&files));
        assert!(crate::rumble::player_games_rumble(&serde_json::json!({}), &files));
        std::fs::write(crate::rumble::haptics_file(&files), r#"{"games": false}"#).unwrap();
        assert!(!crate::rumble::player_games_rumble(&serde_json::json!({}), &files));
    }

    /// A ROCKNIX card copied to Android has Dreamcast's BIOS in `bios/dc/` (26.11.2026): the handheld view read only the top of
    /// `bios` and handed `dc_boot.bin` under its bare name, which the player's `BiosFiles.java` refuses (it keeps
    /// `dc/dc_boot.bin`), so Dreamcast never had its BIOS. No test followed the list into the Java side's names. Every system:
    /// what is handed over is a name the player takes, in `bios/` and (Dreamcast) `bios/dc/`, any case, exact size only.
    #[test]
    fn a_bios_in_bios_or_rocknix_bios_dc_reaches_the_player_under_a_name_it_takes() {
        let s = TestDir::new("handheld-bios");
        let (card, internal) = (s.join("1234-ABCD/ROMs"), s.join("emulated/0/ROMs"));
        let roots = vec![internal.clone(), card.clone()];
        let none = |system: &str| crate::android_first_start::missing_bios(&[system], |_| !bios_files(system, &roots).is_empty());
        assert!(bios_files("dreamcast", &roots).is_empty(), "no bios folder, nothing handed over");
        assert_eq!(none("dreamcast")[0].line(false), "Dreamcast plays without a BIOS. For better compatibility, put dc_boot.bin and dc_flash.bin in ROMs/bios.", "missing: the hint as before");
        dirs(&card, &["BIOS/DC"]);
        std::fs::write(card.join("BIOS/DC/dc_boot.bin"), vec![0; 2 << 20]).unwrap();
        std::fs::write(card.join("BIOS/DC/dc_flash.bin"), vec![0; 128 << 10]).unwrap();
        std::fs::write(card.join("BIOS/DC/dc_nvmem.bin"), vec![0; 128 << 10]).unwrap();
        let names = |system: &str| bios_files(system, &roots).into_iter().map(|(_, n)| n).collect::<Vec<_>>();
        let mut dc = names("dreamcast");
        dc.sort();
        assert_eq!(dc, ["dc/dc_boot.bin", "dc/dc_flash.bin"], "ROCKNIX's bios/dc, under the player's names");
        assert!(none("dreamcast").is_empty(), "found: no hint");
        assert!(bios_files("dreamcast", &roots).iter().all(|(f, _)| f.parent() == Some(card.join("BIOS/DC").as_path())), "read where it is, not copied");
        // The top of bios too, for every system; a wrong size never wins over a right one.
        dirs(&internal, &["bios"]);
        std::fs::write(internal.join("bios/dc_boot.bin"), b"short").unwrap();
        std::fs::write(internal.join("bios/saturn_bios.bin"), vec![0; 512 << 10]).unwrap();
        std::fs::write(internal.join("bios/SCPH5501.BIN"), vec![0; 512 << 10]).unwrap();
        let boot = bios_files("dreamcast", &roots).into_iter().filter(|(_, n)| n == "dc/dc_boot.bin").map(|(f, _)| f).collect::<Vec<_>>();
        assert_eq!(boot, [card.join("BIOS/DC/dc_boot.bin")], "the short copy is skipped");
        assert_eq!(names("saturn"), ["saturn_bios.bin"]);
        assert_eq!(names("psx"), ["scph5501.bin"], "lower case, as the player keeps it");
        assert!(names("saturn").iter().all(|n| !n.starts_with("dc/")), "only Dreamcast reads bios/dc");
        // PC Engine CD System Cards go with pcenginecd (and legacy CD games in pcengine); FDS gets disksys.rom.
        std::fs::write(internal.join("bios/SYSCARD3.PCE"), vec![0; 256 << 10]).unwrap();
        std::fs::write(internal.join("bios/DISKSYS.ROM"), vec![0; 8 << 10]).unwrap();
        std::fs::write(internal.join("bios/gba_bios.bin"), vec![0; 16384]).unwrap();
        assert_eq!(names("pcenginecd"), ["syscard3.pce"]);
        assert_eq!(names("pcengine"), ["syscard3.pce"]);
        assert_eq!(names("fds"), ["disksys.rom"]);
        assert_eq!(names("gba"), ["gba_bios.bin"]);
        let java = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/android/java/xyz/pocketui/app/BiosFiles.java")).unwrap();
        for name in dc.iter().chain(&names("saturn")).chain(&names("pcenginecd")).chain(&names("fds")).chain(&names("gba")) {
            assert!(java.contains(&format!("case \"{name}\"")), "BiosFiles.java takes {name}");
        }
    }

    /// The downloaded database as Settings › Games › Box art & downloads › Cheats puts it (`cheat_data::android_pack`).
    fn android_db(data: &Path, folders: &[(&str, Vec<(String, Vec<u8>)>)]) {
        let pack = crate::cheat_data::android_pack(data);
        std::fs::create_dir_all(pack.parent().unwrap()).unwrap();
        std::fs::write(pack, crate::cheat_pack::build(folders)).unwrap();
    }

    /// Cheats at a start: the player is handed Linux's Options › Cheats list. The player's own `.cht` beside the game first
    /// ("[Your file]"), then the downloaded database's (a code already in the own file once), the entries it can't apply
    /// counted; in Hardcore nothing.
    #[test]
    fn the_player_gets_the_own_file_first_then_the_downloaded_database() {
        let d = TestDir::new("handheld-cheat-db");
        let (data, roms) = (d.join("data"), d.join("roms"));
        std::fs::create_dir_all(roms.join("gba")).unwrap();
        let rom = roms.join("gba/Metroid Fusion (USA).gba");
        std::fs::write(&rom, b"rom").unwrap();
        android_db(&data, &[("Nintendo - Game Boy Advance", vec![
            ("Metroid Fusion (USA).cht".into(), concat!(
                "cheats = 4\n",
                "cheat0_desc = \"Infinite Health\"\ncheat0_code = \"AAAA-BBBB\"\n",
                "cheat1_desc = \"Max Missiles &amp; &quot;Bombs&quot;\"\ncheat1_code = \"CCCC-DDDD\"\n",
                "cheat2_desc = \"Mine\"\ncheat2_code = \"own-1\"\n",
                "cheat3_desc = \"Memory\"\ncheat3_address = \"1234\"\ncheat3_value = \"9\"\ncheat3_cheat_type = \"1\"\n").into()),
            ("Other Game (USA).cht".into(), b"cheat0_desc = \"x\"\ncheat0_code = \"X\"\n".to_vec()),
        ])]);
        // The database alone.
        let text = launch_cheats(&data, "gba", &rom, false);
        let parsed = crate::cheats::parse_cht_full(&text);
        let descs: Vec<&str> = parsed.cheats.iter().map(|c| c.desc.as_str()).collect();
        assert_eq!(descs, ["Infinite Health", "Max Missiles & \"Bombs\"", "Mine"], "{text}");
        assert_eq!(parsed.unsupported.len(), 1, "the memory entry is counted, as on Linux");
        // A same-name `.cht` beside the game comes first, labelled; its code is not repeated from the database.
        std::fs::write(roms.join("gba/Metroid Fusion (USA).CHT"), "cheat0_desc = \"Mine\"\ncheat0_code = \"OWN-1\"\n").unwrap();
        let text = launch_cheats(&data, "gba", &rom, false);
        let menu = crate::cheats::CheatMenu::from_text("gba", d.join("store.json"), &text).expect("a Cheats page");
        let codes: Vec<String> = crate::cheats::parse_cht(&text).into_iter().map(|c| format!("{}={}", c.desc, c.code)).collect();
        assert_eq!(codes, ["Mine [Your file]=OWN-1", "Infinite Health=AAAA-BBBB", "Max Missiles & \"Bombs\"=CCCC-DDDD"]);
        assert!(menu.codes().is_empty(), "nothing on until the player switches it on");
        assert!(text.len() <= crate::cheats::LAUNCH_MAX && !text.contains("\n\n"), "bounded, no empty lines");
        // Hardcore: no cheats handed over at all.
        assert_eq!(launch_cheats(&data, "gba", &rom, true), "");
        // A game the database doesn't know and without a file of its own: nothing.
        let other = roms.join("gba/Unknown Game (USA).gba");
        std::fs::write(&other, b"rom").unwrap();
        assert_eq!(launch_cheats(&data, "gba", &other, false), "");
        // No database: the own file alone, as before.
        std::fs::remove_file(crate::cheat_data::android_pack(&data)).unwrap();
        assert_eq!(crate::cheats::parse_cht(&launch_cheats(&data, "gba", &rom, false)).len(), 1);
    }

    /// The other places of a player's own file (`cheats::own_dirs`): a `cheats` folder beside the games and RetroArch's
    /// `cheats/<system>/` one folder up; a GB and a SNES game from the database; an own file over 256 KiB is no list.
    #[test]
    fn own_cheat_folders_and_other_systems_reach_the_player() {
        let d = TestDir::new("handheld-cheat-folders");
        let (data, roms) = (d.join("data"), d.join("roms"));
        for sys in ["gb", "snes"] {
            std::fs::create_dir_all(roms.join(sys)).unwrap();
        }
        let (tetris, mario) = (roms.join("gb/Tetris (World).gb"), roms.join("snes/Super Mario World (USA).sfc"));
        std::fs::write(&tetris, b"rom").unwrap();
        std::fs::write(&mario, b"rom").unwrap();
        android_db(&data, &[
            ("Nintendo - Game Boy", vec![("Tetris (World).cht".into(), b"cheat0_desc = \"Level 9\"\ncheat0_code = \"01099FC2\"\n".to_vec())]),
            ("Nintendo - Super Nintendo Entertainment System", vec![("Super Mario World (USA).cht".into(), b"cheat0_desc = \"99 Lives\"\ncheat0_code = \"7E0DBE63\"\n".to_vec())]),
        ]);
        std::fs::create_dir_all(roms.join("gb/cheats")).unwrap();
        std::fs::write(roms.join("gb/cheats/Tetris (World).cht"), "cheat0_desc = \"Mine\"\ncheat0_code = \"GB-OWN\"\n").unwrap();
        std::fs::create_dir_all(roms.join("cheats/snes")).unwrap();
        std::fs::write(roms.join("cheats/snes/Super Mario World (USA).cht"), "cheat0_desc = \"Mine\"\ncheat0_code = \"SNES-OWN\"\n").unwrap();
        let codes = |rom: &Path, sys: &str| crate::cheats::parse_cht(&launch_cheats(&data, sys, rom, false)).into_iter().map(|c| c.code).collect::<Vec<_>>();
        assert_eq!(codes(&tetris, "gb"), ["GB-OWN", "01099FC2"]);
        assert_eq!(codes(&mario, "snes"), ["SNES-OWN", "7E0DBE63"]);
        std::fs::write(roms.join("gb/cheats/Tetris (World).cht"), vec![b'x'; 262_145]).unwrap();
        assert_eq!(codes(&tetris, "gb"), ["01099FC2"], "more than 256 KiB is not a cheat list; the database still is");
    }

    /// A Saturn game: the downloaded database's cheats reach the player's Cheats page.
    #[test]
    fn a_saturn_game_gets_a_cheats_page() {
        let d = TestDir::new("handheld-cheat-saturn");
        let (data, roms) = (d.join("data"), d.join("roms"));
        std::fs::create_dir_all(roms.join("saturn")).unwrap();
        let rom = roms.join("saturn/Nights Into Dreams (USA).chd");
        std::fs::write(&rom, b"rom").unwrap();
        android_db(&data, &[("Sega - Saturn", vec![("Nights Into Dreams (USA).cht".into(), concat!(
            "cheat0_desc = \"Infinite Time\"\ncheat0_code = \"1605C942+270F+1605C944+270F\"\n",
            "cheat1_desc = \"Pick a level\"\ncheat1_code = \"1605C950+00??\"\n").into())])]);
        let text = launch_cheats(&data, "saturn", &rom, false);
        let menu = crate::cheats::CheatMenu::from_text("saturn", d.join("store.json"), &text).expect("a Cheats page");
        assert_eq!(menu.rows().iter().map(|r| r.name.clone()).collect::<Vec<_>>(),
            ["Infinite Time", "All off", "1 cheat uses a format pocket-core can't apply yet"]);
    }

    /// RetroAchievements' tallies: the handheld view and the player used two folders, so the shelf never saw what the player
    /// scored. One folder; what the view had is moved over.
    #[test]
    fn the_tallies_are_one_folder_for_the_view_and_the_player() {
        let d = TestDir::new("handheld-ra");
        let (view_data, player) = (d.join("files/handheld"), d.join("files"));
        std::fs::create_dir_all(view_data.join("achievements")).unwrap();
        std::fs::write(view_data.join("achievements/account.json"), b"{\"username\":\"A\"}").unwrap();
        std::fs::create_dir_all(player.join("achievements")).unwrap();
        std::fs::write(player.join("achievements/tally.json"), b"{}").unwrap();
        share_account(&view_data, &player).unwrap();
        assert_eq!(std::fs::read(player.join("achievements/account.json")).unwrap(), b"{\"username\":\"A\"}", "the view's account is the player's");
        assert!(player.join("achievements/tally.json").is_file(), "the player's own files stay");
        std::fs::write(player.join("achievements/new.json"), b"1").unwrap();
        assert!(view_data.join("achievements/new.json").is_file(), "the same folder from the view's side");
        share_account(&view_data, &player).unwrap();
        assert!(view_data.join("achievements/new.json").is_file(), "again is the same");
        // The player's account wins when both have one: the sign-in made in the Mobile view isn't lost to an older one.
        let e = TestDir::new("handheld-ra-both");
        let (vd, pl) = (e.join("h"), e.join("p"));
        for (dir, name) in [(&vd, "view"), (&pl, "player")] {
            std::fs::create_dir_all(dir.join("achievements")).unwrap();
            std::fs::write(dir.join("achievements/account.json"), name).unwrap();
        }
        share_account(&vd, &pl).unwrap();
        assert_eq!(std::fs::read(vd.join("achievements/account.json")).unwrap(), b"player");
    }

    /// The sign-in and the lookups went through curl, which a handheld may not have; the Mobile view and the player
    /// use Android's HTTPS. The page asks for the platform's way, never for curl by name.
    #[test]
    fn the_achievements_page_reaches_the_server_the_platform_s_way() {
        let page = include_str!("app_achievements.rs");
        assert!(!page.contains("Curl::new"), "curl by name");
        assert!(page.matches("http::system(").count() >= 2, "sign-in and lookup");
    }

    /// Signing in on the handheld view wrote `retroachievements.json` into the view's folder, and the player looked in the
    /// app's: "not signed in, nothing runs" (found on the Odin, 13.11.). The account is one file for both.
    #[test]
    fn the_sign_in_is_one_file_for_the_view_and_the_player() {
        use crate::achievements::account::{path_with, Account};
        let d = TestDir::new("handheld-account");
        let (view_data, player) = (d.join("files/handheld"), d.join("files"));
        assert_eq!(path_with(None, &view_data), view_data.join("retroachievements.json"), "elsewhere: the page's own folder");
        assert_eq!(path_with(Some(&player), &view_data), player.join("retroachievements.json"), "shared: the app's");
        // The page saves with its own folder, the player loads with the app's: the same file.
        let account = Account { username: "qa".into(), token: "t".into(), display_name: String::new(), hardcore: false };
        account.save(&path_with(Some(&player), &view_data).parent().unwrap().to_path_buf()).unwrap();
        assert_eq!(Account::load(&player), Some(account));
    }

    const ACTRAISER: &str = "com.android.externalstorage.documents:primary:ROMs/snes/ActRaiser (USA).sfc";
    const DAY: u64 = 86_400;

    fn es() -> String {
        crate::play_route_cfg::es_systems(&[PathBuf::from("/storage/emulated/0/ROMs")])
    }

    fn launcher(played: &[(&str, u64)], secs: &[(&str, u64)]) -> String {
        let map = |l: &[(&str, u64)]| l.iter().map(|(k, v)| (k.to_string(), serde_json::Value::from(*v))).collect::<serde_json::Map<_, _>>();
        serde_json::json!({"played": map(played), "play_secs": map(secs), "light": true}).to_string()
    }

    fn line(r: &crate::recents::Recents, path: &Path) -> String {
        crate::recents::played_line(r.list.iter().find(|e| e.path == path))
    }

    /// Odin 2 Mini, 13.11.2026: ActRaiser, played in the Mobile view, said "Not played yet" on the handheld view's shelf
    /// although its moment from Mobile continued, and its play time began at 0. The shelf shows Mobile's time, and the card
    /// offers "Playing now? Press Y" as for a game played here; later play on either side adds up, nothing counted twice.
    #[test]
    fn a_game_played_in_the_mobile_view_shows_its_history_in_the_handheld_view() {
        let view = TestDir::new("mobile-history");
        let rom = Path::new("/storage/emulated/0/ROMs/snes/ActRaiser (USA).sfc");
        let two_days_ago = crate::recents::now_secs() - 2 * DAY;
        let mut r = crate::recents::Recents::load(&view);
        assert_eq!(line(&r, rom), "Not played yet");
        let mobile = launcher(&[(ACTRAISER, two_days_ago)], &[(ACTRAISER, 90 * 60)]);
        assert_eq!(take_mobile_history(&mut r, &view, &mobile, &es()), 1);
        r.save();
        let mut r = crate::recents::Recents::load(&view);
        assert_eq!(line(&r, rom), "Last played 2 days ago, 1 h 30 min in total");
        assert_eq!(r.list[0].system, "snes");
        let meta = crate::library_meta::LibraryMeta::load(&view);
        assert_eq!(meta.suggestion(rom, r.list[0].play_secs), Some(crate::library_meta::Status::Playing), "the card: \"Playing now? Press Y\"");
        // The view starts again with the same Mobile file: nothing is counted twice.
        assert_eq!(take_mobile_history(&mut r, &view, &mobile, &es()), 0);
        assert_eq!(line(&r, rom), "Last played 2 days ago, 1 h 30 min in total");
        // 10 min here, then 20 min more in Mobile: both count.
        r.note("snes", "ActRaiser", rom, 10 * 60);
        let mobile = launcher(&[(ACTRAISER, crate::recents::now_secs())], &[(ACTRAISER, 110 * 60)]);
        assert_eq!(take_mobile_history(&mut r, &view, &mobile, &es()), 1);
        assert_eq!(line(&r, rom), "Last played just now, 2 h 00 min in total");
        assert_eq!(r.list.len(), 1, "one game, one entry");
    }

    /// Sealed new games on Android (14.11.): the recent games keep 20, so the 21st game played in the Mobile view would
    /// stand in its film again on this view's shelf. Every game Mobile played is known as played, whatever the list keeps.
    #[test]
    fn every_game_the_mobile_view_played_counts_as_played_beyond_the_recent_twenty() {
        let view = TestDir::new("mobile-played");
        assert!(mobile_played(&view).is_empty(), "no note: none");
        let keys: Vec<String> = (0..25).map(|i| format!("{STORAGE_AUTHORITY}:primary:ROMs/gba/Game {i}.gba")).collect();
        let played: Vec<(&str, u64)> = keys.iter().enumerate().map(|(i, k)| (k.as_str(), 1_700_000_000 + i as u64)).collect();
        let mut r = crate::recents::Recents::load(&view);
        assert_eq!(take_mobile_history(&mut r, &view, &launcher(&played, &[]), &es()), 25);
        assert_eq!(r.list.len(), 20, "the recent games keep 20");
        let known = mobile_played(&view);
        assert_eq!(known.len(), 25);
        assert!(known.contains(Path::new("/storage/emulated/0/ROMs/gba/Game 0.gba")), "the oldest, off the recent list");
        std::fs::write(view.join("mobile-history.json"), "{broken").unwrap();
        let _ = mobile_played(&view);
    }

    /// No Mobile file, a broken one, a game of another app's folder or of another provider, a value that is no number: the
    /// shelf says "Not played yet" for what it can't place, takes what it can, and a newer game played here stays newer.
    #[test]
    fn missing_or_broken_mobile_history_leaves_the_shelf_as_it_is() {
        let view = TestDir::new("mobile-history-missing");
        let rom = Path::new("/storage/emulated/0/ROMs/snes/ActRaiser (USA).sfc");
        let mut r = crate::recents::Recents::load(&view);
        for broken in ["", "{not json", "[]", r#"{"played": 5}"#, r#"{"played": {"x": "y"}}"#] {
            assert_eq!(take_mobile_history(&mut r, &view, broken, &es()), 0, "{broken:?}");
        }
        assert!(r.list.is_empty());
        assert_eq!(line(&r, rom), "Not played yet");
        let now = crate::recents::now_secs();
        let gba = "com.android.externalstorage.documents:1234-ABCD:ROMs/gba/Golden Sun.gba";
        let unknown = [
            "com.android.providers.downloads.documents:document/42",
            "com.android.externalstorage.documents:primary:Download/ActRaiser (USA).sfc",
            "com.android.externalstorage.documents:primary:ROMs/no-such-system/x.bin",
        ];
        let mut played: Vec<(&str, u64)> = unknown.iter().map(|k| (*k, now - DAY)).collect();
        played.push((gba, now - 3 * DAY));
        played.push((ACTRAISER, now - 5 * DAY));
        // ActRaiser was played here yesterday, after its last Mobile start.
        r.note("snes", "ActRaiser", rom, 60);
        r.list[0].last_played = now - DAY;
        // The card's gba folder as es_systems.cfg lists it on the device, where the folder is there.
        let es = es() + "  <system><name>gba</name><fullname>Game Boy Advance</fullname><path>/storage/1234-ABCD/ROMs/gba</path></system>\n";
        assert_eq!(take_mobile_history(&mut r, &view, &launcher(&played, &[(ACTRAISER, 300)]), &es), 2);
        assert_eq!(line(&r, rom), "Last played yesterday, 6 min in total", "the newer time from here stays, the time adds up");
        let golden = Path::new("/storage/1234-ABCD/ROMs/gba/Golden Sun.gba");
        assert_eq!(line(&r, golden), "Last played 3 days ago, under a minute in total", "a start without time: started, no time yet");
        assert_eq!(r.list.iter().map(|e| e.path.as_path()).collect::<Vec<_>>(), [rom, golden], "newest first, nothing else");
    }

    /// `MainEntryGuard` permits only the first `android_main` entry in a process; any duplicate
    /// entry (sequential or concurrent) is rejected cleanly so `winit::EventLoop` is never
    /// constructed twice in the same `:handheld` process.
    #[test]
    fn main_entry_guard_allows_only_first_entry_sequentially_and_concurrently() {
        let guard = MainEntryGuard::new();
        assert!(guard.try_enter(), "first entry claims the process slot");
        assert!(!guard.try_enter(), "second entry in the same process is rejected");
        assert!(!guard.try_enter(), "third entry in the same process is rejected");

        let shared = std::sync::Arc::new(MainEntryGuard::default());
        let threads = 16;
        let barrier = std::sync::Arc::new(std::sync::Barrier::new(threads));
        let wins = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let mut handles = Vec::with_capacity(threads);
        for _ in 0..threads {
            let g = std::sync::Arc::clone(&shared);
            let b = std::sync::Arc::clone(&barrier);
            let w = std::sync::Arc::clone(&wins);
            handles.push(std::thread::spawn(move || {
                b.wait();
                if g.try_enter() {
                    w.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                }
            }));
        }
        for h in handles {
            h.join().unwrap();
        }
        assert_eq!(wins.load(std::sync::atomic::Ordering::SeqCst), 1, "exactly one thread may enter android_main");
    }

    #[test]
    fn secondary_launch_tracker_enforces_launch_id_and_fallback_reset() {
        let t = SecondaryLaunchTracker::new();
        assert!(!t.is_secondary_active());
        assert!(!t.accept_ended(0), "zero launch id is always rejected");
        assert!(!t.accept_ended(1), "foreign launch id is rejected when idle");

        // Secondary launch 1 becomes active.
        t.record_route(true, 1, false);
        assert!(t.is_secondary_active());
        assert_eq!(t.active_launch_id(), 1);
        assert!(t.should_stay_dark_on_resume(true, true), "resume while secondary session active must stay dark");
        assert!(!t.should_stay_dark_on_resume(false, true), "external emulator app does not stay dark under own-player session");
        assert!(!t.should_stay_dark_on_resume(true, false), "no active PLAYING state does not stay dark");

        // Wrong / foreign / zero launch ids must NOT clear active session 1 or allow premature resume.
        assert!(!t.accept_ended(0));
        assert!(!t.accept_ended(99));
        assert!(t.is_secondary_active());
        assert!(t.should_stay_dark_on_resume(true, true));

        // Matching launch id 1 ends session once; duplicate launch id 1 is ignored.
        assert!(t.accept_ended(1));
        assert!(!t.is_secondary_active());
        assert!(!t.should_stay_dark_on_resume(true, true), "confirmed end lets shelf resume cleanly");
        assert!(!t.accept_ended(1), "duplicate end for launch 1 is ignored");

        // New launch 2 starts; a late/stale end for launch 1 must NOT end launch 2!
        t.record_route(true, 2, false);
        assert!(!t.accept_ended(1), "stale launch 1 must not terminate active launch 2");
        assert!(t.is_secondary_active());
        assert_eq!(t.active_launch_id(), 2);

        // Display fallback to top screen (`secondary == false`) clears secondary state cleanly.
        t.record_route(false, 0, false);
        assert!(!t.is_secondary_active());
        assert_eq!(t.active_launch_id(), 0);
        assert!(!t.accept_ended(2));

        // Failed secondary route never leaves secondary active.
        t.record_route(true, 3, true);
        assert!(!t.is_secondary_active());
    }
}
