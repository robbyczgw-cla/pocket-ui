//! The lower display of a dual-screen handheld during a game of ours (`pocket_ui::lower_deck`, `PlayerSecond.java`):
//! after each frame Java asks what it shows (while playing black, the calm desk or the game's reading as While playing
//! says; the paused deck under the pause menu, its Continue pill on the menu's main page), and a tap there goes on with
//! the game when it hit Continue. Taps on the desk or the reading while playing stay Java's: they never come here, and
//! `nativeLowerTap` acts only under the pause menu's main page anyway. All on the GL thread, as the player itself.
//!
//! While a one-screen game plays, the companion's home is the companion deck (`pocket_ui::companion_deck`): painted here
//! on the GL thread whenever what it shows changed (never every frame), handed to Java as pixels (`nativeCompanionPixels`,
//! any thread), and its taps act through the player's own functions (`nativeCompanionTap`).

use super::{Menu, PLAYER};
use jni::{
    errors::LogErrorAndDefault,
    objects::{JClass, JIntArray, JObject, JString},
    sys::{jfloat, jint, jlong},
    EnvUnowned,
};
use pocket_ui::{
    companion_deck::{self as deck, Decision, Model, Page},
    lower_deck::LowerDeck,
};
use std::{
    cell::RefCell,
    sync::{
        atomic::{AtomicU64, Ordering},
        Mutex,
    },
    time::{Duration, Instant},
};

thread_local! {
    static LOWER: RefCell<Option<LowerDeck>> = const { RefCell::new(None) };
    static COMPANION: RefCell<Option<Companion>> = const { RefCell::new(None) };
}

/// The companion deck's last picture for Java: width, height, its generation and pixels (0xAARRGGBB). Written on the GL
/// thread, taken by Java's reader thread.
static PICTURE: Mutex<Option<(u32, u32, u64, Vec<u32>)>> = Mutex::new(None);

/// The companion deck's pictures are numbered as they are painted, over the whole session (a new window's deck goes on
/// counting): Java hands the number of the picture on the panel back with a tap, and a tap on any but the last one
/// does nothing (`companion_deck::tap`).
static GENERATION: AtomicU64 = AtomicU64::new(0);

/// `nativeLowerState`'s bit: the companion deck has a new picture (`nativeCompanionPixels`).
const COMPANION_CHANGED: i32 = 0x20;
/// `nativeCompanionTap`'s answers Java acts on.
const TAP_READING: jint = 2;
const TAP_SCREEN_OFF: jint = 3;
/// How often the slots' files and the achievements' list are looked at while the deck shows.
const LOOK_EVERY: Duration = Duration::from_millis(500);
/// How long a button's answer stays under the slots.
const SAID_FOR: Duration = Duration::from_secs(5);

/// The companion deck on the GL thread: what it shows, where its places are, and what it was painted from.
struct Companion {
    model: Model,
    layout: deck::Layout,
    size: (u32, u32),
    /// The lower panel's pixels an inch and Android's density class (`touch_px`).
    ppi: Option<f32>,
    dpi: f32,
    text: pocket_ui::text::Text,
    /// The generation of the picture last painted (its places are `layout`).
    painted: u64,
    /// The achievements list's file and its time.
    list_stamp: Option<std::time::SystemTime>,
    looked: Option<Instant>,
    said_at: Option<Instant>,
    started: Instant,
    dirty: bool,
    /// A picture Java hasn't been told of yet.
    fresh: bool,
    /// True while the pause menu was open on the previous tick, so resuming immediately refreshes slot thumbnails.
    was_paused: bool,
}

impl Companion {
    fn now_ms(&self) -> u64 {
        self.started.elapsed().as_millis() as u64
    }

    fn say(&mut self, line: String) {
        self.model.message = line;
        self.said_at = Some(Instant::now());
        self.dirty = true;
    }

    /// Brings the model up to the player's state; true when the picture must be painted again.
    fn refresh(&mut self, p: &super::Player) -> bool {
        let (ff, muted, base, title) = p.companion_state();
        let no_states = p.companion_no_states();
        if ff != self.model.fast_forward || muted != self.model.muted || no_states != self.model.no_states.as_deref() || title != self.model.title {
            (self.model.fast_forward, self.model.muted) = (ff, muted);
            self.model.no_states = no_states.map(str::to_string);
            self.model.title = title.to_string();
            self.dirty = true;
        }
        if self.model.armed.is_some_and(|a| !a.live(self.now_ms())) {
            self.model.armed = None;
            self.dirty = true;
        }
        if self.said_at.is_some_and(|t| t.elapsed() >= SAID_FOR) {
            self.said_at = None;
            self.model.message.clear();
            self.dirty = true;
        }
        if self.looked.is_none_or(|t| t.elapsed() >= LOOK_EVERY) {
            self.looked = Some(Instant::now());
            if deck::look_at_slots(&mut self.model, base) {
                self.model.now_secs = now_secs();
                self.dirty = true;
            }
            self.look_at_achievements(p);
        }
        std::mem::take(&mut self.dirty)
    }

