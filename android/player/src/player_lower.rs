//! The lower display of a dual-screen handheld during a game of ours (`pocket_ui::lower_deck`, `PlayerSecond.java`):
//! after each frame Java asks what it shows (while playing black, the calm desk or the game's reading as While playing
//! says; the paused deck under the pause menu, its Continue pill on the menu's main page), and a tap there goes on with
//! the game when it hit Continue. Taps on the desk or the reading while playing stay Java's: they never come here, and
//! `nativeLowerTap` acts only under the pause menu's main page anyway. All on the GL thread, as the player itself.
//!
//! While a one-screen game plays, the companion's home is the companion deck (`pocket_ui::companion_deck`): disk slot
//! and achievement checks plus software painting run asynchronously on the dedicated `pocket-companion` worker thread
//! (`player_lower_core`) with reusable pixel buffers and dirty-flag gating, keeping the game GL thread free of disk I/O,
//! 8+ MiB allocations, and CPU rendering stalls.

use super::{
    player_lower_core::{now_secs, CompanionInputs, CompanionState, PictureSlot},
    Menu, PLAYER,
};
use jni::{
    errors::LogErrorAndDefault,
    objects::{JClass, JIntArray, JObject, JString},
    sys::{jfloat, jint, jlong},
    EnvUnowned,
};
use pocket_ui::{
    companion_deck::{self as deck, Decision, Page},
    lower_deck::LowerDeck,
};
use std::{
    cell::RefCell,
    path::PathBuf,
    sync::{atomic::AtomicU64, mpsc, Arc, Mutex, OnceLock},
};

/// Single background IO worker for debounced Schema v2 guide bookmarks sent from `LowerManualView`.
/// Keeps both the Android UI thread and the player GL thread 100% free of disk I/O.
static BOOKMARK_WRITER: OnceLock<Mutex<mpsc::Sender<(PathBuf, String, PathBuf, String)>>> = OnceLock::new();

fn bookmark_writer() -> &'static Mutex<mpsc::Sender<(PathBuf, String, PathBuf, String)>> {
    BOOKMARK_WRITER.get_or_init(|| {
        let (tx, rx) = mpsc::channel::<(PathBuf, String, PathBuf, String)>();
        let _ = std::thread::Builder::new().name("guide-bookmark-io".into()).spawn(move || {
            while let Ok(mut job) = rx.recv() {
                // Coalesce back-to-back updates for the same game so rapid bursts perform one atomic write.
                while let Ok(newer) = rx.try_recv() {
                    if newer.1 == job.1 && newer.2 == job.2 {
                        job = newer;
                    } else {
                        let (data_dir, sys, rom, json) = job;
                        if let Err(err) = pocket_ui::guide_bookmark::apply_bookmark_json(&data_dir, &sys, &rom, &json) {
                            log::warn!("lower display: failed to save guide bookmark: {err}");
                        }
                        job = newer;
                    }
                }
                let (data_dir, sys, rom, json) = job;
                if let Err(err) = pocket_ui::guide_bookmark::apply_bookmark_json(&data_dir, &sys, &rom, &json) {
                    log::warn!("lower display: failed to save guide bookmark: {err}");
                }
            }
        });
        Mutex::new(tx)
    })
}

thread_local! {
    static LOWER: RefCell<Option<LowerDeck>> = const { RefCell::new(None) };
    static COMPANION: RefCell<Option<CompanionState>> = const { RefCell::new(None) };
}

/// Shared picture handoff + reusable pixel buffer pool between the companion worker thread and Java's reader thread.
static PICTURES: OnceLock<Arc<Mutex<PictureSlot>>> = OnceLock::new();

/// The companion deck's pictures are numbered as they are painted, over the whole session (a new window's deck goes on
/// counting): Java hands the number of the picture on the panel back with a tap, and a tap on any but the last one
/// does nothing (`companion_deck::tap`).
static GENERATION: OnceLock<Arc<AtomicU64>> = OnceLock::new();

fn pictures() -> Arc<Mutex<PictureSlot>> {
    Arc::clone(PICTURES.get_or_init(|| Arc::new(Mutex::new(PictureSlot::default()))))
}

fn generation() -> Arc<AtomicU64> {
    Arc::clone(GENERATION.get_or_init(|| Arc::new(AtomicU64::new(0))))
}

/// `nativeLowerState`'s bit: the companion deck has a new picture (`nativeCompanionPixels`).
const COMPANION_CHANGED: i32 = 0x20;
/// `nativeCompanionTap`'s answers Java acts on.
const TAP_READING: jint = 2;
const TAP_SCREEN_OFF: jint = 3;

fn companion_inputs(p: &super::Player) -> CompanionInputs<'_> {
    let (fast_forward, muted, base, title) = p.companion_state();
    CompanionInputs {
        fast_forward,
        muted,
        base,
        title,
        no_states: p.companion_no_states(),
        trophies_file: p.companion_trophies_file(),
    }
}

