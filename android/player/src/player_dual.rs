//! A DS game on two displays, the player's Android side (docs/ANDROID-DUAL-SCREEN.md, "DS games"; the rules are
//! `pocket_ui::ds_dual`): which display `PlayerSecond.java` found, and the second display's window as an EGL surface
//! of the player's own GL context.
//!
//! The second display is drawn on the GL thread inside the player's frame, after the main display's picture and before
//! the core may write its next picture (`hw_render::after_sampling`): the main surface is made current again before
//! GLSurfaceView swaps it. The second surface swaps with interval 0, so it never waits for its own display's refresh: the
//! main display's swap stays the only one that paces the game, and a 120 Hz panel above a 60 Hz one costs no frames.
use jni::{
    objects::{JClass, JObject, JString},
    sys::{jint, jlong},
    EnvUnowned,
};
use std::sync::Mutex;

/// The second display the split uses, as `PlayerSecond.java` reported it (its display listener, the UI thread).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Chosen {
    pub id: i32,
    /// Below the main display (AYN Thor, Retroid Pocket Duo); else above it (Retroid's add-on).
    pub below: bool,
}

static CHOSEN: Mutex<Option<Chosen>> = Mutex::new(None);

/// The display the split uses now; None: one screen.
pub(super) fn chosen() -> Option<Chosen> {
    *CHOSEN.lock().unwrap_or_else(|e| e.into_inner())
}

fn set_chosen(to: Option<Chosen>) {
    let mut c = CHOSEN.lock().unwrap_or_else(|e| e.into_inner());
    if *c != to {
        log::info!("player ds split: {}", to.map_or("one screen".to_string(), |c| format!("display {} {}", c.id, if c.below { "below" } else { "above" })));
    }
    *c = to;
}

/// The display table (`SecondDisplay.java`'s lines), the device, the QA override, the game's settings and the player's
/// own display id: the display id the DS's other screen goes on, -1 for none (`ds_dual::second_display_for`).
#[no_mangle]
pub extern "system" fn Java_xyz_pocketui_app_PlayerSecond_nativeDsDisplays(
    mut env: EnvUnowned,
    _: JClass,
    table: JString,
    make: JString,
    model: JString,
    force: JString,
    settings: JString,
    own_display: jint,
) -> jint {
    android_logger::init_once(android_logger::Config::default().with_tag("PocketMvp").with_max_level(log::LevelFilter::Info));
    let (table, device, settings) = env
        .with_env(|env| {
            Ok::<_, jni::errors::Error>((
                super::string(env, &table),
                pocket_ui::second_display::Device { manufacturer: super::string(env, &make), model: super::string(env, &model), force: super::string(env, &force) },
                super::string(env, &settings),
            ))
        })
        .resolve::<jni::errors::LogErrorAndDefault>();
    let panels = pocket_ui::second_display::parse(&table);
    let settings: serde_json::Value = serde_json::from_str(&settings).unwrap_or_default();
    let (built_in_on, external_on) = pocket_ui::ds_dual::lower_screen_settings(&settings);
    let found = pocket_ui::ds_dual::second_display_for(&panels, &device, own_display, built_in_on, external_on);
    set_chosen(found.map(|(id, below)| Chosen { id, below }));
    found.map_or(-1, |(id, _)| id)
}

/// The second display's window could not be shown (Android refused the Presentation): one screen.
#[no_mangle]
pub extern "system" fn Java_xyz_pocketui_app_PlayerSecond_nativeDsFailed(_: EnvUnowned, _: JClass) {
    set_chosen(None);
}

/// The second display's window as the player draws into it.
struct Lower {
    /// The ANativeWindow of the Presentation's surface (one reference of our own).
    window: usize,
    /// This window's own number: Java's callbacks for it carry it, so a late one for an earlier window never touches
    /// this one, and the frame binds what it showed to it.
    generation: u64,
    size: (i32, i32),
    /// The EGL surface made for `window` in the player's display (0 until the GL thread made it).
    display: usize,
    surface: usize,
    /// Made, but not yet told to swap without waiting.
    fresh: bool,
    /// Its last frame was drawn: the main display may show only its own half (`ready`).
    drawn: bool,
    /// When EGL last refused this window: tried again after `RETRY`, or at once when Java says it changed.
    refused: Option<std::time::Instant>,
}

