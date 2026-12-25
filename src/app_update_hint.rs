//! Part of the pocket-ui binary: the App's side of `pocket_ui::update_hint`.
//!
//! A newer pocket-ui is said once on the shelf ("pocket-ui 0.3.0 is ready", A for Settings → System → Updates, B to
//! close). The look is a request for the signed list on a thread of its own, started `FIRST_LOOK` after the start and
//! only with Wi-Fi up; with Wi-Fi off there is no timer at all, the turn of the loop that a change of Wi-Fi brings
//! asks again. During a game nothing happens either, and the notice waits until the shelf is free, so it is never over

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

use pocket_ui::gfx::Canvas;
use pocket_ui::notice::{more, Notice};
use pocket_ui::palette::pal;
use pocket_ui::update::{self, Manifest};
use pocket_ui::update_hint::{self, State};

use super::{App, UpdateEvent, UserEvent};

/// The schedule and its worker are one state. A stopped Kids Mode schedule intentionally retains its candidate,
/// matching the old behavior; toggling automatic checks is what schedules again.
enum HintPhase {
    Stopped { reason: StopReason, pending: Option<String> },
    Waiting { at: Instant, pending: Option<String> },
    Checking { generation: u64, resume: Option<Instant> },
}

#[derive(Clone, Copy)]
enum StopReason { Off, Kids, Development, Mock }

impl HintPhase {
    /// Keep the worker/schedule phase visible even when policy suppresses its eventual notice.
    fn status(&self, off: bool, kids: bool) -> (&'static str, Option<&'static str>) {
        let phase = match self { Self::Stopped { .. } => "stopped", Self::Waiting { .. } => "waiting", Self::Checking { .. } => "checking" };
        let reason = if off { Some("off") } else if kids { Some("kids") } else {
            match self {
                Self::Checking { .. } => Some("request"),
                Self::Waiting { .. } => None,
                Self::Stopped { reason, .. } => Some(match reason {
                    StopReason::Off => "off", StopReason::Kids => "stopped-after-kids", StopReason::Development => "development",
                    StopReason::Mock => "mock",
                }),
            }
        };
        (phase, reason)
    }
    fn when(&self) -> Option<Instant> { match self { Self::Stopped { .. } => None, Self::Waiting { at, .. } => Some(*at), Self::Checking { resume, .. } => *resume } }
    fn checking(&self) -> bool { matches!(self, Self::Checking { .. }) }
    fn pending(&self) -> Option<&str> { match self { Self::Stopped { pending, .. } | Self::Waiting { pending, .. } => pending.as_deref(), Self::Checking { .. } => None } }
    fn reschedule(&mut self, due: Option<Instant>, reason: StopReason) {
        *self = match *self {
            Self::Checking { generation, .. } => Self::Checking { generation, resume: due },
            _ => match due {
                Some(at) => Self::Waiting { at, pending: None },
                None => Self::Stopped { reason, pending: None },
            },
        };
    }
    /// Exits `Checking` when the worker for `finished_gen` returns after being superseded (for example by a channel
    /// change or turning automatic checks Off), so the schedule never stays stuck in `Checking`.
    /// Even older out-of-order workers leave a newer in-flight `Checking` worker untouched.
    fn finish_stale(&mut self, finished_gen: u64, due: Option<Instant>, reason: StopReason) {
        if let Self::Checking { generation, resume } = *self {
            if generation == finished_gen {
                *self = match due {
                    Some(fallback) => Self::Waiting { at: resume.unwrap_or(fallback), pending: None },
                    None => Self::Stopped { reason, pending: None },
                };
            }
        }
    }
}

/// Android's handheld view (android/handheld): the APK looks at Android's own signed list through the app's Wi-Fi-only
/// reader and hands the offered APK to Android's installer, from the notice (A) and from Settings › System › Updates.
pub(crate) const ANDROID_APK: bool = cfg!(all(target_os = "android", feature = "handheld"));
/// How often the card reads Android's installer while it works.
const INSTALL_POLL: Duration = Duration::from_millis(400);

/// Where the hint's memory lies. In Android's handheld view the app's folder, one above the view's own: the Mobile view
/// keeps the same file, so its Updates → "Check automatically" Off stops this look too.
pub(crate) fn state_dir(data: &Path) -> PathBuf {
    if ANDROID_APK { data.parent().unwrap_or(data).to_path_buf() } else { data.to_path_buf() }
}