/// Drops the GL thread's lower-deck state when the player session ends and releases cached pixel buffers.
pub(super) fn clear() {
    LOWER.with(|l| {
        l.borrow_mut().take();
    });
    COMPANION.with(|c| {
        c.borrow_mut().take();
    });
    if let Some(slot) = PICTURES.get() {
        slot.lock().unwrap_or_else(|e| e.into_inner()).clear();
    }
}

/// After a frame, while the game plays and the companion is up: drains completed worker pictures and schedules
/// off-thread dirty/disk checks without touching disk or painting on the GL thread. True when Java should take the
/// new picture.
fn companion_tick(paused: bool) -> bool {
    COMPANION.with(|c| {
        let mut c = c.borrow_mut();
        let Some(comp) = c.as_mut() else { return false };
        PLAYER.with(|p| {
            let p = p.borrow();
            let inputs = p.as_ref().filter(|p| !p.paused).map(companion_inputs);
            comp.tick(paused, inputs)
        })
    })
}

/// The game's lower display: the mode the view chose and the header of the paused deck's file it wrote (only the header
/// is read here, `LowerDeck::open` reading exactly the format's header; Java shows the pixels).
#[no_mangle]
pub extern "system" fn Java_xyz_pocketui_app_PlayerActivity_nativeLowerOpen(mut env: EnvUnowned, _: JObject, mode: JString, picture: JString) {
    let (mode, picture) = env
        .with_env(|env| Ok::<_, jni::errors::Error>((super::string(env, &mode), super::string(env, &picture))))
        .resolve::<LogErrorAndDefault>();
    let Some(lower) = LowerDeck::open(&mode, std::path::Path::new(&picture)) else { return };
    if !picture.is_empty() && lower.missing_picture() {
        log::warn!("lower display: no paused deck in {picture:?}, black under the pause");
    }
    LOWER.with(|l| *l.borrow_mut() = Some(lower));
}

/// After a frame: what the lower display shows now (`lower_deck::Shows::code`, with `lower_deck::SLOTS_CHANGED` when the
/// slots it shows changed and `lower_deck::PAUSED` while the pause menu is open above), or -1 when that is as before.
#[no_mangle]
pub extern "system" fn Java_xyz_pocketui_app_PlayerActivity_nativeLowerState(_: EnvUnowned, _: JObject) -> jint {
    // The slots' folder only under the DS split pause (nothing is read or copied while playing or on single-screen pause).
    let (paused, main_page, ds_split, base) = PLAYER.with(|p| {
        p.borrow().as_ref().map_or((false, false, false, None), |p| {
            let ds_split = p.dual_split_active();
            (p.paused, p.menu == Menu::Pause, ds_split, (p.paused && ds_split).then(|| p.base.clone()))
        })
    });
    let code = LOWER.with(|l| {
        l.borrow_mut().as_mut().map_or(-1, |l| {
            l.state(paused, main_page, ds_split, || base.as_deref().map_or(0, pocket_ui::lower_deck::slot_fingerprint))
        })
    });
    // The companion deck stays up for one-screen companion modes (frozen while paused, live while playing).
    let playing = LOWER.with(|l| l.borrow().as_ref().map(|l| l.shows()));
    if !playing.is_some_and(|s| s.while_playing()) || !companion_tick(paused) {
        return code;
    }
    let paused_bit = if paused { pocket_ui::lower_deck::PAUSED } else { 0 };
    let shows = if code < 0 { playing.map_or(0, |s| s.code()) | paused_bit } else { code };
    shows | COMPANION_CHANGED
}

/// The companion deck came up (or its window changed size) on a lower panel of `w` x `h` pixels, `xdpi`/`ydpi`/`dpi` as
/// Android measures it, with `reading` the first of the game's reading tabs (`LowerManualPager`: Manual 0, Map 1, Box 2,
/// Guide 3; -1 none). Never for a DS, 3DS or GBA DS game: their second screen is the game's. GL thread.
#[no_mangle]
pub extern "system" fn Java_xyz_pocketui_app_PlayerSecond_nativeCompanionOpen(_: EnvUnowned, _: JClass, w: jint, h: jint, xdpi: jfloat, ydpi: jfloat, dpi: jint, reading: jint) {
    let one_screen = PLAYER.with(|p| p.borrow().as_ref().is_some_and(|p| !pocket_ui::ds_dual::is_dual_system(&p.system) && !p.dual_split_active()));
    if !one_screen || w <= 0 || h <= 0 {
        return;
    }
    let size = (w as u32, h as u32);
    let ppi = pocket_ui::type_scale::android_ppi_from(xdpi, ydpi, dpi as f32, size);
    let reading = deck::Reading::from_tab(reading);
    COMPANION.with(|c| {
        let mut c = c.borrow_mut();
        let comp = c.get_or_insert_with(|| {
            log::info!("lower display: companion deck {w}x{h} ppi {ppi:?}");
            CompanionState::new(size, ppi, dpi as f32, pictures(), generation())
        });
        comp.reconfigure(size, ppi, dpi as f32, reading);
    });
}

