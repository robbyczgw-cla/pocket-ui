//! Android's second display in the handheld view (docs/ANDROID-DUAL-SCREEN.md): the console deck below the shelf on a
//! dual-screen handheld (AYN Thor, Retroid Pocket Duo, ...), in a `Presentation` (`SecondDisplay.java`).
//!
//! Java lists the displays (`nativeDisplays`, at the view's start and on every change Android reports) and shows or
//! dismisses the Presentation when asked (`secondShow`, `secondHide`); everything else is decided here, with the plain
//! rules of `pocket_ui::second_display`. The deck is the RG DS Plus's (`app_second_screen`, `app_console_deck`): the same
//! `Second`, painted into the Presentation's SurfaceView through a `NativeSurface` instead of a second winit window.
//!
//! The Presentation never takes the focus (`FLAG_NOT_FOCUSABLE`): the pad stays on the shelf. A tap on it acts as on the
//! RG DS Plus's lower screen (`second_touch`). A game start plays on the deck, then the built-in player takes over its panel
//! when the new window is ready. An external emulator gets both panels when it starts. One display (a phone, the Mini V2 on its own, a TV box): Java reports one line, nothing is made.

use super::{App, UserEvent};
use pocket_ui::second_display::{self as sd, Device, Pair, Plan};
use pocket_ui::second_screen::Power;
use std::cell::{Cell, RefCell};
use std::sync::Mutex;
use winit::event_loop::{ActiveEventLoop, EventLoopProxy};

/// The last table Java sent, with the device's names and the Activity's own display id.
static TABLE: Mutex<Option<(String, Device, i32)>> = Mutex::new(None);

/// The Presentation's surface: its window, size, a count that every new surface or loss moves on, and the Presentation
/// it belongs to (only that one empties it, `second_display::SurfaceSlot`).
static SLOT: Mutex<sd::SurfaceSlot<ndk::native_window::NativeWindow>> = Mutex::new(sd::SurfaceSlot::new());

/// Held while a frame goes into the Presentation's surface: Java's `surfaceDestroyed` waits for it, so no frame is
/// posted into a surface Android has taken back.
static PAINT: Mutex<()> = Mutex::new(());

/// Tracks the primary lower-display touch pointer on the JNI boundary (`second_display::TouchGate`).
static TOUCH_GATE: Mutex<sd::TouchGate> = Mutex::new(sd::TouchGate::new());

/// Where the event loop listens (set when the view is in front, `android_resumed`).
static PROXY: Mutex<Option<EventLoopProxy<UserEvent>>> = Mutex::new(None);

/// What Java said, for the event loop.
#[derive(Clone, Copy, Debug)]
pub(crate) enum Note {
    Displays,
    Surface,
    Touch(pocket_ui::touch::TouchEvent),
    /// Android took the touch back (`ACTION_CANCEL`): a drag on the Game box ends without a tap or a flick, a key below
    /// types nothing.
    TouchCancel,
    /// Android moved the pad's focus to another display's window (`SecondDisplay.focusLost`): the view still resumed or
    /// not, the deck shown or not.
    FocusLost { resumed: bool, deck: bool },
}

fn send(note: Note) {
    if let Some(proxy) = PROXY.lock().unwrap_or_else(|p| p.into_inner()).as_ref() {
        let _ = proxy.send_event(UserEvent::AndroidSecond(note));
    }
}

/// The deck's window on Android: no winit window, a size and a "paint again" mark (`android_second_frame` paints it).
pub(crate) struct Pane {
    /// The display the Presentation is on.
    pub(crate) display: i32,
    size: Cell<(u32, u32)>,
    dirty: Cell<bool>,
    /// `Slot::turn` of the surface the presenter paints into.
    turn: Cell<u64>,
}

impl Pane {
    pub(crate) fn request_redraw(&self) {
        self.dirty.set(true);
    }

    pub(crate) fn inner_size(&self) -> winit::dpi::PhysicalSize<u32> {
        let (w, h) = self.size.get();
        winit::dpi::PhysicalSize::new(w, h)
    }
}