/// What the App keeps of the hint.
pub(crate) struct UpdateHintUi {
    phase: HintPhase,
    pub(crate) state: State,
    failures: u32,
    /// Android's installer was started from the card (A): its progress is read and shown until it ends.
    installing: bool,
    /// The version of the notice that is up: written down as said only when the player closes it (`update_hint_closed`).
    shown: Option<String>,
    /// When the last look came back, by the wall clock (it counts the time a handheld sleeps; `Instant` does not).
    looked_at: Option<SystemTime>,
    /// Live consent flag shared with any dispatched anonymous usage ping thread; flipped immediately on toggle.
    usage_allowed: Arc<AtomicBool>,
    /// Incremented on every Stable <-> Beta switch so stale in-flight looks (even after a quick round-trip
    /// Stable -> Beta -> Stable) never trigger a shelf notice or leave the phase stuck in `Checking`.
    generation: u64,
}

fn ineligible(state: &State) -> StopReason {
    if state.off { StopReason::Off }
    else if std::env::var_os("POCKETUI_MOCK").is_some() { StopReason::Mock }
    else { StopReason::Development }
}

impl UpdateHintUi {
    pub(crate) fn schedule_code(&self) -> &'static str { self.phase.status(false, false).0 }

    pub(crate) fn new(state: State, now: Instant) -> UpdateHintUi {
        let looks = update_hint::looks_in(update::release_build(), ANDROID_APK, &state);
        let silent = !looks || std::env::var_os("POCKETUI_MOCK").is_some();
        let found = std::env::var_os("POCKETUI_MOCK").and_then(|_| std::env::var("POCKETUI_UPDATE_HINT").ok()).filter(|v| !v.is_empty());
        let usage_allowed = Arc::new(AtomicBool::new(!state.usage_off));
        if let Some(version) = found.filter(|_| !state.off) {
            let pending = update::newer(&version, update::shown_version()).then_some(version).filter(|v| state.said.as_deref() != Some(v));
            return UpdateHintUi { phase: HintPhase::Waiting { at: now, pending }, state, failures: 0, installing: false, shown: None, looked_at: None, usage_allowed, generation: 0 };
        }
        let phase = if silent { HintPhase::Stopped { reason: ineligible(&state), pending: None } }
            else { HintPhase::Waiting { at: now + update_hint::first_look(ANDROID_APK), pending: None } };
        UpdateHintUi { phase, state, failures: 0, installing: false, shown: None, looked_at: None, usage_allowed, generation: 0 }
    }

    fn begin_look(&mut self, due: Instant) -> u64 {
        let generation = self.generation;
        self.phase = HintPhase::Checking { generation, resume: Some(due) };
        generation
    }

    fn channel_changed(&mut self, now: Instant, may_look: bool) {
        self.generation = self.generation.wrapping_add(1);
        self.failures = 0;
        let due = (!self.state.off && may_look).then_some(now + update_hint::AGAIN);
        let reason = ineligible(&self.state);
        self.phase.reschedule(due, reason);
    }

    fn finish_look(
        &mut self,
        look_gen: u64,
        look_channel: update::UpdateChannel,
        current_channel: update::UpdateChannel,
        result: Result<Manifest, String>,
        current_version: &str,
        now: Instant,
        may_look: bool,
    ) -> Option<Manifest> {
        // Switched Off while the request was out: its answer is not used, and nothing more is asked.
        if self.state.off {
            self.phase.finish_stale(look_gen, None, StopReason::Off);
            return None;
        }
        // Switched Stable <-> Beta (including a quick round-trip Stable -> Beta -> Stable) while this background
        // look was in flight: drop the stale response and always leave Checking cleanly.
        if look_gen != self.generation || look_channel != current_channel {
            let due = may_look.then_some(now + update_hint::AGAIN);
            let reason = ineligible(&self.state);
            self.phase.finish_stale(look_gen, due, reason);
            return None;
        }
        self.looked_at = Some(SystemTime::now());
        match result {
            Ok(manifest) => {
                let pending = update_hint::due(&manifest, current_version, &self.state);
                self.failures = 0;
                let at = if pending.is_some() { now } else { now + update_hint::EVERY };
                self.phase = HintPhase::Waiting { at, pending };
                Some(manifest)
            }
            Err(why) => {
                println!("update hint: {why}");
                self.failures += 1;
                let pending = self.phase.pending().map(String::from);
                self.phase = HintPhase::Waiting { at: now + update_hint::retry_after(self.failures), pending };
                None
            }
        }
    }
}

#[cfg(test)]
mod characterisation {
    use super::*;