/// The companion deck's picture as last painted: width, height, its generation (high and low 32 bits), then the
/// pixels; null before the first. Recycles the pixel buffer back into `PICTURES` immediately after the JNI copy.
#[no_mangle]
pub extern "system" fn Java_xyz_pocketui_app_PlayerSecond_nativeCompanionPixels<'local>(mut env: EnvUnowned<'local>, _: JClass<'local>) -> JIntArray<'local> {
    let Some(slot) = PICTURES.get() else { return JIntArray::default() };
    let Some(frame) = slot.lock().unwrap_or_else(|e| e.into_inner()).take_pending() else {
        return JIntArray::default();
    };
    let (w, h, generation, px) = (frame.width, frame.height, frame.generation, frame.pixels);
    let array = env
        .with_env(|env| {
            let out = env.new_int_array(px.len() + 4)?;
            out.set_region(env, 0, &[w as jint, h as jint, (generation >> 32) as u32 as jint, generation as u32 as jint])?;
            // SAFETY of the cast: u32 and i32 have one layout; Java reads the same bits as ARGB.
            let ints: &[jint] = unsafe { std::slice::from_raw_parts(px.as_ptr() as *const jint, px.len()) };
            out.set_region(env, 4, ints)?;
            Ok::<_, jni::errors::Error>(out)
        })
        .resolve::<LogErrorAndDefault>();
    slot.lock().unwrap_or_else(|e| e.into_inner()).recycle(px);
    array
}

/// A finger lifted on the companion deck at (`x`, `y`), the picture's own pixels, on the picture of generation
/// `generation` (the one on the panel): what is there acts (`companion_deck::tap`) through the player's own functions,
/// and the deck shows what they said; a tap on an older picture does nothing. Answers what Java does itself: 2 open the
/// game's reading, 3 Screen off; 0 else. GL thread.
#[no_mangle]
pub extern "system" fn Java_xyz_pocketui_app_PlayerSecond_nativeCompanionTap(_: EnvUnowned, _: JClass, generation: jlong, x: jfloat, y: jfloat) -> jint {
    use deck::Action;
    COMPANION.with(|c| {
        let mut c = c.borrow_mut();
        let Some(comp) = c.as_mut() else { return 0 };
        comp.poll_completed();
        PLAYER.with(|slot| {
            let mut slot = slot.borrow_mut();
            let Some(p) = slot.as_mut() else { return 0 };
            if p.paused {
                return 0;
            }
            let now = comp.now_ms();
            let Some((hit, decision)) = deck::tap(&mut comp.model, &comp.layout, comp.painted, generation as u64, (x, y), p.companion_state().2, now) else {
                if generation as u64 != comp.painted {
                    log::info!("lower display: companion tap on picture {generation}, {} is newer: nothing", comp.painted);
                }
                return 0;
            };
            log::info!("lower display: companion {hit:?} -> {decision:?}");
            // The cards may have been read again for this tap: "saved ... ago" counts from now.
            comp.model.now_secs = now_secs();
            if !matches!(decision, Decision::Arm(_)) {
                comp.model.armed = None;
            }
            comp.mark_dirty();
            let mut check_disk = false;
            let answer = match decision {
                Decision::Act(action) => {
                    let said = match action {
                        Action::Save(i, print) => p.companion_save(i, print),
                        Action::Load(i, print) => p.companion_load(i, print),
                        Action::FastForward => Ok(if p.companion_fast_forward() { "Fast-forward on" } else { "Fast-forward off" }.into()),
                        Action::Screenshot => p.companion_screenshot(),
                        Action::Mute => Ok(if p.companion_mute() { "Game sound off" } else { "Game sound on" }.into()),
                        Action::PauseMenu => {
                            p.companion_pause();
                            Ok(String::new())
                        }
                    };
                    p.core.frontend_current();
                    comp.invalidate_slots();
                    check_disk = true;
                    comp.say(said.unwrap_or_else(|e| e));
                    0
                }
                Decision::Arm(a) => {
                    comp.model.armed = Some(a);
                    // The tap may have discovered a new save since the worker last read the cards.
                    check_disk = true;
                    0
                }
                Decision::Refuse(why) => {
                    comp.say(why);
                    0
                }
                Decision::Show(page) => {
                    comp.model.page = page;
                    if page == Page::Achievements {
                        // The session writes its list now (no request: from what it holds).
                        p.companion_ask_achievements();
                        comp.invalidate_look();
                        check_disk = true;
                    }
                    0
                }
                Decision::Scroll(by) => {
                    comp.model.trophy_top = deck::scrolled(&comp.model, by, comp.layout.page_rows);
                    0
                }
                Decision::Reading => TAP_READING,
                Decision::ScreenOff => TAP_SCREEN_OFF,
                Decision::Nothing => 0,
            };
            // Schedule the updated picture on the companion worker immediately (zero GL thread stall);
            // Java picks it up via `nativeLowerState` on the next frame once ready.
            comp.schedule_now(companion_inputs(p), check_disk);
            answer
        })
    })
}

