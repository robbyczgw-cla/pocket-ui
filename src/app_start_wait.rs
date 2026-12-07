//! pocket-ui's own wait for its games (docs/BOOT-SPLASH.md "A start that says what it does"). The first shelf needs the
//! game list; from the cache that is milliseconds, but a first start with a big library, a card without a cache or a games
//! card in cartridge mode reads every folder first, on a slow card for many seconds (the TrimUI card's launcher allows
//! minutes for it). The boot screen has ended by then (sway or pocket-fb has the screen), so until now that wait was black.
//!
//! When the list is not there [`SHOW_AFTER`] after pocket-ui's start, its window opens early (winit's `pump_app_events`,
//! the loop the app runs later anyway) and shows the boot picture with "Reading your games…" (`splash::Scene`,
//! `start_stage::Stage::Library`), the bar under the wordmark changing colour as on the boot screen. When the list is read,
//! the picture fades to black and the same window goes to the app (`App::adopt_window`), whose first frame fades in as
//! after the boot screen. Presses that came meanwhile are handed on in order.
//!
//! Nothing changes for a quick start: no window before the list, no extra frame. The launchers' black screen guards
//! still count the shelf's first frame as the picture (`rescue::FRAME_FILE_ENV`, and only that makes a version the known
//! good one); while the early picture is up it beats in `<frame file>.waiting` every 2 s ([`BEAT`]), and ROCKNIX's launcher
//! then waits up to 5 minutes instead of 45 s (deploy/run-pocket-ui.sh `WAIT_SECS`), so a big first scan is no longer
//! ended as a black screen; a beat that stops is a hang as before. Linux only (the ROCKNIX image, the TrimUI card, the
//! dArkOS port): Android shows its own start picture until the app's first frame. Off in the tests, the snapshots, the
//! frame dump and with `POCKETUI_START_WAIT=0`.
//!
//! Presses (the pads', a keyboard's) held during the wait reach the app before anything that comes later (`take_held`,
//! `App::replay_held` at the top of `user_event`, `window_event` and `about_to_wait`). When the display connection ends during the wait, pocket-ui exits with
//! 1 at once (its launcher starts it again), as when the app's own window can't be made.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use pocket_ui::gfx::Canvas;
use pocket_ui::settings::Motion;
use pocket_ui::splash::{Look, Scene, Timeline};
use pocket_ui::start_stage::{Stage, Status};
use winit::application::ApplicationHandler;
use winit::event::WindowEvent;
use winit::event_loop::{ActiveEventLoop, EventLoop};
use winit::platform::pump_events::{EventLoopExtPumpEvents, PumpStatus};
use winit::window::{Window, WindowId};

use crate::{App, UserEvent};

/// The list may take this long after pocket-ui's start before the picture comes: a cached start is far below it.
pub(crate) const SHOW_AFTER: Duration = Duration::from_millis(1500);
/// `POCKETUI_START_WAIT=0` switches the early picture off.
pub(crate) const ENV: &str = "POCKETUI_START_WAIT";
/// `POCKETUI_START_WAIT_TRY=<s>`: the list comes that many seconds later (a device test of this picture).
pub(crate) const TRY_ENV: &str = "POCKETUI_START_WAIT_TRY";
/// The longest a single turn of the loop waits for events: often enough for the picture's colour changes.
const TURN: Duration = Duration::from_millis(33);

/// The loop ran for the early window but none could be made: its one `resumed` is spent, so the app makes its window
/// at its first turn instead (`window_owed`).
static OWED: AtomicBool = AtomicBool::new(false);

/// Whether the app still has to make its window itself (once).
pub(crate) fn window_owed() -> bool {
    OWED.swap(false, Ordering::Relaxed)
}

/// How often the early picture tells the launcher it is alive (`<frame file>.waiting`).
pub(crate) const BEAT: Duration = Duration::from_secs(2);

/// What came during the wait, in its order: the pads' and the app's own events, and a keyboard's keys (winit's).
pub(crate) enum Held {
    User(UserEvent),
    Window(WindowId, WindowEvent),
}

thread_local! {
    /// The events held during the wait, for the app before any later one (`take_held`; the loop's thread only).
    static HELD: RefCell<Vec<Held>> = const { RefCell::new(Vec::new()) };
}