    /// The look leaves the shelf's jobs running (ScreenScraper's run, covers, Identify): it takes no card pause, neither
    /// when it starts nor on its thread. Counted per thread, so the other tests' pauses beside it don't count.
    #[test]
    fn the_shelf_look_keeps_background_jobs_running() {
        use pocket_ui::background_io::pauses_taken_here;
        let before = pauses_taken_here();
        let (tx, rx) = std::sync::mpsc::channel();
        let fake = |_: &str| -> Result<Manifest, String> { Ok(Manifest { format: 1, ..Default::default() }) };
        look("https://example.invalid/manifest.json".into(), move |url| (pauses_taken_here(), fake(url)), move |(taken, result)| {
            let _ = tx.send((taken, pauses_taken_here(), result.is_ok()));
        });
        let (in_fetch, after_fetch, ok) = rx.recv_timeout(Duration::from_secs(10)).expect("the look answers");
        assert!(ok);
        assert_eq!((in_fetch, after_fetch), (0, 0), "the look's thread took the card from the shelf's jobs");
        assert_eq!(pauses_taken_here(), before, "starting the look took the card from the shelf's jobs");
    }

    #[test]
    fn suppression_never_hides_a_request_that_is_still_in_flight() {
        let now = Instant::now();
        let phase = HintPhase::Checking { generation: 0, resume: None };
        assert_eq!(phase.status(true, false), ("checking", Some("off")));
        assert_eq!(phase.status(false, false), ("checking", Some("request")));
        let phase = HintPhase::Waiting { at: now, pending: Some("99.0.0".into()) };
        assert_eq!(phase.status(false, true), ("waiting", Some("kids")), "the due tick has not stopped the schedule yet");
        let phase = HintPhase::Stopped { reason: StopReason::Kids, pending: Some("99.0.0".into()) };
        assert_eq!(phase.status(false, true), ("stopped", Some("kids")));
        assert_eq!(phase.status(false, false), ("stopped", Some("stopped-after-kids")));
    }

    #[test]
    fn changing_the_schedule_during_a_request_keeps_one_worker_in_flight() {
        let now = Instant::now();
        let mut phase = HintPhase::Checking { generation: 0, resume: Some(now) };
        phase.reschedule(None, StopReason::Off);
        assert!(phase.checking() && phase.when().is_none());
        phase.reschedule(Some(now + update_hint::AGAIN), StopReason::Development);
        assert!(phase.checking(), "On does not create another request while the old one is out");
        assert_eq!(phase.when(), Some(now + update_hint::AGAIN));
    }

    #[test]
    fn a_kids_stop_retains_its_candidate_until_the_switch_reschedules() {
        let now = Instant::now();
        let mut phase = HintPhase::Stopped { reason: StopReason::Kids, pending: Some("99.0.0".into()) };
        assert!(phase.when().is_none() && !phase.checking());
        assert_eq!(phase.pending(), Some("99.0.0"));
        phase.reschedule(Some(now), StopReason::Development);
        assert_eq!(phase.when(), Some(now));
        assert!(phase.pending().is_none());
    }

    #[test]
    fn an_off_notice_keeps_its_consumed_version_without_scheduling_or_pending_work() {
        let hint = UpdateHintUi::new(State { said: Some("99.0.0".into()), off: true, ..State::default() }, Instant::now());
        assert_eq!(hint.state.said.as_deref(), Some("99.0.0"));
        assert!(hint.state.off);
        assert!(hint.phase.when().is_none() && hint.phase.pending().is_none() && !hint.phase.checking());
        assert_eq!(hint.failures, 0);
    }

    fn manifest_with(version: &str) -> Manifest {
        Manifest {
            format: 1,
            app: Some(update::Release {
                version: version.into(),
                url: format!("pocket-ui-{version}.tar.gz"),
                preferred_sources: Vec::new(),
                mirrors: Vec::new(),
                sha256: "a".repeat(64),
                size: 123,
                notes: String::new(),
            }),
            ..Default::default()
        }
    }