static LOWER: Mutex<Option<Lower>> = Mutex::new(None);
static GENERATIONS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
/// How long a window EGL refused rests before it is tried again (the main display shows both DS screens meanwhile).
const RETRY: std::time::Duration = std::time::Duration::from_secs(2);

#[link(name = "EGL")]
extern "C" {
    fn eglGetCurrentDisplay() -> *mut std::ffi::c_void;
    fn eglGetCurrentContext() -> *mut std::ffi::c_void;
    fn eglGetCurrentSurface(which: i32) -> *mut std::ffi::c_void;
    fn eglGetError() -> i32;
    fn eglQueryContext(display: *mut std::ffi::c_void, context: *mut std::ffi::c_void, attribute: i32, value: *mut i32) -> u32;
    fn eglChooseConfig(display: *mut std::ffi::c_void, attributes: *const i32, configs: *mut *mut std::ffi::c_void, count: i32, found: *mut i32) -> u32;
    fn eglCreateWindowSurface(display: *mut std::ffi::c_void, config: *mut std::ffi::c_void, window: *mut std::ffi::c_void, attributes: *const i32) -> *mut std::ffi::c_void;
    fn eglDestroySurface(display: *mut std::ffi::c_void, surface: *mut std::ffi::c_void) -> u32;
    fn eglMakeCurrent(display: *mut std::ffi::c_void, draw: *mut std::ffi::c_void, read: *mut std::ffi::c_void, context: *mut std::ffi::c_void) -> u32;
    fn eglSwapBuffers(display: *mut std::ffi::c_void, surface: *mut std::ffi::c_void) -> u32;
    fn eglSwapInterval(display: *mut std::ffi::c_void, interval: i32) -> u32;
}
#[link(name = "android")]
extern "C" {
    fn ANativeWindow_fromSurface(env: *mut jni::sys::JNIEnv, surface: jni::sys::jobject) -> *mut std::ffi::c_void;
    fn ANativeWindow_release(window: *mut std::ffi::c_void);
}
const EGL_DRAW: i32 = 0x3059;
const EGL_READ: i32 = 0x305a;
const EGL_CONFIG_ID: i32 = 0x3028;
const EGL_NONE: i32 = 0x3038;

/// The EGL surface goes (under the lock: never while the GL thread draws into it); the window stays.
fn release_surface(l: &mut Lower) {
    unsafe {
        if l.surface != 0 && eglDestroySurface(l.display as *mut _, l.surface as *mut _) == 0 {
            log::warn!("player ds split: the second display's surface was not destroyed (EGL {:#x})", eglGetError());
        }
    }
    (l.surface, l.drawn) = (0, false);
}

/// The EGL surface and the window go (any thread, under the lock: never while the GL thread draws into them).
fn release(mut l: Lower) {
    release_surface(&mut l);
    if l.window != 0 {
        unsafe { ANativeWindow_release(l.window as *mut _) };
    }
}

/// A frame, so what the displays show follows the second surface now (it went, came, or was refused while the game is
/// paused and no frame would come).
fn wake() {
    let _ = pocket_ui::platform::android::strings("wakeFrame", &[]);
}

/// The Presentation's surface is there or changed its size (UI thread): its generation, which Java hands back with its
/// touches and when it goes (0: no window).
#[no_mangle]
pub extern "system" fn Java_xyz_pocketui_app_PlayerSecond_nativeDsSurface(env: EnvUnowned, _: JClass, surface: JObject, w: jint, h: jint) -> jlong {
    let window = unsafe { ANativeWindow_fromSurface(env.as_raw(), surface.as_raw()) } as usize;
    if window == 0 {
        log::warn!("player ds split: no window for the second display's surface");
        return 0;
    }
    let mut slot = LOWER.lock().unwrap_or_else(|e| e.into_inner());
    match slot.as_mut() {
        // The same window at a new size: the EGL surface follows it, and a window EGL refused is tried again.
        Some(l) if l.window == window => {
            unsafe { ANativeWindow_release(window as *mut _) };
            l.size = (w, h);
            l.refused = None;
            l.generation as jlong
        }
        _ => {
            if let Some(old) = slot.take() {
                release(old);
            }
            let generation = GENERATIONS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            log::info!("player ds split: second display surface {w}x{h} (#{generation})");
            *slot = Some(Lower { window, generation, size: (w, h), display: 0, surface: 0, fresh: false, drawn: false, refused: None });
            generation as jlong
        }
    }
}

