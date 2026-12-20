//! Android's performance hint (ADPF, `APerformanceHint`, Android 13 / API 33 and later) for the player's core thread.
//!
//! The thread that runs the core tells the system how long each refresh's work should take (the refresh period) and how
//! long it took. A phone whose scheduler would otherwise judge a light frame by its short busy time and clock the CPU down
//! or move the thread to a little core (a weak MediaTek phone, Galaxy A06 report 02.12.2026) can then raise the clock in
//! time instead. Where the system has no manager (below Android 13, a vendor without support) everything here does
//! nothing and the `player pacing:` line says `adpf=none`; a refused session says `adpf=refused`.
//!
//! The functions are looked up at run time: the app runs from Android 8 (API 26), where `libandroid.so` lacks them.

use std::time::Duration;

/// What the hint does on this phone, for the `player pacing:` line.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    /// No performance hint manager (below Android 13, or the vendor has none): nothing is asked.
    None,
    /// A session runs for the core's thread.
    On,
    /// The system refused the session or stopped taking reports.
    Refused,
    /// Switched off for a test (`adb shell setprop debug.pocketui.adpf 0`, see [`Hint::report`]).
    Off,
}

impl State {
    pub fn label(self) -> &'static str {
        match self {
            State::None => "none",
            State::On => "on",
            State::Refused => "refused",
            State::Off => "off",
        }
    }
}

/// A hint session for the calling thread, created on its first [`Hint::report`] (the player's GL thread runs the core).
pub struct Hint {
    target: Duration,
    session: Option<backend::Session>,
    state: Option<State>,
    /// The session being opened on a helper thread: the manager's calls are synchronous Binder calls, which must not
    /// hold up the GL thread's frame. The session names the GL thread by its id.
    opening: Option<std::sync::mpsc::Receiver<(Option<backend::Session>, State)>>,
}

/// Targets outside this are no refresh (a display that reports 0 Hz, a stall): the session keeps the one it has.
const SANE_TARGET: std::ops::RangeInclusive<Duration> = Duration::from_millis(2)..=Duration::from_millis(100);

impl Hint {
    /// For work that should take `target` per refresh (the refresh period).
    pub fn new(target: Duration) -> Self {
        Hint { target, session: None, state: None, opening: None }
    }

    /// The refresh's work took `work` (the whole turn: the core, its picture, the paint). The first report opens the
    /// session on the calling thread.
    pub fn report(&mut self, work: Duration) {
        if self.state.is_none() && self.opening.is_none() && switched_off() {
            // QA: an A/B on one device (only the shell can set debug.* properties; nothing in a release sets it).
            self.state = Some(State::Off);
        }
        if self.state.is_none() && self.opening.is_none() {
            let (tx, rx) = std::sync::mpsc::channel();
            let (tid, target) = (backend::this_thread(), self.target);
            let spawned = std::thread::Builder::new().name("perf-hint".into()).spawn(move || {
                let _ = tx.send(backend::Session::open(tid, target));
            });
            match spawned {
                Ok(_) => self.opening = Some(rx),
                Err(_) => self.state = Some(State::None),
            }
        }
        if let Some(rx) = &self.opening {
            match rx.try_recv() {
                Ok((mut session, state)) => {
                    // A display mode that changed meanwhile.
                    if let Some(s) = &mut session {
                        if !s.retarget(self.target) {
                            session = None;
                        }
                    }
                    self.state = Some(if session.is_none() && state == State::On { State::Refused } else { state });
                    self.session = session;
                    self.opening = None;
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => return,
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    self.state = Some(State::None);
                    self.opening = None;
                }
            }
        }
        if let Some(session) = &mut self.session {
            if !session.report(work) {
                self.session = None;
                self.state = Some(State::Refused);
            }
        }
    }

    /// The refresh period changed (a phone that switches its display mode).
    pub fn retarget(&mut self, target: Duration) {
        if !SANE_TARGET.contains(&target) || target == self.target {
            return;
        }
        self.target = target;
        if let Some(session) = &mut self.session {
            if !session.retarget(target) {
                self.session = None;
                self.state = Some(State::Refused);
            }
        }
    }