    #[test]
    fn channel_switch_late_response_never_sticks_in_checking_or_triggers_stale_notice() {
        use update::UpdateChannel::{Beta, Stable};

        let t0 = Instant::now();
        let mut hint = UpdateHintUi::new(State::default(), t0);

        // 1. Single switch Stable -> Beta while a Stable look is in flight.
        let gen0 = hint.begin_look(t0);
        assert!(hint.phase.checking());
        let t1 = t0 + Duration::from_secs(2);
        hint.channel_changed(t1, true);
        assert!(hint.phase.checking(), "still waits for the single in-flight worker before spawning another");
        let t2 = t1 + Duration::from_secs(3);
        let accepted = hint.finish_look(gen0, Stable, Beta, Ok(manifest_with("99.0.0")), "0.11.1", t2, true);
        assert!(accepted.is_none(), "old Stable response must be dropped after switching to Beta");
        assert!(!hint.phase.checking(), "late old-channel response must leave Checking cleanly");
        assert_eq!(hint.schedule_code(), "waiting");
        assert!(hint.phase.pending().is_none(), "dropped response must not queue a shelf notice");
        assert_eq!(hint.phase.when(), Some(t1 + update_hint::AGAIN));

        // 2. Rapid double toggle Stable -> Beta -> Stable while a Stable look is in flight:
        //    the returning response matches current_channel (Stable == Stable) yet has an older generation.
        let gen1 = hint.begin_look(t2);
        assert!(hint.phase.checking());
        let t3 = t2 + Duration::from_secs(1);
        hint.channel_changed(t3, true); // Stable -> Beta
        let t4 = t3 + Duration::from_secs(1);
        hint.channel_changed(t4, true); // Beta -> Stable
        let t5 = t4 + Duration::from_secs(1);
        let accepted = hint.finish_look(gen1, Stable, Stable, Ok(manifest_with("99.0.0-beta.1")), "0.11.1", t5, true);
        assert!(accepted.is_none(), "round-trip Stable -> Beta -> Stable must drop the pre-toggle response");
        assert!(!hint.phase.checking(), "round-trip stale response must still leave Checking cleanly");
        assert_eq!(hint.schedule_code(), "waiting");
        assert!(hint.phase.pending().is_none(), "round-trip stale response must never set a pending notice");

        // 3. A stale error from an old channel neither sticks in Checking nor causes 1 h backoff on the new channel.
        let gen2 = hint.begin_look(t5);
        hint.channel_changed(t5 + Duration::from_secs(1), true);
        let accepted = hint.finish_look(gen2, Stable, Beta, Err("404".into()), "0.11.1", t5 + Duration::from_secs(2), true);
        assert!(accepted.is_none());
        assert!(!hint.phase.checking());
        assert_eq!(hint.failures, 0, "old-channel failure must not put the new channel into backoff");

        // 4. An ineligible build (may_look = false) settles into Stopped, never stuck in Checking.
        let gen3 = hint.begin_look(t5 + Duration::from_secs(3));
        hint.channel_changed(t5 + Duration::from_secs(4), false);
        let accepted = hint.finish_look(gen3, Beta, Stable, Ok(manifest_with("99.0.0")), "0.11.1", t5 + Duration::from_secs(5), false);
        assert!(accepted.is_none());
        assert!(!hint.phase.checking());
        assert_eq!(hint.schedule_code(), "stopped");

        // 5. Out-of-order response from an even older generation never disturbs a newer active Checking worker,
        //    and the fresh response for the active generation succeeds normally.
        let gen4 = hint.begin_look(t5 + Duration::from_secs(6));
        assert!(hint.phase.checking());
        assert!(hint.finish_look(gen0, Stable, Stable, Ok(manifest_with("99.0.0")), "0.11.1", t5 + Duration::from_secs(7), true).is_none());
        assert!(hint.phase.checking(), "out-of-order older worker must not clear the active Checking phase");
        let fresh = hint.finish_look(gen4, Stable, Stable, Ok(manifest_with("99.0.0")), "0.11.1", t5 + Duration::from_secs(8), true);
        assert!(fresh.is_some(), "matching generation & channel must be accepted");
        assert!(!hint.phase.checking());
        assert_eq!(hint.phase.pending(), Some("99.0.0"));
    }
}

/// Under `POCKETUI_MOCK` with `POCKETUI_UPDATE_HINT=<version>`: a list naming that pocket-ui, so the journeys reach "Install
/// pocket-ui <version>", its notes and the question after it without a network.
pub(crate) fn mock_manifest() -> Option<Manifest> {
    let version = std::env::var_os("POCKETUI_MOCK").and_then(|_| std::env::var("POCKETUI_UPDATE_HINT").ok()).filter(|v| !v.is_empty())?;
    let app = update::Release { version, url: "mock.tar.gz".into(), preferred_sources: Vec::new(), mirrors: Vec::new(), sha256: String::new(), size: 1, notes: "Mock notes: what is new in this version.".into() };
    Some(Manifest { format: 1, app: Some(app), ..Default::default() })
}