/// The events held during the wait, once (empty after): the app handles them first, in order (`App::replay_held`).
pub(crate) fn take_held() -> Vec<Held> {
    HELD.with_borrow_mut(std::mem::take)
}

/// The heartbeat file beside the launcher's frame file (none without one: a start by hand).
fn beat_file() -> Option<std::path::PathBuf> {
    let f = std::env::var_os(pocket_ui::rescue::FRAME_FILE_ENV)?;
    Some(std::path::PathBuf::from(format!("{}.waiting", f.to_string_lossy())))
}

/// What the wait leaves for the app: the window it opened (None: none was needed).
#[derive(Default)]
pub(crate) struct Waited {
    window: Option<Rc<Window>>,
}

impl Waited {
    /// The window to the app, before its loop runs; the held presses wait in `HELD` for its first turn.
    pub(crate) fn hand_over(self, app: &mut App) {
        if let Some(w) = self.window {
            app.adopt_window(w);
        }
        // The loop waits for events: one that does nothing turns it once, so `about_to_wait` makes an owed window and
        // the held presses are handled before anything later.
        if OWED.load(Ordering::Relaxed) || HELD.with_borrow(|h| !h.is_empty()) {
            let _ = app.proxy.send_event(UserEvent::LaunchPrepared);
        }
    }
}

/// Whether this run may open its window early: a real start on a Linux handheld, not a test, snapshot or frame dump.
fn allowed() -> bool {
    std::env::var(ENV).map_or(true, |v| v != "0")
        && crate::test_driver_dir().is_none()
        && !std::env::args().any(|a| a == "--snapshot")
        && !pocket_ui::frame_dump::on()
}

/// Waits until `done` says the list is read, `started` being pocket-ui's start. Returns at once (with nothing) when the
/// list comes within [`SHOW_AFTER`] or the early window isn't allowed; else shows the picture in the app's own window
/// until the list is there and fades it out.
pub(crate) fn wait_for(event_loop: &mut EventLoop<UserEvent>, done: impl Fn() -> bool, started: Instant, motion: Motion) -> Waited {
    while !done() && started.elapsed() < SHOW_AFTER {
        std::thread::sleep(Duration::from_millis(5));
    }
    if done() || !allowed() {
        return Waited::default();
    }
    println!("start: the game list is still being read after {:?}: the boot picture shows meanwhile", started.elapsed());
    let mut w = Wait::new(motion);
    let mut fading = false;
    let beat = beat_file();
    let mut beats = 0u32;
    let mut beat_at: Option<Instant> = None;
    loop {
        if let PumpStatus::Exit(code) = event_loop.pump_app_events(Some(TURN), &mut w) {
            // The display is gone (sway ended): nothing can be shown, and the loop can't run the app. Exit at once, as when
            // the app's window can't be made, so the launcher starts pocket-ui again instead of waiting for the list.
            eprintln!("start: the display connection ended ({code}) while the game list was read: exiting");
            if let Some(b) = &beat {
                let _ = std::fs::remove_file(b);
            }
            std::process::exit(1);
        }
        let t = w.t0.elapsed();
        // Alive, with a picture on the screen (presented, not only painted): the launcher's guard waits longer
        // (deploy/run-pocket-ui.sh WAIT_SECS).
        if let Some(b) = beat.as_ref().filter(|_| w.presented && beat_at.is_none_or(|a| a.elapsed() >= BEAT)) {
            beats += 1;
            let _ = std::fs::write(b, format!("{beats}\n"));
            beat_at = Some(Instant::now());
        }
        if !fading && done() {
            fading = true;
            w.timeline.stop(t);
            // No picture was ever shown (no window yet, or none could be presented): nothing to fade.
            if !w.presented {
                break;
            }
        }
        w.draw(t);
        if fading && w.timeline.finished(t) {
            break;
        }
    }
    println!("start: the game list is read ({:?} after the start), the shelf takes the window", started.elapsed());
    if let Some(b) = &beat {
        let _ = std::fs::remove_file(b);
    }
    OWED.store(w.window.is_none(), Ordering::Relaxed);
    HELD.with_borrow_mut(|h| h.append(&mut w.held));
    Waited { window: w.window.take() }
}

/// The early window and its picture.
struct Wait {
    window: Option<Rc<Window>>,
    surface: Option<softbuffer::Surface<Rc<Window>, Rc<Window>>>,
    scene: Option<Scene>,
    picture: Vec<u32>,
    prev: Option<Look>,
    /// The last frame reached the screen (the heartbeat and the fade go by this, not by painting).
    presented: bool,
    timeline: Timeline,
    t0: Instant,
    held: Vec<Held>,
}