    /// The line's `adpf=`: "none" before the first report too.
    pub fn label(&self) -> &'static str {
        self.state.unwrap_or(State::None).label()
    }
}

/// `debug.pocketui.adpf` is "0": the hint stays off for a measurement without it.
fn switched_off() -> bool {
    #[cfg(target_os = "android")]
    {
        crate::render_scale::android_property("debug.pocketui.adpf") == "0"
    }
    #[cfg(not(target_os = "android"))]
    {
        false
    }
}

/// The refresh period for a display rate, the hint's target.
pub fn target_for(display_hz: f64) -> Duration {
    Duration::from_secs_f64(1.0 / display_hz.clamp(10.0, 480.0))
}

/// The hint's target for a core frame: the refreshes it has (`core_pacing::refreshes_per_frame`: a 60 fps core on a
/// 120 Hz panel runs every second refresh and has two of them), one refresh when frames go by time. Only refreshes that
/// run the core are reported, so a target of one refresh there asked for clocks the game never needed.
pub fn target_for_core(core_fps: f64, display_hz: f64) -> Duration {
    target_for(display_hz) * crate::core_pacing::refreshes_per_frame(core_fps, display_hz).unwrap_or(1)
}

#[cfg(target_os = "android")]
mod backend {
    use super::State;
    use std::ffi::c_void;
    use std::time::Duration;

    type GetManager = unsafe extern "C" fn() -> *mut c_void;
    type CreateSession = unsafe extern "C" fn(*mut c_void, *const i32, usize, i64) -> *mut c_void;
    type WithNanos = unsafe extern "C" fn(*mut c_void, i64) -> i32;
    type Close = unsafe extern "C" fn(*mut c_void);

    struct Api {
        get_manager: GetManager,
        create: CreateSession,
        update_target: WithNanos,
        report: WithNanos,
        close: Close,
    }

    fn api() -> Option<&'static Api> {
        static API: std::sync::OnceLock<Option<Api>> = std::sync::OnceLock::new();
        API.get_or_init(|| {
            // SAFETY: dlopen/dlsym with NUL-terminated names; each symbol is cast to the signature the NDK documents for it
            // (android/performance_hint.h, API 33), and only when it was found.
            unsafe {
                let lib = libc::dlopen(c"libandroid.so".as_ptr(), libc::RTLD_NOW);
                if lib.is_null() {
                    return None;
                }
                let sym = |name: &std::ffi::CStr| {
                    let p = libc::dlsym(lib, name.as_ptr());
                    (!p.is_null()).then_some(p)
                };
                Some(Api {
                    get_manager: std::mem::transmute::<*mut c_void, GetManager>(sym(c"APerformanceHint_getManager")?),
                    create: std::mem::transmute::<*mut c_void, CreateSession>(sym(c"APerformanceHint_createSession")?),
                    update_target: std::mem::transmute::<*mut c_void, WithNanos>(sym(c"APerformanceHint_updateTargetWorkDuration")?),
                    report: std::mem::transmute::<*mut c_void, WithNanos>(sym(c"APerformanceHint_reportActualWorkDuration")?),
                    close: std::mem::transmute::<*mut c_void, Close>(sym(c"APerformanceHint_closeSession")?),
                })
            }
        })
        .as_ref()
    }

    fn nanos(d: Duration) -> i64 {
        d.as_nanos().clamp(1, i64::MAX as u128) as i64
    }

    pub(super) struct Session {
        api: &'static Api,
        session: *mut c_void,
    }

    // SAFETY: the session is used and closed only by the player's GL thread that owns the Player.
    unsafe impl Send for Session {}

    impl Session {
        pub(super) fn open(tid: i32, target: Duration) -> (Option<Session>, State) {
            let Some(api) = api() else { return (None, State::None) };
            // SAFETY: the manager is a process singleton (null where unsupported); the session takes a copy of the thread
            // id array, which lives through the call.
            unsafe {
                let manager = (api.get_manager)();
                if manager.is_null() {
                    return (None, State::None);
                }
                let session = (api.create)(manager, &tid, 1, nanos(target));
                if session.is_null() {
                    return (None, State::Refused);
                }
                (Some(Session { api, session }), State::On)
            }
        }

        /// False once the system stops taking reports (its service went away).
        pub(super) fn report(&mut self, work: Duration) -> bool {
            // SAFETY: a live session from `open`; closed only in Drop.
            let r = unsafe { (self.api.report)(self.session, nanos(work)) };
            r == 0 || r == libc::EINVAL
        }

        pub(super) fn retarget(&mut self, target: Duration) -> bool {
            // SAFETY: as `report`.
            let r = unsafe { (self.api.update_target)(self.session, nanos(target)) };
            r == 0 || r == libc::EINVAL
        }
    }

    /// The calling thread's id (the session is opened for it on a helper thread).
    pub(super) fn this_thread() -> i32 {
        // SAFETY: gettid takes no arguments.
        unsafe { libc::gettid() }
    }

    impl Drop for Session {
        fn drop(&mut self) {
            // SAFETY: a live session from `open`, closed once.
            unsafe { (self.api.close)(self.session) }
        }
    }
}