impl App {
    /// Called every turn of the loop; the time the next look is due, if a timer is needed for it.
    pub(crate) fn update_hint_tick(&mut self, now: Instant) -> Option<Instant> {
        if self.update_hint.installing {
            return self.android_install_tick(now);
        }
        let due = self.update_hint.phase.when()?;
        if self.running.is_some() || self.update_hint.phase.checking() {
            return None;
        }
        if now < due {
            return Some(due);
        }
        // A page of Updates that is busy with its own download or look is left alone.
        let facts = update_hint::Facts {
            auto: !self.update_hint.state.off,
            game: self.running.is_some(),
            kids: self.kids_live(),
            busy: self.update_hint.phase.checking() || self.updates.is_busy(),
            wifi: hint_wifi(),
            // Android's look is a read on a thread of Android's: buttons pressed meanwhile don't put it off (17.11.2026).
            idle: ANDROID_APK || now.duration_since(self.last_input) >= update_hint::IDLE_FOR,
            shelf_free: self.shelf_notice_free(),
            pending: self.update_hint.phase.pending().is_some(),
            // Android's view behind Home or a dark screen has no window (`android_suspended`); on Linux the shelf is always in
            // front (the journeys' driver paints without a window).
            on_screen: !ANDROID_APK || self.window.is_some(),
        };
        match update_hint::step(facts) {
            update_hint::Step::Stop => {
                let pending = self.update_hint.phase.pending().map(String::from);
                let reason = if self.update_hint.state.off { StopReason::Off } else { StopReason::Kids };
                self.update_hint.phase = HintPhase::Stopped { reason, pending };
                None
            }
            // No Wi-Fi: no timer; its change wakes the loop (`status_corner`), and this asks again.
            update_hint::Step::Pause => None,
            update_hint::Step::Retry => {
                let pending = self.update_hint.phase.pending().map(String::from);
                self.update_hint.phase = HintPhase::Waiting { at: now + update_hint::AGAIN, pending };
                self.update_hint.phase.when()
            }
            update_hint::Step::Say => {
                if let Some(version) = self.update_hint.phase.pending().map(String::from) {
                    if let Some(v) = version.strip_prefix("BaseOS ") {
                        if !self.updates.system_available().is_some_and(|o| o.version() == v) {
                            self.update_hint.phase = HintPhase::Waiting { at: now + update_hint::EVERY, pending: None };
                            return self.update_hint.phase.when();
                        }
                    }
                    self.say_update_ready(&version, now);
                }
                self.update_hint.phase.when()
            }
            update_hint::Step::Look => {
                let generation = self.update_hint.begin_look(due);
                let (url, channel, proxy, job_at_start) = (self.hint_url(), self.update_channel, self.proxy.clone(), self.updates.next_job);
                look(
                    url,
                    move |stable_url| {
                        pocket_ui::update_channel::fetch_channel(
                            channel,
                            stable_url,
                            pocket_ui::update_channel::beta_url_for(stable_url),
                            fetch,
                        )
                    },
                    move |fetched| {
                        let (result, source_url) = match fetched {
                            Ok((manifest, source)) => (Ok(manifest), Some(source)),
                            Err(e) => (Err(e), None),
                        };
                        let hakux_repair = result.as_ref().is_ok_and(crate::check_hakux_repair);
                        let _ = proxy.send_event(UserEvent::Update(UpdateEvent::Looked { job_at_start, generation, channel, result, source_url, hakux_repair }));
                    },
                );
                None
            }
        }
    }

    /// The list came back: remember it for the Updates page, and find out whether a version is new to the player.
    pub(crate) fn update_hint_looked(
        &mut self,
        generation: u64,
        channel: update::UpdateChannel,
        result: Result<Manifest, String>,
        source_url: Option<String>,
        hakux_repair: bool,
        now: Instant,
        job_at_start: u64,
    ) {
        let may_look = self.update_hint_may_look();
        if let Some(manifest) = self.update_hint.finish_look(
            generation,
            channel,
            self.update_channel,
            result,
            update::shown_version(),
            now,
            may_look,
        ) {
            let source = source_url.unwrap_or_else(|| self.hint_url());
            // The Updates page opened later shows what was just read; it never replaces a look it is making itself.
            // A foreground job that started meanwhile takes priority, even if it already finished.
            // An update offered from the card stays what the page offers (`app_card_update`).
            let app_waiting = pocket_ui::update_page::available(Some(&manifest), update::shown_version(), self.updates.release_build()).is_some();
            if self.updates.system_question && self.updates.confirming() && app_waiting {
                self.updates.set_confirmation(false);
                self.updates.sel = 0;
            }
            if !self.updates.is_busy() && !self.updates.confirming() && self.updates.card.is_none() && self.updates.next_job == job_at_start {
                self.updates.remember_manifest(manifest, Some(source.clone()), SystemTime::now(), hakux_repair);
            }
            self.maybe_dispatch_usage_ping(&source);
        }
    }