impl Wait {
    fn new(motion: Motion) -> Wait {
        let mut timeline = Timeline::new(motion, false).saying_at_once();
        timeline.set_stage(Some((Status { stage: Stage::Library, since: 0, estimate: None }, Duration::ZERO)), Duration::ZERO);
        Wait { window: None, surface: None, scene: None, picture: Vec::new(), prev: None, presented: false, timeline, t0: Instant::now(), held: Vec::new() }
    }

    /// The scene and the picture at the window's size (again after a resize).
    fn size(&mut self) -> Option<(u32, u32)> {
        let s = self.window.as_ref()?.inner_size();
        let (w, h) = (s.width, s.height);
        if w == 0 || h == 0 {
            return None;
        }
        if self.scene.as_ref().is_none_or(|sc| (sc.w as u32, sc.h as u32) != (w, h)) {
            let label = pocket_ui::device::current().model.map(pocket_ui::splash::device_label);
            self.scene = Some(Scene::with_text(w, h, label.as_deref(), pocket_ui::text::Text::builtin_with_cjk()));
            self.picture = vec![pocket_ui::splash::VOID; (w * h) as usize];
            self.prev = None;
        }
        Some((w, h))
    }

    /// The picture at `t`, when it changed.
    fn draw(&mut self, t: Duration) {
        let Some((w, h)) = self.size() else { return };
        let look = self.timeline.look(t);
        let Some(scene) = self.scene.as_mut() else { return };
        if scene.update(&mut Canvas::new(&mut self.picture, w, h), self.prev.as_ref(), &look).is_none() {
            return;
        }
        match self.present(w, h) {
            Ok(()) => {
                self.prev = Some(look);
                self.presented = true;
            }
            Err(e) => {
                eprintln!("start: the early picture could not be shown: {e}");
                // Made again, and the whole picture painted again, on the next turn; no beat until a frame is shown again
                // (a screen that stays dark is still a black screen for the launcher).
                self.surface = None;
                self.prev = None;
                self.presented = false;
            }
        }
    }

    fn present(&mut self, w: u32, h: u32) -> Result<(), String> {
        let (Some(nw), Some(nh)) = (std::num::NonZeroU32::new(w), std::num::NonZeroU32::new(h)) else { return Ok(()) };
        if self.surface.is_none() {
            let window = self.window.clone().ok_or("no window")?;
            let context = softbuffer::Context::new(window.clone()).map_err(|e| format!("context: {e}"))?;
            self.surface = Some(softbuffer::Surface::new(&context, window).map_err(|e| format!("surface: {e}"))?);
        }
        let surface = self.surface.as_mut().ok_or("no surface")?;
        surface.resize(nw, nh).map_err(|e| format!("resize: {e}"))?;
        let mut buf = surface.buffer_mut().map_err(|e| format!("buffer: {e}"))?;
        buf.copy_from_slice(&self.picture);
        buf.present().map_err(|e| format!("present: {e}"))
    }
}

impl ApplicationHandler<UserEvent> for Wait {
    fn resumed(&mut self, el: &ActiveEventLoop) {
        if self.window.is_some() {
            return;
        }
        match el.create_window(crate::window_attributes()) {
            Ok(w) => {
                self.window = Some(Rc::new(w));
                pocket_ui::startup::mark("early window");
            }
            // The app tries again in its own way (`App::resumed` is not called again: it makes the window itself then).
            Err(e) => eprintln!("start: no early window: {e}"),
        }
    }

    fn window_event(&mut self, _el: &ActiveEventLoop, id: WindowId, ev: WindowEvent) {
        match ev {
            WindowEvent::Resized(_) | WindowEvent::RedrawRequested => self.prev = None,
            // A keyboard's keys wait for the app like the pads' presses.
            WindowEvent::KeyboardInput { .. } | WindowEvent::ModifiersChanged(_) => self.held.push(Held::Window(id, ev)),
            _ => {}
        }
    }

    /// Presses and the app's own events wait for the app, in order.
    fn user_event(&mut self, _el: &ActiveEventLoop, ev: UserEvent) {
        self.held.push(Held::User(ev));
    }
}