/// The Presentation's surface `generation` goes (UI thread): returns once the GL thread no longer draws into it. A
/// late call for an earlier surface leaves the one there now alone.
#[no_mangle]
pub extern "system" fn Java_xyz_pocketui_app_PlayerSecond_nativeDsSurfaceGone(_: EnvUnowned, _: JClass, generation: jlong) {
    let mut slot = LOWER.lock().unwrap_or_else(|e| e.into_inner());
    if slot.as_ref().is_some_and(|l| l.generation == generation as u64) {
        if let Some(l) = slot.take() {
            release(l);
            log::info!("player ds split: second display surface gone (#{generation})");
        }
    }
}

/// The second surface the main display may leave the other DS screen to (`ds_dual::shown_split`): its generation and
/// size, when Java's window is there and its last frame was drawn. None while it is lost, not drawn yet, or refused
/// by EGL: then the main display shows both DS screens.
pub(super) fn ready() -> Option<(u64, (i32, i32))> {
    LOWER
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .as_ref()
        .filter(|l| l.drawn && l.refused.is_none() && l.size.0 > 0 && l.size.1 > 0)
        .map(|l| (l.generation, l.size))
}

/// Snapshot of the second display's surface state for `present_lower`'s idle-redraw guard.
/// Returns `(surface, needs_draw)`:
/// - `surface`: `Some((generation, size))` when a valid window is attached and not in EGL refusal backoff.
/// - `needs_draw`: `true` when `on_lower` must run even without a new game frame (first draw on a newly attached
///   surface, retry after backoff, generation mismatch, or a disappeared surface while `shown.is_some()` so `wake()` fires).
pub(super) fn surface_state(shown: Option<u64>) -> (Option<(u64, (i32, i32))>, bool) {
    let slot = LOWER.lock().unwrap_or_else(|e| e.into_inner());
    let Some(l) = slot.as_ref().filter(|l| l.size.0 > 0 && l.size.1 > 0) else {
        return (None, shown.is_some());
    };
    if l.refused.is_some_and(|at| at.elapsed() < RETRY) {
        return (None, false);
    }
    let mismatch = shown.is_some_and(|g| g != l.generation);
    (Some((l.generation, l.size)), !l.drawn || mismatch)
}

/// Draws the second display (GL thread, with the player's context and the main surface current): `draw` gets the
/// surface's size with the second surface current; it is swapped and the main surface is current again afterwards
/// (when that fails, the player's context is lost: `stop_lost_player`, as everywhere else). `shown`: the generation the
/// frame's split was for (None: the main display showed the whole frame). A surface EGL refuses is marked so (the
/// main display shows both DS screens from the next frame) and tried again after `RETRY`; a surface that becomes ready
/// or stops being so asks for the next frame. False when nothing was drawn.
pub(super) fn on_lower(shown: Option<u64>, draw: impl FnOnce((i32, i32))) -> bool {
    let mut slot = LOWER.lock().unwrap_or_else(|e| e.into_inner());
    let Some(l) = slot.as_mut().filter(|l| l.size.0 > 0 && l.size.1 > 0) else {
        drop(slot);
        if shown.is_some() {
            wake();
        }
        return false;
    };
    if l.refused.is_some_and(|at| at.elapsed() < RETRY) {
        return false;
    }
    let was_ready = l.drawn && l.refused.is_none();
    let drawn = draw_into(l, draw);
    l.drawn = drawn;
    l.refused = if drawn { None } else { Some(std::time::Instant::now()) };
    // The frame left the other DS screen to a surface that isn't this drawn one: the next frame shows it whole.
    let mismatch = shown.is_some_and(|g| !drawn || g != l.generation);
    drop(slot);
    if was_ready != drawn || mismatch {
        wake();
    }
    drawn
}