    /// The notice itself. It counts as said once the player closes it (`update_hint_closed`): one Android ended with the
    /// process before anyone saw it is said again at the next start (17.11.2026).
    pub(crate) fn say_update_ready(&mut self, version: &str, now: Instant) {
        self.notice = Some(Notice::update_ready(version));
        self.update_hint.shown = Some(version.to_string());
        self.update_hint.phase = HintPhase::Waiting { at: now + update_hint::EVERY, pending: None };
        self.request_redraw();
    }

    /// The player closed the "is ready" notice (A, B or a tap): the memory that it was said, so a restart does not bring it
    /// back. The next version is a new notice.
    pub(crate) fn update_hint_closed(&mut self) {
        if let Some(version) = self.update_hint.shown.take() {
            self.update_hint.state.remember(version.clone());
            update_hint::save_field_soon(&state_dir(&self.data_dir), move |s| s.remember(version));
        }
    }

    /// Android's handheld view back in front (`android_resumed`): a look soon when the last one is an hour old by the wall
    /// clock or there was none yet; a version found while the view was away is said now (the tick runs next).
    #[cfg_attr(not(all(target_os = "android", feature = "handheld")), allow(dead_code))]
    pub(crate) fn update_hint_front(&mut self, now: Instant) {
        self.sync_shared_update_state();
        let since = self.update_hint.looked_at.and_then(|t| SystemTime::now().duration_since(t).ok());
        if !update_hint::look_on_front(self.update_hint.looked_at.is_some(), since) {
            return;
        }
        let soon = now + update_hint::ANDROID_FIRST_LOOK;
        if let HintPhase::Waiting { at, .. } = &mut self.update_hint.phase {
            if *at > soon {
                *at = soon;
                self.update_hint.failures = 0;
            }
        }
    }

    /// A read-only explanation of the existing schedule; never schedules, saves or consumes a notice.
    pub(crate) fn update_notice_status(&self, now: Instant) -> (&'static str, &'static str, Option<&str>) {
        let hint = &self.update_hint;
        let version = hint.phase.pending().or(hint.state.said.as_deref());
        let shown = self.notice.as_ref().is_some_and(Notice::opens_updates)
            && self.where_now().covers.contains(&super::app_where::Cover::Notice);
        if shown { return ("shown", "none", version); }
        let (phase, policy) = hint.phase.status(hint.state.off, self.kids_live());
        if let Some(reason) = policy { return (phase, reason, version); }
        if hint.phase.pending().is_none() && hint.state.said.as_deref().is_some_and(|said|
            self.updates.manifest.as_ref().and_then(|m| m.app.as_ref()).is_none_or(|app| !update::newer(&app.version, said))) {
            return (phase, "already-said", version);
        }
        let reason = if self.running.is_some() { "game" }
            else if self.updates.is_busy() { "job" }
            else if hint.phase.when().is_some_and(|at| now < at) { if hint.failures > 0 { "backoff" } else { "scheduled" } }
            else if hint.phase.pending().is_some() { if self.shelf_notice_free() { "ready" } else { "shelf-covered" } }
            else if !pocket_ui::status_corner::status().wifi { "wifi-off" }
            else if now.duration_since(self.last_input) < update_hint::IDLE_FOR { "input" }
            else { "ready" };
        (phase, reason, version)
    }

    /// Settings → System → Updates → "Check automatically": On looks soon (Wi-Fi and idle permitting), Off drops the
    /// look, anything it found and a request's answer that is still on its way.
    pub(crate) fn set_update_auto(&mut self, on: bool, now: Instant) {
        self.update_hint.state.set_auto(on);
        update_hint::save_field_soon(&state_dir(&self.data_dir), move |s| s.set_auto(on));
        self.update_hint.failures = 0;
        let due = on.then_some(now + update_hint::AGAIN).filter(|_| self.update_hint_may_look());
        let reason = ineligible(&self.update_hint.state);
        self.update_hint.phase.reschedule(due, reason);
    }

    /// Drops any pending shelf notice from the previous channel when the player toggles Stable <-> Beta.
    pub(crate) fn update_hint_channel_changed(&mut self, now: Instant) {
        let may_look = self.update_hint_may_look();
        self.update_hint.channel_changed(now, may_look);
    }