/// The plan of now, kept on the event loop's thread.
#[derive(Default)]
struct State {
    pair: Option<Pair>,
    plan: Plan,
    /// The last log line (logged only when it changes).
    logged: String,
    /// What Java was last asked: the Presentation on this display, or none.
    asked: Option<Option<i32>>,
    /// The display the next game opens on, as Java was last told.
    game: Option<Option<i32>>,
    /// When the pad's focus was taken back (`second_display::reclaim`), the last `RECLAIM_WINDOW`'s.
    reclaims: Vec<std::time::Instant>,
}

thread_local! {
    static STATE: RefCell<State> = RefCell::new(State::default());
}

fn bridge(name: &str, args: &[&str]) -> String {
    pocket_ui::platform::android::strings(name, args).unwrap_or_else(|e| {
        log::warn!("second display: {name}: {e}");
        String::new()
    })
}

impl App {
    /// The view is in front: Java's notes reach this loop from now on, and the table Java sent as the Activity started
    /// (often before this) is read now.
    pub(crate) fn android_second_listen(&mut self) {
        *PROXY.lock().unwrap_or_else(|p| p.into_inner()) = Some(self.proxy.clone());
        self.android_second_displays();
    }

    /// Settings → Screen & sound → Lower screen, as it counts for the display that was found: a built-in panel follows
    /// `second_screen_on` (on unless switched off), a TV or add-on `second_screen_external` (off unless switched on).
    pub(crate) fn android_second_chosen(&self) -> bool {
        STATE.with(|s| s.borrow().pair.as_ref().map_or(self.second_screen_on, |p| sd::wanted(p, self.second_screen_on, self.second_screen_external)))
    }

    /// The row was pressed: the choice that counts for this display turns over, and the plan follows.
    pub(crate) fn android_second_toggle(&mut self) {
        let built_in = STATE.with(|s| s.borrow().pair.as_ref().is_none_or(|p| p.built_in));
        if built_in {
            self.second_screen_on = !self.second_screen_on;
        } else {
            self.second_screen_external = !self.second_screen_external;
        }
        self.android_second_displays();
    }

    /// The second display is a panel built into the handheld (the Duo's, the Thor's): a touch screen, where the search's
    /// keys go while it is typed (`app_lower_keys`). A TV or a monitor never is.
    pub(crate) fn android_second_built_in(&self) -> bool {
        STATE.with(|s| s.borrow().pair.as_ref().is_some_and(|p| p.built_in))
    }

    /// Sets the lower screen on/off state for the active Android display pair (built-in vs external) and updates the plan.
    pub(crate) fn android_second_set_on(&mut self, on: bool) {
        let built_in = STATE.with(|s| s.borrow().pair.as_ref().is_none_or(|p| p.built_in));
        if built_in {
            self.second_screen_on = on;
        } else {
            self.second_screen_external = on;
        }
        self.android_second_displays();
    }

    /// Java's news.
    pub(crate) fn android_second(&mut self, el: &ActiveEventLoop, note: Note) {
        match note {
            Note::Displays => self.android_second_displays(),
            Note::Surface => self.android_second_surface(),
            Note::Touch(t) => {
                // A tap below acts as on the RG DS Plus's lower screen; the shelf's own touches stay the shelf's.
                if let Some(why) = self.second_touch(el, t) {
                    self.touch_ignored(why);
                }
            }
            Note::TouchCancel => {
                self.lower_keys_cancel();
                self.box_spin_cancel(std::time::Instant::now());
            }
            Note::FocusLost { resumed, deck } => self.android_second_focus_lost(resumed, deck),
        }
    }

    /// Another display's window took the pad's focus while the view stayed in front (a launcher Android started on a
    /// display just plugged in, a maker's lower-screen app under the deck): the shelf takes it back, unless a game has it,
    /// nothing of ours covers that display, or it happened too often just now (`second_display::reclaim`).
    fn android_second_focus_lost(&mut self, resumed: bool, deck: bool) {
        let now = std::time::Instant::now();
        let game = self.running.is_some() || self.launch_at.is_some() || self.second.as_ref().is_some_and(|s| s.starting());
        let recent = STATE.with(|s| {
            let mut s = s.borrow_mut();
            s.reclaims.retain(|at| now.duration_since(*at) < sd::RECLAIM_WINDOW);
            s.reclaims.len()
        });
        match sd::reclaim(sd::FocusLoss { resumed, deck_shown: deck, game, recent }) {
            Ok(()) => {
                STATE.with(|s| s.borrow_mut().reclaims.push(now));
                log::info!("second display: another display's window took the pad's focus, the shelf takes it back");
                let said = bridge("secondReclaim", &[]);
                if !said.is_empty() {
                    log::warn!("second display: focus not taken back: {said}");
                }
            }
            Err(why) => log::info!("second display: another display's window has the pad's focus, left there: {why}"),
        }
    }

