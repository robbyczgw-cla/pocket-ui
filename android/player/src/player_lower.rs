//! The lower display of a dual-screen handheld during a game of ours (`pocket_ui::lower_deck`, `PlayerSecond.java`):
//! after each frame Java asks what it shows (black while playing, the paused deck under the pause menu, its Continue pill
//! on the menu's main page), and a tap there goes on with the game when it hit Continue. All on the GL thread, as the
//! player itself.

use super::{Menu, PLAYER};
use jni::{
    errors::LogErrorAndDefault,
    objects::{JObject, JString},
    sys::{jfloat, jint, jlong},
    EnvUnowned,
};
use pocket_ui::lower_deck::LowerDeck;
use std::cell::RefCell;

thread_local! {static LOWER: RefCell<Option<LowerDeck>> = const { RefCell::new(None) };}

/// Drops the GL thread's lower-deck state when the player session ends.
pub(super) fn clear() {
    LOWER.with(|l| {
        l.borrow_mut().take();
    });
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
/// slots it shows changed: Java then asks `nativeLowerSlots`), or -1 when that is as before.
#[no_mangle]
pub extern "system" fn Java_xyz_pocketui_app_PlayerActivity_nativeLowerState(_: EnvUnowned, _: JObject) -> jint {
    // The slots' folder only under the pause (nothing is read or copied while playing).
    let (paused, main_page, base) = PLAYER.with(|p| p.borrow().as_ref().map_or((false, false, None), |p| (p.paused, p.menu == Menu::Pause, p.paused.then(|| p.base.clone()))));
    LOWER.with(|l| {
        l.borrow_mut().as_mut().map_or(-1, |l| l.state(paused, main_page, || base.as_deref().map_or(0, pocket_ui::lower_deck::slot_fingerprint)))
    })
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
    let split = PLAYER.with(|p| p.borrow().as_ref().is_some_and(|p| p.dual.split.is_some()));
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
            Tap::Slot(i) => match pocket_ui::lower_deck::slot_tap(&p.base, slots as u64, i) {
                None => {
                    log::info!("lower display: slot {} tapped on slots that changed since shown; shown anew", i + 1);
                    tapped::NOTHING
                }
                Some(_) => {
                    log::info!("lower display: slot {} tapped", i + 1);
                    if p.lower_slot(i) { tapped::SLOT } else { tapped::NOTHING }
                }
            },
            Tap::Swap => {
                log::info!("lower display: Swap screens tapped");
                if p.swap_screens() { tapped::SWAPPED } else { tapped::NOTHING }
            }
        };
        p.core.frontend_current();
        result
    })
}