#[cfg(not(target_os = "android"))]
mod backend {
    use super::State;
    use std::time::Duration;

    /// Linux and the tests: there is no performance hint service.
    pub(super) struct Session;

    pub(super) fn this_thread() -> i32 {
        0
    }

    impl Session {
        pub(super) fn open(_: i32, _: Duration) -> (Option<Session>, State) {
            (None, State::None)
        }
        pub(super) fn report(&mut self, _: Duration) -> bool {
            true
        }
        pub(super) fn retarget(&mut self, _: Duration) -> bool {
            true
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Without a hint service (Linux, Android below 13, a vendor without one) the player goes on as before and its line
    /// says so; a display that reports nonsense never becomes the target.
    #[test]
    #[cfg(not(target_os = "android"))]
    fn without_a_hint_service_nothing_is_asked_and_the_line_says_none() {
        let mut hint = Hint::new(target_for(60.0));
        assert_eq!(hint.label(), "none");
        // The first report starts opening on a helper thread and never waits for it.
        let started = std::time::Instant::now();
        hint.report(Duration::from_millis(12));
        assert!(started.elapsed() < Duration::from_millis(50));
        for _ in 0..200 {
            if hint.opening.is_none() { break; }
            std::thread::sleep(Duration::from_millis(1));
            hint.report(Duration::from_millis(12));
        }
        assert!(hint.opening.is_none(), "the helper answered");
        assert_eq!(hint.label(), "none");
        hint.retarget(Duration::ZERO);
        assert_eq!(hint.target, target_for(60.0));
        hint.retarget(target_for(90.0));
        assert_eq!(hint.target, target_for(90.0));
        assert!((target_for(60.0).as_secs_f64() - 1.0 / 60.0).abs() < 1e-9);
        // A 60 fps core on a 120 Hz panel runs every second refresh: its frame has two refreshes, not one.
        assert_eq!(target_for_core(60.0, 120.0), target_for(120.0) * 2);
        assert_eq!(target_for_core(60.0, 60.0), target_for(60.0));
        assert_eq!(target_for_core(50.0, 120.0), target_for(120.0), "frames by time: one refresh");
        assert_eq!(target_for(0.0), Duration::from_millis(100));
    }

    /// The player reports every played refresh's whole turn and names the hint in its `player pacing:` line, so a
    /// player's report shows whether the phone took it.
    #[test]
    fn the_android_player_reports_each_played_refresh_and_logs_the_hint() {
        let player = include_str!("../android/player/src/player.rs");
        let paint = player.find("        self.paint(emulated);").expect("the paint");
        let work = player.find("let work_wall = call.elapsed().saturating_sub(clear_idle);").expect("the turn work");
        let report = player.find("self.hint.report(work_wall)").expect("the report");
        assert!(paint < work && work < report, "the turn includes the paint");
        assert!(player.contains("adpf={}") && player.contains("self.hint.label()"), "the pacing line says adpf=");
        assert!(player.contains("self.hint.retarget(pocket_ui::perf_hint::target_for_core(self.core.av.timing.fps, hz))"), "a new display mode retargets");
        assert!(player.contains("self.hint.retarget(pocket_ui::perf_hint::target_for_core(av.timing.fps, self.display_hz))"), "a core's new rate retargets");
    }
}