    /// A new table (or a new choice in Settings): the second display is found again and the deck made or let go.
    pub(crate) fn android_second_displays(&mut self) {
        let Some((table, device, own_display)) = TABLE.lock().unwrap_or_else(|p| p.into_inner()).clone() else { return };
        let panels = sd::parse(&table);
        let pair = sd::pick_for(&panels, &device, own_display);
        pocket_ui::device::set_android_second_display(pair.is_some());
        // The deck's type in the lower panel's own millimetres (the Duo's 4.5" 1280x960 is coarser than its upper panel).
        pocket_ui::type_scale::set_second_ppi(pair.as_ref().and_then(|p| p.other.ppi()));
        let on = pair.as_ref().is_some_and(|p| sd::wanted(p, self.second_screen_on, self.second_screen_external));
        sd::set_play_on_available(sd::offers_play_on_for(pair.as_ref(), on));
        // Settings › Screen & sound › While playing: only for a built-in panel with Lower screen on.
        sd::set_lower_play_available(sd::lower_play_for(pair.as_ref(), on));
        let plan = sd::plan(pair.as_ref(), on);
        // Auto-Dock mode on Android: strictly `!pair.built_in && pair.place == Place::Beside && !self.second_screen_external`,
        // so built-in dual-screen handhelds (Retroid Pocket Duo, AYN Thor, Anbernic RG DS Plus) and clamped add-ons
        // (`Place::Above`) NEVER trigger TV Dock Mode.
        let dock_tv = pair.as_ref().and_then(|p| pocket_ui::dock_mode::TvDisplay::from_android_pair(p, self.second_screen_external));
        pocket_ui::type_scale::set_external_output(dock_tv.is_some());
        self.apply_dock_transition(dock_tv);
        let mut line = sd::log_line(&panels, &device, pair.as_ref(), plan);
        if own_display >= 0 && own_display != sd::DEFAULT {
            line.push_str(&format!(" (own display {own_display})"));
        }
        STATE.with(|s| {
            let mut s = s.borrow_mut();
            if s.logged != line {
                log::info!("{line}");
                s.logged = line;
            }
            s.pair = pair;
            s.plan = plan;
        });
        match plan.deck {
            Some(id) if self.second.as_ref().is_some_and(|sec| sec.window.display == id) => {}
            Some(id) => {
                // A deck on another display than before: the old one goes first (Java dismisses it on the next show).
                self.second = None;
                STATE.with(|s| s.borrow_mut().asked = None);
                let pane = Pane { display: id, size: Cell::new((0, 0)), dirty: Cell::new(true), turn: Cell::new(u64::MAX) };
                self.second_make(pane, pocket_ui::frame::Presenter::empty());
                log::info!("second display: the deck goes on display {id}");
            }
            None => {
                if self.second.take().is_some() {
                    log::info!("second display: no deck");
                }
            }
        }
        // The power follows at once (`second_screen_tick` asks again with every change of the game or the shelf).
        let power = self.second.as_ref().map_or(Power::Off, |s| s.power);
        self.android_second_power(power, true);
        self.request_redraw();
    }

    /// The deck's power, as `second_screen_tick` decides it: Lit shows the Presentation, Off and Emulator dismiss it (the
    /// emulator has both displays then). Java is asked only on a change, or always with `again`.
    pub(crate) fn android_second_power(&mut self, power: Power, again: bool) {
        let want = match (&self.second, power) {
            (Some(sec), Power::Lit) => Some(sec.window.display),
            _ => None,
        };
        let changed = STATE.with(|s| {
            let mut s = s.borrow_mut();
            let changed = again || s.asked != Some(want);
            s.asked = Some(want);
            changed
        });
        if !changed {
            return;
        }
        match want {
            Some(id) => {
                let said = bridge("secondShow", &[&id.to_string()]);
                if !said.is_empty() {
                    log::warn!("second display: the deck didn't open on display {id}: {said}");
                }
            }
            None => {
                bridge("secondHide", &[]);
            }
        }
    }