    /// Whether this build and device ever look (not a development build or a mock run).
    fn update_hint_may_look(&self) -> bool {
        update_hint::looks_in(update::release_build(), ANDROID_APK, &update_hint::State::default()) && std::env::var_os("POCKETUI_MOCK").is_none()
    }

    /// A newer pocket-ui is known (from the quiet look or the page): the dot on Settings → System and its Updates row.
    pub(crate) fn update_dot(&self) -> bool {
        self.updates.app_available().is_some() || self.updates.system_available().is_some()
    }

    /// The dot, `after` the end of a name that ends at `x`, centred on `mid`.
    pub(crate) fn paint_update_dot(c: &mut Canvas, x: i32, mid: i32, font: u32) {
        let d = (pocket_ui::type_scale::px(font) as i32 * 2 / 5).max(10);
        c.round_rect(x + d, mid - d / 2, d, d, d / 2, pal().amber);
    }

    /// Whether the switch is On.
    pub(crate) fn update_auto(&self) -> bool {
        !self.update_hint.state.off
    }

    /// Settings → System → Updates → "Send anonymous device type and version": On by default; Off stops any usage request.
    /// Flips live consent immediately and queues an ordered, locked write off the UI thread (flushed on view switch & exit).
    pub(crate) fn set_update_usage(&mut self, on: bool) {
        self.update_hint.state.set_usage(on);
        self.update_hint.usage_allowed.store(on, Ordering::Release);
        update_hint::save_field_soon(&state_dir(&self.data_dir), move |s| s.set_usage(on));
    }

    /// Whether the anonymous device-type and version switch is On.
    pub(crate) fn update_usage(&self) -> bool {
        !self.update_hint.state.usage_off
    }

    /// Reloads shared `update-hint.json` on Android so toggles made in the Mobile view are reflected immediately.
    pub(crate) fn sync_shared_update_state(&mut self) {
        if ANDROID_APK {
            let loaded = State::load(&state_dir(&self.data_dir));
            self.update_hint.usage_allowed.store(!loaded.usage_off, Ordering::Release);
            self.update_hint.state = loaded;
        }
    }

    /// After a successful manifest fetch, checks live consent and platform eligibility and dispatches a detached,
    /// durably-reserved, at-most-once-a-day anonymous usage check without delaying the Updates UI.
    pub(crate) fn maybe_dispatch_usage_ping(&self, channel_url: &str) {
        let release = if ANDROID_APK { pocket_ui::update_channel::android_is_release_apk() } else { update::release_build() };
        let built = update_hint::built_unix();
        let now_unix = update_hint::unix_now();
        let mock = std::env::var_os("POCKETUI_MOCK").is_some();
        let has_override = !ANDROID_APK && (
            self.update_url.is_some()
                || std::env::var_os("POCKETUI_UPDATE_URL").is_some()
                || std::env::var_os("POCKETUI_DARKOS_UPDATE_URL").is_some()
                || std::env::var_os("POCKETUI_BASEOS_UPDATE_URL").is_some()
        );
        let target = update_hint::current_usage_target();
        let Some(ping_url) = update_hint::usage_request(
            channel_url,
            update_hint::current_expected_public_channel(),
            has_override,
            release,
            mock,
            update::shown_version(),
            &target,
            &self.update_hint.state,
            now_unix,
            built,
        ) else {
            return;
        };
        update_hint::dispatch_usage_ping(
            state_dir(&self.data_dir),
            Arc::clone(&self.update_hint.usage_allowed),
            ping_url,
            built,
            send_usage_ping,
        );
    }

    /// A on the notice: gone, and the Updates page is up (B from there goes back through Settings to the shelf). Android's
    /// handheld view never comes here: its card leaves A to the shelf (`close_notice_pad`, walk 03.12.2026).
    pub(crate) fn open_updates_from_notice(&mut self) {
        self.settings_page = Some(self.open_updates());
    }

    /// The signed list this build reads: Android's own (the Mobile view's) in the handheld view, else the Updates page's.
    pub(crate) fn hint_url(&self) -> String {
        #[cfg(all(target_os = "android", feature = "handheld"))]
        return super::app_android::update_channel();
        #[cfg(not(all(target_os = "android", feature = "handheld")))]
        self.manifest_url()
    }