    /// The session's list as it last wrote it (no request: the session writes it on unlocks and when asked), read again
    /// when the file changed. Without a session (no account signed in) there is no list and no tab for it.
    fn look_at_achievements(&mut self, p: &super::Player) {
        let Some((file, rom)) = p.companion_trophies_file() else { return };
        let stamp = std::fs::metadata(&file).and_then(|m| m.modified()).ok();
        if stamp == self.list_stamp && self.model.trophies.is_some() {
            return;
        }
        self.list_stamp = stamp;
        let list = pocket_ui::achievements::snapshot::Snapshot::read(&file, &rom)
            .unwrap_or(pocket_ui::achievements::snapshot::Snapshot { state: pocket_ui::achievements::snapshot::State::Loading, ..Default::default() });
        self.model.trophies = Some(deck::Trophies::Live(list));
        self.dirty = true;
    }

    /// Paints the deck at the lower panel's own size and type (its millimetres, `type_scale::on_second_display`) and
    /// hands the pixels over. The player sets the main display's step and type again before its next frame.
    fn paint(&mut self) {
        let (w, h) = self.size;
        if w == 0 || h == 0 {
            return;
        }
        pocket_ui::scaled_layout::set_step((w, h), (w, h));
        pocket_ui::type_scale::set_second_ppi(self.ppi);
        let touch = deck::touch_px(self.ppi, self.dpi, h as i32);
        let mut px = vec![0u32; (w * h) as usize];
        let now = self.now_ms();
        let (layout, _) = pocket_ui::type_scale::on_second_display((w, h), (w, h), || {
            let mut c = pocket_ui::gfx::Canvas::new(&mut px, w, h);
            deck::paint(&mut c, &mut self.text, &self.model, touch, now)
        });
        self.layout = layout;
        self.painted = GENERATION.fetch_add(1, Ordering::Relaxed) + 1;
        for p in &mut px {
            *p |= 0xff00_0000;
        }
        *PICTURE.lock().unwrap_or_else(|e| e.into_inner()) = Some((w, h, self.painted, px));
        self.fresh = true;
    }
}

fn now_secs() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

/// Drops the GL thread's lower-deck state when the player session ends.
pub(super) fn clear() {
    LOWER.with(|l| {
        l.borrow_mut().take();
    });
    COMPANION.with(|c| {
        c.borrow_mut().take();
    });
    PICTURE.lock().unwrap_or_else(|e| e.into_inner()).take();
}

/// After a frame, while the game plays and the companion is up: the deck brought up to the player's state and painted
/// again when that changed. Frozen while paused; refreshes slots immediately on resume. True when Java should take the
/// new picture.
fn companion_tick(paused: bool) -> bool {
    COMPANION.with(|c| {
        let mut c = c.borrow_mut();
        let Some(comp) = c.as_mut() else { return false };
        if paused {
            comp.was_paused = true;
            return false;
        }
        if comp.was_paused {
            comp.was_paused = false;
            comp.looked = None;
        }
        let changed = PLAYER.with(|p| p.borrow().as_ref().is_some_and(|p| !p.paused && comp.refresh(p)));
        if changed {
            comp.paint();
        }
        std::mem::take(&mut comp.fresh)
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
    if lower.missing_picture() {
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
    COMPANION.with(|c| {
        let mut c = c.borrow_mut();
        let comp = c.get_or_insert_with(|| {
            log::info!("lower display: companion deck {w}x{h} ppi {ppi:?}");
            Companion {
                model: Model::default(),
                layout: deck::Layout::default(),
                size,
                ppi,
                dpi: dpi as f32,
                text: pocket_ui::text::Text::builtin().following_font(),
                painted: 0,
                list_stamp: None,
                looked: None,
                said_at: None,
                started: Instant::now(),
                dirty: true,
                fresh: false,
                was_paused: false,
            }
        });
        (comp.size, comp.ppi, comp.dpi) = (size, ppi, dpi as f32);
        comp.model.reading = deck::Reading::from_tab(reading);
        comp.looked = None;
        comp.dirty = true;
    });
}

/// The companion deck's picture as last painted: width, height, its generation (high and low 32 bits), then the
/// pixels; null before the first.
#[no_mangle]
pub extern "system" fn Java_xyz_pocketui_app_PlayerSecond_nativeCompanionPixels<'local>(mut env: EnvUnowned<'local>, _: JClass<'local>) -> JIntArray<'local> {
    let Some((w, h, generation, px)) = PICTURE.lock().unwrap_or_else(|e| e.into_inner()).take() else { return JIntArray::default() };
    env.with_env(|env| {
        let out = env.new_int_array(px.len() + 4)?;
        out.set_region(env, 0, &[w as jint, h as jint, (generation >> 32) as u32 as jint, generation as u32 as jint])?;
        // SAFETY of the cast: u32 and i32 have one layout; Java reads the same bits as ARGB.
        let ints: &[jint] = unsafe { std::slice::from_raw_parts(px.as_ptr() as *const jint, px.len()) };
        out.set_region(env, 4, ints)?;
        Ok::<_, jni::errors::Error>(out)
    })
    .resolve::<LogErrorAndDefault>()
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
            comp.dirty = true;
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
                    comp.model.print = None;
                    comp.looked = None;
                    comp.say(said.unwrap_or_else(|e| e));
                    0
                }
                Decision::Arm(a) => {
                    comp.model.armed = Some(a);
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
                        comp.looked = None;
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
            // The picture follows at once; Java takes it after the next frame (`nativeLowerState`).
            comp.refresh(p);
            comp.paint();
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
    PICTURE.lock().unwrap_or_else(|e| e.into_inner()).take();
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