    /// The game about to start (its system, its ROM, whether our player runs it): Java opens it on the display chosen
    /// by `second_display::launch_targets` (respecting `Play on: Top screen / Lower screen` for single-screen systems,
    /// while DS, 3DS and GBA DS always keep split-screen behaviour). A game of our player running on the top display
    /// gets the lower display (`PlayerSecond`); one launched on the lower display leaves `PlayerSecond` off so the game
    /// owns that panel natively while the shelf keeps the top display dark.
    pub(crate) fn android_second_game(&mut self, system: &str, core: &str, path: &std::path::Path, name: &str, hosted: bool) -> Option<(std::path::PathBuf, Vec<u8>)> {
        let on = self.android_second_chosen();
        let play_on = sd::read_play_on(&self.data_dir, system, Some(path));
        let play = self.lower_play;
        let targets = STATE.with(|s| sd::launch_targets(s.borrow().pair.as_ref(), on, system, core, hosted, play_on, play));
        let game = targets.game;
        let changed = STATE.with(|s| {
            let mut s = s.borrow_mut();
            let changed = s.game != Some(game);
            s.game = Some(game);
            changed
        });
        if changed {
            bridge("secondGame", &[&game.unwrap_or(-1).to_string()]);
        }
        // Prepare `PlayerSecond` both for normal top-screen launches (`targets.player_lower`) and as a ready fallback
        // (`targets.fallback_player_lower`) when a lower-screen launch is rejected by Android and falls back to top.
        // Secondary dark mode is NOT armed here: `HandheldActivity.startGame` reports the actual launch route once
        // `startActivity` succeeds or falls back (`nativeLaunchRoute`).
        let lower = targets.player_lower.or(targets.fallback_player_lower);
        let dual = pocket_ui::ds_dual::supports(system, core);
        // Only paint a `PUILOW04` deck file when the lower mode actually displays one (single-screen PauseDeck stays
        // pure OLED black), and hand the bytes back so the launch-prep worker writes flash off the UI thread.
        let pending_write = match lower {
            Some((id, mode)) if mode.needs_picture(dual) => self.android_second_pause_picture_bytes(id, path, dual),
            _ => None,
        };
        let picture = pending_write
            .as_ref()
            .map(|(file, _)| file.to_string_lossy().into_owned())
            .unwrap_or_default();
        // While playing shows the desk or the game's reading: what it has on the card, handed over with the start (empty
        // for black while playing, so a game never carries an earlier one's). A map ScreenScraper lists is fetched
        // meanwhile on a thread of its own, for the next start.
        let reading = match lower {
            Some((_, pocket_ui::lower_deck::Mode::PlayDeck | pocket_ui::lower_deck::Mode::PlayManual)) => {
                self.lower_map_fetch(system, path);
                self.lower_reading(system, path, name)
            }
            _ => pocket_ui::lower_reading::Reading::default(),
        };
        let mut args: Vec<String> = reading.strings().iter().map(|(_, v)| v.to_string()).collect();
        args.extend(reading.colours().iter().map(|c| c.to_string()));
        args.push(pocket_ui::lower_reading::labels().join("\n"));
        let said = bridge("secondPlayerReading", &args.iter().map(String::as_str).collect::<Vec<_>>());
        if !said.is_empty() {
            log::warn!("second display: the lower screen's reading wasn't handed over: {said}");
        }
        let (id, mode) = lower.map_or((-1, ""), |(id, m)| (id, m.name()));
        bridge("secondPlayer", &[&id.to_string(), mode, &picture]);
        pending_write
    }