/// `on_lower`'s EGL part, under the lock. False when EGL refused the window (its surface is let go, to be made anew).
fn draw_into(l: &mut Lower, draw: impl FnOnce((i32, i32))) -> bool {
    // SAFETY: EGL calls on the GL thread with the player's context current; `l`'s window is held under the lock.
    unsafe {
        let display = eglGetCurrentDisplay();
        let context = eglGetCurrentContext();
        if display.is_null() || context.is_null() {
            return false;
        }
        if l.surface == 0 {
            // The window surface in the config of the player's own context, so the same context draws into both.
            let (mut id, mut count, mut config) = (0, 0, std::ptr::null_mut());
            let surface = if eglQueryContext(display, context, EGL_CONFIG_ID, &mut id) != 0
                && eglChooseConfig(display, [EGL_CONFIG_ID, id, EGL_NONE].as_ptr(), &mut config, 1, &mut count) != 0
                && count == 1
            {
                eglCreateWindowSurface(display, config, l.window as *mut _, [EGL_NONE].as_ptr())
            } else {
                std::ptr::null_mut()
            };
            if surface.is_null() {
                log::warn!("player ds split: no EGL surface for the second display (EGL {:#x}); both screens above for now", eglGetError());
                return false;
            }
            (l.display, l.surface, l.fresh) = (display as usize, surface as usize, true);
        }
        let (draw_surface, read_surface) = (eglGetCurrentSurface(EGL_DRAW), eglGetCurrentSurface(EGL_READ));
        let main_again = || {
            if eglMakeCurrent(display, draw_surface, read_surface, context) == 0 {
                log::warn!("player ds split: the main surface is not current again (EGL {:#x})", eglGetError());
                pocket_ui::hw_render::stop_lost_player();
            }
        };
        if eglMakeCurrent(display, l.surface as *mut _, l.surface as *mut _, context) == 0 {
            log::warn!("player ds split: the second display's surface can't be drawn (EGL {:#x}); both screens above for now", eglGetError());
            main_again();
            release_surface(l);
            return false;
        }
        if std::mem::take(&mut l.fresh) {
            // Never wait for the second display's refresh (see the module's note).
            if eglSwapInterval(display, 0) == 0 {
                log::warn!("player ds split: swap interval 0 refused (EGL {:#x})", eglGetError());
            }
        }
        draw(l.size);
        let swapped = eglSwapBuffers(display, l.surface as *mut _) != 0;
        let error = if swapped { 0 } else { eglGetError() };
        main_again();
        if !swapped {
            log::warn!("player ds split: the second display's frame was not shown (EGL {error:#x}); both screens above for now");
            release_surface(l);
        }
        swapped
    }
}

/// The split's state in the running player.
#[derive(Default)]
pub(super) struct Dual {
    /// The running core's id (`core_options::core_id`).
    pub core: String,
    /// The layout options as the split wants them (`ds_dual::Override`).
    pub options: pocket_ui::ds_dual::Override,
    /// Per-frame RetroPad filter while split (`ds_dual::SplitButtons`: R3 on DS, L3 on 3DS).
    pub buttons: pocket_ui::ds_dual::SplitButtons,
    /// The layout button turned the two screens round.
    pub swapped: bool,
    /// This frame's split, None for one screen.
    pub split: Option<pocket_ui::ds_dual::Split>,
    /// What the second display shows this frame: None draws it black (no split, a frame not stacked yet, or its
    /// surface not ready: `ds_dual::shown_split`).
    pub lower: Option<pocket_ui::ds_dual::Half>,
    /// The second surface (`ready`'s generation and size) this frame's split is for: a finger on another one (a late
    /// event of a surface that went) is no stylus.
    pub output: Option<(u64, (i32, i32))>,
    /// Tracks the last rendered lower-screen state so idle refreshes (`ticks == 0`) and duplicate frames skip
    /// redundant EGL surface switches and GPU draws.
    pub lower_present: super::player_lower_core::LowerPresentTracker,
}