/// The companion went (its window closed). GL thread.
#[no_mangle]
pub extern "system" fn Java_xyz_pocketui_app_PlayerSecond_nativeCompanionClose(_: EnvUnowned, _: JClass) {
    COMPANION.with(|c| {
        c.borrow_mut().take();
    });
    if let Some(slot) = PICTURES.get() {
        slot.lock().unwrap_or_else(|e| e.into_inner()).clear();
    }
}

/// Persists a debounced Schema v2 reading bookmark from Android's `LowerManualView` asynchronously on the
/// dedicated `guide-bookmark-io` thread (zero GL or UI thread disk I/O). `game_key` is `"<system>\n<rom_path>"`.
#[no_mangle]
pub extern "system" fn Java_xyz_pocketui_app_PlayerSecond_nativeSaveGuideBookmark(
    mut env: EnvUnowned,
    _: JClass,
    game_key: JString,
    bookmark_json: JString,
) {
    let (key, json) = env
        .with_env(|env| Ok::<_, jni::errors::Error>((super::string(env, &game_key), super::string(env, &bookmark_json))))
        .resolve::<LogErrorAndDefault>();
    let Some((system, rom)) = key.split_once('\n') else { return };
    if system.is_empty() || rom.is_empty() || json.trim().is_empty() {
        return;
    }
    let data_dir = pocket_ui::platform::data_dir();
    if let Ok(tx) = bookmark_writer().lock() {
        let _ = tx.send((data_dir, system.to_string(), PathBuf::from(rom), json));
    }
}

/// The first four slots for the paused deck (`lower_deck::slot_snapshot`): their fingerprint, then a line each, the
/// path of its saved picture, "-" for a save without one, empty for an empty slot. Java reads the pictures, puts them
/// into the slots' places as one snapshot and hands the fingerprint back with a tap.
#[no_mangle]
pub extern "system" fn Java_xyz_pocketui_app_PlayerActivity_nativeLowerSlots<'local>(mut env: EnvUnowned<'local>, _: JObject<'local>) -> JString<'local> {
    let lines = PLAYER.with(|p| p.borrow().as_ref().map(|p| pocket_ui::lower_deck::slot_snapshot(&p.base)).unwrap_or_default());
    env.with_env(|env| env.new_string(lines)).resolve::<LogErrorAndDefault>()
}

/// A tap on the lower display at (`x`, `y`), fractions of the picture (`lower_deck::tapped`): Continue goes on with the
/// game as the menu's Continue does; a slot loads (it holds a save) or saves into it (it is empty) as the menu's Load and
/// Save on that slot do, refusals and all, when the slots are still those Java showed (`slots`, their fingerprint:
/// `lower_deck::slot_tap`); Swap screens turns a split DS game's screens round as its layout button does. Only under the
/// menu's main page, as the deck shows the controls only there. Whatever it did, the frontend's context is current
/// again afterwards (a slot's state or Swap's options may have made the core's current).
#[no_mangle]
pub extern "system" fn Java_xyz_pocketui_app_PlayerActivity_nativeLowerTap(_: EnvUnowned, _: JObject, x: jfloat, y: jfloat, slots: jlong) -> jint {
    use pocket_ui::lower_deck::{tapped, Tap};
    let split = PLAYER.with(|p| p.borrow().as_ref().is_some_and(|p| p.dual_split_active()));
    let Some(tap) = LOWER.with(|l| l.borrow().as_ref().and_then(|l| l.tap_at(x, y, split))) else { return tapped::NOTHING };
    PLAYER.with(|slot| {
        let mut slot = slot.borrow_mut();
        let Some(p) = slot.as_mut() else { return tapped::NOTHING };
        if !p.paused || p.menu != Menu::Pause || p.recovery_required {
            return tapped::NOTHING;
        }
        let result = match tap {
            Tap::Continue => {
                log::info!("lower display: Continue tapped");
                p.pause(false);
                tapped::CONTINUED
            }
            Tap::Slot(i) => p.lower_slot_tap(i, slots as u64),
            Tap::Swap => {
                log::info!("lower display: Swap screens tapped");
                if p.swap_screens() { tapped::SWAPPED } else { tapped::NOTHING }
            }
        };
        p.core.frontend_current();
        result
    })
}