    /// Paints the paused deck of the game at `path` at the size of display `id` and returns `(target_path, bytes)` so
    /// the launch worker can write the 17 MiB file asynchronously off the UI thread.
    fn android_second_pause_picture_bytes(&mut self, id: i32, path: &std::path::Path, ds: bool) -> Option<(std::path::PathBuf, Vec<u8>)> {
        let surface = self.second.as_ref().filter(|s| s.window.display == id).map(|s| s.window.size.get());
        let listed = STATE.with(|s| s.borrow().pair.as_ref().filter(|p| p.other.id == id).map(|p| (p.other.w, p.other.h)));
        let (w, h) = surface.filter(|(w, h)| *w > 0 && *h > 0).or(listed).filter(|(w, h)| *w > 0 && *h > 0)?;
        let bytes = self.second_pause_picture(path, w, h, ds);
        let file = pocket_ui::platform::android::data_dir().join(pocket_ui::lower_deck::PICTURE);
        Some((file, bytes))
    }

    /// True while the Presentation currently holds a live `NativeWindow` with non-zero dimensions.
    pub(crate) fn android_second_has_surface(&self) -> bool {
        SLOT.lock().unwrap_or_else(|p| p.into_inner()).shows()
    }

    /// The Presentation's surface came, changed or went: the presenter paints into the new one.
    fn android_second_surface(&mut self) {
        let Some(sec) = self.second.as_mut() else { return };
        let slot = SLOT.lock().unwrap_or_else(|p| p.into_inner());
        if slot.turn == sec.window.turn.get() {
            return;
        }
        let slot_window = slot.window.clone();
        let slot_size = slot.size;
        let slot_turn = slot.turn;
        drop(slot);
        // The shelf's system cases show their console while the deck has no picture (`case_console_shown`): repaint.
        self.request_redraw();
        let Some(sec) = self.second.as_mut() else { return };
        sec.window.turn.set(slot_turn);
        sec.window.size.set(slot_size);
        sec.surface = pocket_ui::frame::Presenter::empty();
        if let Some(window) = slot_window {
            if sec.eject_wait_surface {
                sec.eject_wait_surface = false;
                if let Some((_, cozy)) = sec.eject {
                    sec.eject = Some((std::time::Instant::now(), cozy));
                }
            }
            sec.surface.set_factory(move || Ok(pocket_ui::native_surface::NativeSurface::from_window(window.clone())));
            sec.window.request_redraw();
            log::info!("second display: surface {}x{}", slot_size.0, slot_size.1);
            self.lower_keys_tick();
        } else {
            // Surface lost: halt any in-flight 3D box spin so 60 Hz wakeups stop, cancel any pressed lower key,
            // and let search immediately fall back to the upper on-screen keyboard.
            self.box_spin.spin.stop_for_surface_loss();
            self.lower_keys_cancel();
            self.lower_keys_tick();
        }
    }

    /// A frame of the deck when one was asked for (`Pane::request_redraw`), from `about_to_wait`. None while the surface
    /// isn't there or a newer one is on its way.
    pub(crate) fn android_second_frame(&mut self) {
        let Some(sec) = self.second.as_ref() else { return };
        if !sec.window.dirty.get() {
            return;
        }
        let _painting = PAINT.lock().unwrap_or_else(|p| p.into_inner());
        {
            let slot = SLOT.lock().unwrap_or_else(|p| p.into_inner());
            if slot.window.is_none() || slot.turn != sec.window.turn.get() {
                return;
            }
        }
        sec.window.dirty.set(false);
        self.draw_second();
    }
}

fn jstring(env: &mut jni::Env, s: &jni::objects::JString) -> String {
    s.try_to_string(env).unwrap_or_default()
}

/// `SecondDisplay.report`: the displays (`second_display::parse`'s table), the device's names, the QA override and the
/// Activity's own display id.
#[no_mangle]
pub extern "system" fn Java_xyz_pocketui_app_SecondDisplay_nativeDisplays<'local>(
    mut env: jni::EnvUnowned<'local>, _: jni::objects::JClass<'local>, table: jni::objects::JString<'local>,
    make: jni::objects::JString<'local>, model: jni::objects::JString<'local>, force: jni::objects::JString<'local>,
    own_display: jni::sys::jint,
) {
    let (table, device) = env
        .with_env(|env| {
            Ok::<_, jni::errors::Error>((
                jstring(env, &table),
                Device { manufacturer: jstring(env, &make), model: jstring(env, &model), force: jstring(env, &force) },
            ))
        })
        .resolve::<jni::errors::LogErrorAndDefault>();
    *TABLE.lock().unwrap_or_else(|p| p.into_inner()) = Some((table, device, own_display));
    send(Note::Displays);
}