    /// Android: the APK the list offers goes to `UpdateInstaller.start` (it downloads over Wi-Fi only, checks size, SHA-256,
    /// version and signing key, and Android asks before it installs). The card then shows its progress.
    pub(crate) fn android_install(&mut self, now: Instant) {
        let url = self.updates.manifest_url.clone().unwrap_or_else(|| self.hint_url());
        let Some(app) = self.updates.manifest.as_ref().and_then(|m| m.app.as_ref()) else {
            self.notice = Some(Notice::new("Couldn't reach the update server. Check Wi-Fi.").more(more::UPDATES));
            self.request_redraw();
            return;
        };
        let request = serde_json::json!({ "urls": app.download_urls(&url), "version": app.version, "sha256": app.sha256, "size": app.size });
        #[cfg(all(target_os = "android", feature = "handheld"))]
        super::app_android::update_start(&request.to_string());
        #[cfg(not(all(target_os = "android", feature = "handheld")))]
        let _ = request;
        self.update_hint.installing = true;
        self.notice = Some(Notice::update_progress("Connecting to the download server…", true));
        self.notice_painted = false;
        let _ = self.android_install_tick(now);
        self.request_redraw();
    }

    /// While Android's installer works: its state on the card. It ends with Android's own confirmation (which closes
    /// pocket-ui), or with a reason on a card A or B closes.
    fn android_install_tick(&mut self, now: Instant) -> Option<Instant> {
        #[cfg(all(target_os = "android", feature = "handheld"))]
        let status = super::app_android::update_status();
        #[cfg(not(all(target_os = "android", feature = "handheld")))]
        let status = (String::new(), 0, 0, String::new(), false);
        let (phase, bytes, total, message, cancellable) = status;
        match update_hint::android_progress(&phase, bytes, total, &message, cancellable) {
            Some((line, cancels)) => {
                let over = matches!(phase.as_str(), "failed" | "cancelled");
                let card = if over { Notice::new(line).more(more::UPDATES) } else { Notice::update_progress(line, cancels) };
                if self.notice.as_ref().map(|n| (n.text(), n.cancels_update())) != Some((card.text(), card.cancels_update())) {
                    self.notice = Some(card);
                    self.notice_painted = false;
                    self.request_redraw();
                }
                if over { self.update_hint.installing = false; None } else { Some(now + INSTALL_POLL) }
            }
            // Not started yet ("idle" right after the call) keeps asking a moment; "done" is Android's.
            None if phase == "done" => { self.update_hint.installing = false; None }
            None => Some(now + INSTALL_POLL),
        }
    }

    /// B on the card while Android's installer works: stop it (Android's own confirmation has its own Cancel).
    pub(crate) fn cancel_android_install(&mut self) {
        #[cfg(all(target_os = "android", feature = "handheld"))]
        super::app_android::update_cancel();
    }
}

/// Wi-Fi for the look: Android's handheld view asks Android (unmetered Wi-Fi, as the reader needs); Linux its status corner.
fn hint_wifi() -> bool {
    #[cfg(all(target_os = "android", feature = "handheld"))]
    return super::app_android::unmetered_wifi();
    #[cfg(not(all(target_os = "android", feature = "handheld")))]
    { !pocket_ui::device::no_wifi_chip() && pocket_ui::status_corner::status().wifi }
}

/// The look's request on a thread of its own. It only reads the signed list over HTTPS, so it leaves the card to the
/// shelf's jobs: no `background_io::pause_for_update` (that is for looking on the card and installing, `App::updates`).
/// Until 27.11.2026 it took one, and the look a minute after the start stopped a running ScreenScraper run, which then
/// only came back when the library was read again (the 0.8 check).
fn look<T, F, D>(url: String, fetch: F, done: D)
where
    T: Send + 'static,
    F: FnOnce(&str) -> T + Send + 'static,
    D: FnOnce(T) + Send + 'static,
{
    std::thread::spawn(move || done(fetch(&url)));
}

/// The signed list, on the look's thread (and the Updates page's "Check again").
pub(crate) fn fetch(url: &str) -> Result<Manifest, String> {
    #[cfg(all(target_os = "android", feature = "handheld"))]
    return pocket_ui::update_channel::android_fetch(url);
    #[cfg(not(all(target_os = "android", feature = "handheld")))]
    update::fetch_manifest(url)
}

/// Quiet per-family release asset fetch on the update-check thread, after the manifest succeeds.
pub(crate) fn send_usage_ping(url: &str) -> bool {
    #[cfg(all(target_os = "android", feature = "handheld"))]
    return pocket_ui::update_channel::android_usage_ping(url);
    #[cfg(not(all(target_os = "android", feature = "handheld")))]
    update::send_usage_ping(url)
}