/// Presentation `presentation`'s SurfaceView has a surface of `w` x `h` (`surfaceChanged`, every change of size too).
/// A late one of an earlier Presentation changes nothing.
#[no_mangle]
pub extern "system" fn Java_xyz_pocketui_app_SecondDisplay_nativeSurface(
    env: *mut jni::sys::JNIEnv, _: jni::sys::jclass, surface: jni::sys::jobject, w: jni::sys::jint, h: jni::sys::jint,
    presentation: jni::sys::jint,
) {
    // SAFETY: Java calls this with its own env and a live android.view.Surface; the window takes a reference of its own.
    let window = unsafe { ndk::native_window::NativeWindow::from_surface(env.cast(), surface.cast()) };
    let changed = {
        let _painting = PAINT.lock().unwrap_or_else(|p| p.into_inner());
        let mut slot = SLOT.lock().unwrap_or_else(|p| p.into_inner());
        slot.changed(presentation.max(0) as u64, window, (w.max(0) as u32, h.max(0) as u32))
    };
    if changed {
        send(Note::Surface);
    } else {
        log::info!("second display: a late surface of an earlier deck window was ignored");
    }
}

/// Presentation `presentation`'s surface goes (`surfaceDestroyed`): a frame being painted ends first, then nothing paints
/// into it. Only the Presentation that holds the slot empties it: an earlier one's late destroy leaves the new surface.
#[no_mangle]
pub extern "system" fn Java_xyz_pocketui_app_SecondDisplay_nativeSurfaceGone(_: *mut jni::sys::JNIEnv, _: jni::sys::jclass, presentation: jni::sys::jint) {
    let gone = {
        let _painting = PAINT.lock().unwrap_or_else(|p| p.into_inner());
        SLOT.lock().unwrap_or_else(|p| p.into_inner()).gone(presentation.max(0) as u64)
    };
    if gone {
        TOUCH_GATE.lock().unwrap_or_else(|p| p.into_inner()).reset();
        send(Note::Surface);
    }
}

/// Android moved the pad's focus to another display's window (`SecondDisplay.focusLost`).
#[no_mangle]
pub extern "system" fn Java_xyz_pocketui_app_SecondDisplay_nativeFocusLost(
    _: *mut jni::sys::JNIEnv, _: jni::sys::jclass, resumed: jni::sys::jboolean, deck: jni::sys::jboolean,
) {
    send(Note::FocusLost { resumed: (resumed as u8) != 0, deck: (deck as u8) != 0 });
}

/// A touch on the Presentation: `MotionEvent`'s action (0 down, 1 up, 2 move, 3 cancel, 5 pointer down, 6 pointer up)
/// with `pointer_id` at a fraction of its width and height.
#[no_mangle]
pub extern "system" fn Java_xyz_pocketui_app_SecondDisplay_nativeTouch(
    _: *mut jni::sys::JNIEnv, _: jni::sys::jclass, action: jni::sys::jint, pointer_id: jni::sys::jint,
    x: jni::sys::jfloat, y: jni::sys::jfloat,
) {
    let out = TOUCH_GATE.lock().unwrap_or_else(|p| p.into_inner()).step(action, pointer_id, x, y);
    match out {
        Some(sd::TouchOut::Touch { phase, x, y }) => {
            let phase = match phase {
                sd::TouchPhase::Down => pocket_ui::touch::Phase::Down,
                sd::TouchPhase::Move => pocket_ui::touch::Phase::Move,
                sd::TouchPhase::Up => pocket_ui::touch::Phase::Up,
            };
            send(Note::Touch(pocket_ui::touch::TouchEvent { phase, x, y }));
        }
        // Cancel (Android took the touch back) is no lift: a lift would be a tap where the finger went down. A drag on the
        // Game box ends where it is (`App::box_spin_cancel`); the next touch's down starts afresh (`touch::Recognizer`).
        Some(sd::TouchOut::Cancel) => send(Note::TouchCancel),
        None => {}
    }
}
