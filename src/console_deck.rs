//! The console deck (docs/DUAL-SCREEN.md, Variant C): what a two-screen handheld's lower screen shows below the shelf.
//! The selected game's console stands on a wooden table, its cartridge, card or disc on the table in front of it, and a
//! short strip says where you are (last played, time played, save slots, what the case knows). A starts the game right
//! there: the medium goes into the console's slot, the slot lights up, the screen fades. No other picture comes between.
//!
//! This file has the numbers (where things stand at any 4:3 size, where the medium is a moment after A); the painting is
//! `app_console_deck`, which uses the shelf start's own pictures (`insert_scene`, `media`).

use std::time::Duration;

use crate::cabinet;

/// Where the deck's parts are on a `w` x `h` screen (1024x768 on the RG DS Plus, 640x480 on the first RG DS, Android's
/// lower panels from the AYN Thor's 1240x1080 to a Surface Duo's 1344x1892).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Layout {
    /// Layout pixels per pixel of the 1024x768 design.
    pub k: f32,
    /// The header line's baseline area: its top and its text size (the system's name, left).
    pub header_y: i32,
    pub header_size: i32,
    /// The table's back edge and the line where things stand on it.
    pub table_top: i32,
    pub floor: i32,
    /// The console's centre and the room it may take (right part of the table, right of `lane`).
    pub console_cx: i32,
    pub console_room: (i32, i32),
    /// The medium's centre at rest (left part of the table).
    pub medium_cx: i32,
    /// The table's left part, kept for the game's medium: from x `.0` to `.1`. The console's room is the rest, however
    /// wide its picture (a Game Boy Advance or a PSP lying across the table pushed the medium out before); on the calm
    /// table the console and its medium then stand as one group in the middle (`group_shift`).
    pub lane: (i32, i32),
    /// The info card under the table (Variant B's one-glance card): x, y, w, h.
    pub strip: (i32, i32, i32, i32),
    /// The strip's title and line sizes.
    pub title_size: i32,
    pub line_size: i32,
}

/// The deck's layout on a `w` x `h` screen.
pub fn layout(w: i32, h: i32) -> Layout {
    layout_with(w, h, 0)
}

/// The share of the table's width the medium keeps (`Layout::lane`).
pub const LANE_SHARE: f32 = 0.405;

/// The deck's layout on a `w` x `h` screen with an info card at least `card_min` high (its lines in the lower panel's
/// type: Large text needs a taller card). A screen taller than 4:3 (the Thor's lower panel, a Duo held upright) gives its
/// extra height to the card and to a deeper table: the table's back edge comes up instead of an empty wall growing over it.
pub fn layout_with(w: i32, h: i32, card_min: i32) -> Layout {
    let k = (w as f32 / 1024.0).min(h as f32 / 768.0).max(0.1);
    let px = |n: f32| (n * k).round() as i32;
    let margin = px(40.0);
    // On wide 16:9 lower screens (e.g. Retroid Pocket Duo 1920x1080), centre and cap the stage to a balanced ~4:3..1.44:1
    // band so the console, medium, and info strip stay calm and cohesive; 4:3 and taller panels keep their full width.
    let stage_w = w.min((h as f32 * 1.44).round() as i32);
    let stage_x = (w - stage_w) / 2;
    // The extra height of a screen taller than 4:3, as far as the deck uses it (the Thor's lower panel all of it); a
    // screen held upright (a Duo's) keeps the rest as wall over the table, under the studio light, not as a wooden floor.
    let extra = (h as f32 - 768.0 * k).max(0.0).min(h as f32 * 0.18);
    let strip_h = ((150.0 * k + extra * 0.25).round() as i32).max(card_min).min(h * 2 / 5);
    let strip = (stage_x + margin, h - px(24.0) - strip_h, stage_w - 2 * margin, strip_h);
    // Things stand in the middle of a deep table top: the horizon sits higher, the stage less bottom-heavy.
    let floor = strip.1 - px(64.0) - (extra * 0.15) as i32;
    let table_top = (floor - px(130.0) - (extra * 0.5) as i32).max(h / 5);
    let lane = (strip.0, strip.0 + (strip.2 as f32 * LANE_SHARE).round() as i32);
    let console_w = strip.0 + strip.2 - lane.1;
    Layout {
        k,
        header_y: px(26.0),
        header_size: px(24.0).max(12),
        table_top,
        floor,
        console_cx: lane.1 + console_w / 2,
        console_room: (console_w, ((h as f32 * 0.53).round() as i32).min(floor - px(20.0))),
        medium_cx: (lane.0 + lane.1) / 2,
        lane,
        strip,
        title_size: px(40.0).max(14),
        line_size: px(27.0).max(12),
    }
}

/// The deck while its game is played, as the companion's desk on the lower display (`lower_deck::desk_size`): the same
/// table at rest with no info card under it (the upper screen plays the game, the tiles below name it), so the table
/// runs to the picture's foot, the horizon sits near the middle and the console stands large in its room. Across, it is
/// the deck's own layout (`layout`): the medium's lane, the console's room and the group's middle.
pub fn layout_desk(w: i32, h: i32) -> Layout {
    let base = layout_with(w, h, 0);
    let px = |n: f32| (n * base.k).round() as i32;
    let floor = h - px(56.0).max(h / 12);
    let table_top = ((h as f32 * 0.55).round() as i32).min(floor - px(90.0)).max(h / 4);
    // The desk's picture is wider than the deck's screen (the display's width over 72 % of its height): its stage
    // takes up to 1.9 times its height across, where the deck at rest keeps 1.44 for its card.
    let margin = px(40.0);
    let stage_w = w.min((h as f32 * 1.9).round() as i32);
    let strip = ((w - stage_w) / 2 + margin, h, stage_w - 2 * margin, 0);
    let lane = (strip.0, strip.0 + (strip.2 as f32 * LANE_SHARE).round() as i32);
    let console_w = strip.0 + strip.2 - lane.1;
    Layout {
        table_top,
        floor,
        console_cx: lane.1 + console_w / 2,
        console_room: (console_w, ((h as f32 * 0.70).round() as i32).min(floor - px(20.0)).max(1)),
        medium_cx: (lane.0 + lane.1) / 2,
        lane,
        // No card: the strip keeps its width (the table's middle, the props' right edge) and lies under the picture.
        strip,
        ..base
    }
}

/// The height the game's medium is made at on the deck laid out as `l`: as on the deck at rest, where the console's
/// room is 0.53 of the screen and the case 0.40 (`deck_case_h`), in proportion to the console's room.
pub fn desk_case_h(l: &Layout) -> i32 {
    (l.console_room.1 as f32 * (0.40 / 0.53)).round() as i32
}

/// The table's middle under the info card (where a system's console stands alone).
pub fn table_mid(l: &Layout) -> i32 {
    l.strip.0 + l.strip.2 / 2
}

/// How far to move a console standing at `x` (`w` wide, what is seen of it) so it and its medium in front of it to the
/// left (`lead`: the medium and the gap, 0 for a console alone) stand as one group in the table's middle: the calm
/// table has no box beside them, so nothing else pulls the group off centre. Never so far that the group would
/// leave the table on its left.
pub fn group_shift(l: &Layout, x: i32, w: i32, lead: i32) -> i32 {
    let group_w = lead + w;
    let want_left = (table_mid(l) - group_w / 2).max(l.strip.0);
    want_left - (x - lead)
}

/// A rectangle: x, y, w, h.
pub type Rect = (i32, i32, i32, i32);

/// Where the paused deck's parts are (docs/ANDROID-DUAL-SCREEN.md, "In a game"): Variant B's calm pause with Variant C's
/// save slots. From the top: the game's console with the game in it under a soft light, the game's name and its play
/// line, and the controls' window at the foot: a large Continue card a thumb finds at once, and on our Android player
/// the row of the first four save slots (a tap loads a slot that holds a save and saves into an empty one), with Swap
/// screens beside their caption for a DS game split over two displays.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PauseLayout {
    pub k: f32,
    /// The console's room: centre x, the floor it stands on, the room's size (0 high: no room for it, none painted).
    pub console_cx: i32,
    pub floor: i32,
    pub console_room: (i32, i32),
    /// The baselines of the game's name and of its line, both centred.
    pub title_base: i32,
    pub line_base: i32,
    /// The controls' window (None without slots: the Continue card stands alone).
    pub window: Option<Rect>,
    pub cont: Rect,
    /// The caption row's baseline left of the slots ("Save slots") and Swap screens at its right end.
    pub caption: Option<(i32, i32)>,
    pub swap: Option<Rect>,
    /// The four slot cards and the picture inside each (a slot's saved picture goes there, else it says Empty).
    pub slots: Option<[Rect; 4]>,
    pub slot_pics: Option<[Rect; 4]>,
    /// The slots' captions' baseline.
    pub slot_label_base: i32,
}

/// The type the pause's layout leaves room for, in screen pixels: the name, a line, a label (Continue, a slot's caption).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PauseType {
    pub title: i32,
    pub line: i32,
    pub label: i32,
    /// A thumb's least size where the panel's millimetres are known (0: the design's sizes).
    pub touch: i32,
    /// How wide Swap screens' words are in the language shown (its button fits them).
    pub swap_label: i32,
}

/// A thumb's least size for Continue and a slot on a panel whose density is known: 9 mm.
pub const TOUCH_MM: f32 = 9.0;

/// The paused deck's layout on `w` x `h` (`PauseLayout`): with the save slots (`slots`, our Android player only: it
/// loads and saves them) and Swap screens (`swap`, a DS game split over two displays) or the Continue card alone.
pub fn pause_layout(w: i32, h: i32, slots: bool, swap: bool, t: PauseType) -> PauseLayout {
    let k = (w as f32 / 1024.0).min(h as f32 / 768.0).max(0.1);
    let px = |n: f32| (n * k).round() as i32;
    let m = px(32.0);
    let pad = px(20.0).max(crate::retro::frame_inset(crate::retro::U) + 4);
    let gap = px(16.0);
    // A thumb's size at least: 72 px on the 1024x768 panel, more for a larger label.
    let cont_h = px(100.0).max(t.label * 5 / 2).max(t.touch);
    let outer_w = (w - 2 * m).min(px(1100.0));
    let mut bottom = h - m;
    let (window, caption, swap_at, slot_cards, slot_pics, slot_label_base, cont);
    if slots {
        let inner_w = outer_w - 2 * pad;
        // A slot card: its picture in 4:3 inside the card's frame, its name under it. Never taller than a fifth of the
        // screen (a 16:9 panel's slots would eat the console): then narrower, the row centred.
        let card_pad = px(8.0).max(crate::retro::frame_inset(crate::retro::U) + crate::retro::U);
        let most_w = (inner_w - 3 * gap) / 4;
        let pic_h = ((most_w - 2 * card_pad) * 3 / 4).min(h / 5).max(px(40.0)).max(t.touch);
        let pic_w = (pic_h * 4 / 3).min(most_w - 2 * card_pad);
        let slot_w = pic_w + 2 * card_pad;
        let slot_h = card_pad + pic_h + px(10.0) + t.label + px(10.0) + card_pad;
        let row_w = 4 * slot_w + 3 * gap;
        let swap_h = px(56.0).max(t.label * 2).max(t.touch * 4 / 5);
        let caption_h = swap_h.max(t.label + px(8.0));
        let win_h = pad + cont_h + gap + caption_h + px(10.0) + slot_h + pad;
        let win = ((w - outer_w) / 2, bottom - win_h, outer_w, win_h);
        let (ix, iy) = (win.0 + pad, win.1 + pad);
        cont = (ix, iy, inner_w, cont_h);
        let cap_y = iy + cont_h + gap;
        caption = Some((cap_y + (caption_h + t.label) / 2 - px(4.0), ix + (inner_w - row_w) / 2));
        swap_at = swap.then(|| {
            let sw = (t.swap_label + px(48.0)).max(inner_w * 3 / 10).max(px(220.0)).min(inner_w * 3 / 5);
            (ix + inner_w - sw, cap_y, sw, swap_h)
        });
        let row_x = ix + (inner_w - row_w) / 2;
        let row_y = cap_y + caption_h + px(10.0);
        let cards: [Rect; 4] = std::array::from_fn(|i| (row_x + i as i32 * (slot_w + gap), row_y, slot_w, slot_h));
        slot_pics = Some(cards.map(|c| (c.0 + card_pad, c.1 + card_pad, pic_w, pic_h)));
        slot_label_base = row_y + card_pad + pic_h + px(10.0) + t.label;
        slot_cards = Some(cards);
        window = Some(win);
        bottom = win.1;
    } else {
        let cw = (outer_w * 3 / 5).max(px(360.0)).min(outer_w);
        cont = ((w - cw) / 2, bottom - cont_h, cw, cont_h);
        (window, caption, swap_at, slot_cards, slot_pics, slot_label_base) = (None, None, None, None, None, 0);
        bottom = cont.1;
    }
    let line_base = bottom - px(22.0);
    let title_base = line_base - t.line - px(12.0);
    let top = title_base - t.title - px(24.0);
    let room_h = top - m;
    let console_room = if room_h >= h / 8 { ((w as f32 * 0.62) as i32, room_h) } else { (0, 0) };
    PauseLayout {
        k,
        console_cx: w / 2,
        floor: top,
        console_room,
        title_base,
        line_base,
        window,
        cont,
        caption,
        swap: swap_at,
        slots: slot_cards,
        slot_pics,
        slot_label_base,
    }
}

/// One moment of the start below, `elapsed` after A.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Moment {
    /// 0 at rest on the table, 1 over the slot.
    pub fly: f32,
    /// 0 over the slot, 1 in it.
    pub sink: f32,
    /// The slot's light as it goes in (0-1).
    pub glow: f32,
    /// The fade to black (0-1).
    pub fade: f32,
}

/// The start below at `elapsed` after A, on the shelf start's own clock (`cabinet::insert_at`, `fade_delay`): Cozy's
/// 1.6 s, Quick's 0.43 s. The console is up already, so the medium flies at once.
pub fn moment(elapsed: Duration, cozy: bool) -> Moment {
    let st = cabinet::insert_at(elapsed, cozy);
    let fade = (elapsed.saturating_sub(cabinet::fade_delay(cozy)).as_secs_f32() / crate::insert_scene::FADE.as_secs_f32()).clamp(0.0, 1.0);
    Moment { fly: st.carry, sink: st.sink, glow: st.glow, fade }
}

/// How long the start plays below: until the medium is in and the screen has faded to black. The game's window above
/// is never held for it.
pub fn start_len(cozy: bool) -> Duration {
    cabinet::fade_delay(cozy) + crate::insert_scene::FADE
}

/// The game in its console, lit: the deck while the pause menu is open over a one-screen game (the lower screen comes
/// on for it and shows where the game is).
pub const IN_SLOT: Moment = Moment { fly: 1.0, sink: 1.0, glow: 0.5, fade: 0.0 };

/// How long the eject plays below when a game ends: the medium comes up out of its slot and back onto the table, the
/// screen coming up from black as it does. Cozy 0.9 s, Quick 0.35 s.
pub fn eject_len(cozy: bool) -> Duration {
    Duration::from_millis(if cozy { 900 } else { 350 })
}

/// One moment of the eject, `elapsed` after the game ended: the start played backwards on its own, shorter clock. Up out of
/// the slot in the first 40 %, then over to the table; the slot's light goes in the first third; black only at the
/// very start (the screen was off for the game).
pub fn eject_moment(elapsed: Duration, cozy: bool) -> Moment {
    let t = (elapsed.as_secs_f32() / eject_len(cozy).as_secs_f32()).clamp(0.0, 1.0);
    let rise = (t / 0.4).clamp(0.0, 1.0);
    let back = ((t - 0.4) / 0.6).clamp(0.0, 1.0);
    Moment {
        fly: 1.0 - cabinet::ease_in_out(back),
        sink: 1.0 - cabinet::ease_out(rise),
        glow: (1.0 - t * 3.0).clamp(0.0, 1.0) * IN_SLOT.glow,
        fade: (1.0 - t * 4.0).clamp(0.0, 1.0),
    }
}

/// Whether the medium is cut at the slot's edge at moment `m`: only while it is (partly) in the slot. On its way between
/// the table and the slot it is drawn whole, in front of the console.
pub fn cut_at_slot(m: &Moment) -> bool {
    m.sink > 0.0
}

/// Whether the console silhouette occludes the medium at moment `m` for a rear-slot handheld (`insert_scene::slot_behind`):
/// throughout the flight from the table and while sinking into or rising out of the slot, so the medium never crosses
/// in front of the handheld's face or snaps abruptly from front to behind mid-air.
pub fn medium_behind_console(m: &Moment, slot_behind: bool) -> bool {
    slot_behind && (m.fly > 0.0 || m.sink > 0.0)
}

/// Horizontal and vertical interpolation fractions `(ax, ay)` along a rear-slot flight (`fly` 0-1): lifts vertically
/// along the clear space left of the handheld first before swinging horizontally behind its upper edge.
pub fn rear_flight(fly: f32) -> (f32, f32) {
    crate::insert_scene::rear_flight(fly)
}

/// Shared rig pose on the lower console deck at `mechanism_time` (on the Cozy rig timeline):
/// uses `insert_rig::pose_of` for lid, tray, door, drop, bounce, LED and display timing, while
/// letting a medium that is already resting on the table (consoles without a front-turn) begin
/// its flight smoothly at 120 ms instead of waiting for a shelf case to open.
fn deck_rig_pose_at(rig: &crate::insert_rig::Rig, has_front: bool, turn_back: bool, mechanism_time: Duration) -> (crate::insert_rig::Pose, f32) {
    let mut pose = crate::insert_rig::pose_of(rig.kind(), mechanism_time, turn_back);
    let ms = mechanism_time.as_secs_f32() * 1000.0;
    if !has_front {
        pose.fly = cabinet::ease_in_out(((ms - 120.0) / 780.0).clamp(0.0, 1.0));
    }
    let clamshell = if rig.clamshell.is_some() {
        cabinet::ease_out(((ms - 160.0) / 500.0).clamp(0.0, 1.0))
    } else {
        0.0
    };
    (pose, clamshell)
}

/// A rigged console at rest on the deck table: mechanism closed, power off, medium resting beside the box.
pub fn rig_rest_pose(has_front: bool) -> (crate::insert_rig::Pose, f32) {
    (crate::insert_rig::Pose { face: if has_front { 0.0 } else { 1.0 }, ..Default::default() }, 0.0)
}

/// One moment of a rigged console's start on the lower deck (`elapsed` after A): `(pose, clamshell_open, fade)`.
pub fn rig_start_pose(rig: &crate::insert_rig::Rig, has_front: bool, elapsed: Duration, cozy: bool) -> (crate::insert_rig::Pose, f32, f32) {
    let mechanism_time = if cozy {
        elapsed
    } else {
        let scaled_ns = elapsed.as_nanos().saturating_mul(cabinet::IN_AT_COZY.as_nanos()) / cabinet::IN_AT.as_nanos().max(1);
        Duration::from_nanos(scaled_ns.min(u64::MAX as u128) as u64)
    };
    let (pose, clamshell) = deck_rig_pose_at(rig, has_front, false, mechanism_time);
    let p = (elapsed.saturating_sub(cabinet::fade_delay(cozy)).as_secs_f32() / crate::insert_scene::FADE.as_secs_f32()).clamp(0.0, 1.0);
    let fade = ((p - 0.55) / 0.45).clamp(0.0, 1.0);
    (pose, clamshell, fade)
}

/// One moment of a rigged console's eject on the lower deck (`elapsed` after the game ended):
/// plays the rig timeline backwards from seated/shut to rest on the table (`(pose, clamshell_open, fade)`).
pub fn rig_eject_pose(rig: &crate::insert_rig::Rig, has_front: bool, elapsed: Duration, cozy: bool) -> (crate::insert_rig::Pose, f32, f32) {
    let t = (elapsed.as_secs_f32() / eject_len(cozy).as_secs_f32()).clamp(0.0, 1.0);
    let fade = (1.0 - t * 4.0).clamp(0.0, 1.0);
    if t >= 1.0 {
        let (pose, clamshell) = rig_rest_pose(has_front);
        return (pose, clamshell, 0.0);
    }
    let end_ms = if has_front {
        1760.0
    } else if rig.kind() == crate::insert_rig::Kind::Cart {
        1260.0
    } else {
        1520.0
    };
    let rev = Duration::from_secs_f32((end_ms * (1.0 - t)).max(0.0) / 1000.0);
    let (mut pose, clamshell) = deck_rig_pose_at(rig, has_front, has_front, rev);
    pose.dip = 0.0;
    pose.settle = 0.0;
    pose.squash = 0.0;
    pose.open = pose.open.max(0.0);
    (pose, clamshell, fade)
}

/// A rigged console under the pause menu: medium seated in its slot, lid/tray/door shut, clamshell open, power LED lit.
pub fn rig_paused_pose(rig: &crate::insert_rig::Rig, has_front: bool) -> (crate::insert_rig::Pose, f32) {
    use crate::insert_rig::{Kind, Pose};
    let shut_in = matches!(rig.kind(), Kind::Lid | Kind::Tray | Kind::Door);
    let pose = Pose {
        out: 1.0,
        fly: 1.0,
        drop: 1.0,
        press: 1.0,
        landed: 1.0,
        settle: 0.0,
        squash: 0.0,
        open: 0.0,
        dip: 0.0,
        led: 1.0,
        lit: 0.85,
        shut_in,
        face: if has_front { 0.0 } else { 1.0 },
    };
    let clamshell = if rig.clamshell.is_some() { 1.0 } else { 0.0 };
    (pose, clamshell)
}

/// Whether the deck's PSP takes its UMD at the back (PSP Minis go into the PSP too, `insert_scene::scene_system`). The
/// deck's PSP stands face on, so its UMD rises over the top edge and slides down behind the console, never across its
/// screen. The shelf start's plain animation shows no UMD at all (`insert_scene::lights_up_only`).
fn umd_at_back(system: &str) -> bool {
    crate::system_art::picture_id(crate::insert_scene::scene_system(system)) == "psp"
}

/// Whether the deck shows `system`'s medium going in behind the console's silhouette: the rear-slot handhelds
/// (`insert_scene::slot_behind`) and the PSP's UMD.
pub fn rear_slot(system: &str, game: crate::media::Game, ff: cabinet::FormFactor) -> bool {
    umd_at_back(system) || crate::insert_scene::slot_behind(system, game, ff)
}

/// How far a medium sinks behind its console on the deck (`insert_scene::slot_depth`): a UMD all the way, its door
/// closes over it; a rear-slot handheld's cartridge or card all the way too, flush with its case as on the real console
/// (a handheld without a rig; one with a rig takes the shelf start's seat, `insert_rig::is_desk_pixel_rig`).
pub fn rear_depth(system: &str, game: crate::media::Game, ff: cabinet::FormFactor) -> f32 {
    if rear_slot(system, game, ff) { 1.0 } else { crate::insert_scene::slot_depth(game, ff) }
}

/// A painted opening on a static desk sprite, in that sprite's source
/// coordinates. The two axes run along the rim and down the label.
#[derive(Clone, Copy)]
pub struct SpriteSlot {
    pub mouth: (f32, f32),
    pub u: (f32, f32),
    pub v: (f32, f32),
    pub side: bool,
}

pub fn sprite_slot(system: &str, game: crate::media::Game) -> Option<SpriteSlot> {
    use crate::media::Game;
    match (crate::system_art::picture_id(system), game) {
        ("neogeo", Game::NeoGeo) => Some(SpriteSlot { mouth: (171.0, 46.0), u: (44.0, 12.0), v: (0.0, 32.0), side: false }),
        ("atari2600", _) => Some(SpriteSlot { mouth: (152.0, 34.0), u: (14.0, 4.5), v: (0.0, 19.0), side: false }),
        ("amiga", Game::Floppy35) => Some(SpriteSlot { mouth: (203.0, 60.0), u: (9.0, -10.0), v: (29.0, 8.0), side: true }),
        _ => None,
    }
}

/// Whether the deck shows no medium for `system` (an arcade board, a computer without a medium we have a picture of, a
/// phone): the shelf start's `insert_scene::lights_up_only`, except the PSP, whose UMD the deck shows going in at its back.
pub fn shows_no_medium(system: &str) -> bool {
    crate::insert_scene::lights_up_only(system) && !umd_at_back(system)
}

/// A handheld's display glass on its picture at the picture's own size: the glass's box, which of its pixels are glass,
/// and how the screen (or the DS's two) stands tilted in it (`cabinet_tv::handheld_body`).
#[derive(Clone, Debug, PartialEq)]
pub struct Glass {
    pub at: (i32, i32, i32, i32),
    pub mask: Vec<bool>,
    pub quad: Option<crate::cabinet_tv::ScreenQuads>,
}

/// A handheld's own axes on its picture, unit vectors: `u` along the straight top edge of its display glass (the case's
/// long axis; never the outline, whose shoulder buttons and cartridge hump lean otherwise) and `v` down along the
/// glass's sides, the way a cartridge or card goes into the slot at its back. Both follow the drawing: the DS is turned
/// as a whole (`v` square to `u`), the Game Boy is seen three-quarter (its sides upright under a slanted top). A glass that
/// is no clean four-cornered piece (a reflection across the PSP's, the Vita's merging with its black face) leaves the
/// outline's top edge through the middle of the picture (`top_edge_angle`), `v` square to it. None without either.
pub fn handheld_axes(sprite: &crate::system_art::Sprite, glass: Option<&Glass>) -> Option<((f32, f32), (f32, f32))> {
    let unit = |d: (f32, f32)| {
        let n = d.0.hypot(d.1);
        (n > 1e-3).then(|| (d.0 / n, d.1 / n))
    };
    let deg = |d: (f32, f32)| d.1.atan2(d.0).to_degrees();
    let quad = glass.and_then(|g| match g.quad? {
        crate::cabinet_tv::ScreenQuads::One(q) => Some(q),
        // The upper screen: the lid stands over the slot at the back, the lower half lies flat in front of it.
        crate::cabinet_tv::ScreenQuads::Two([q, _]) => Some(q),
    });
    if let Some([tl, tr, br, bl]) = quad {
        let d = |a: (i32, i32), b: (i32, i32)| ((b.0 - a.0) as f32, (b.1 - a.1) as f32);
        let (top, bottom, left, right) = (d(tl, tr), d(bl, br), d(tl, bl), d(tr, br));
        // A clean glass: its top and bottom, and its two sides, run alike.
        if (deg(top) - deg(bottom)).abs() <= 4.0 && (deg(left) - deg(right)).abs() <= 5.0 {
            let u = unit((top.0 + bottom.0, top.1 + bottom.1))?;
            let v = unit((left.0 + right.0, left.1 + right.1))?;
            if u.0 > 0.5 && v.1 > 0.5 {
                return Some((u, v));
            }
        }
    }
    let a = top_edge_angle(sprite)?;
    let (sin, cos) = a.sin_cos();
    Some(((cos, sin), (-sin, cos)))
}

/// The middle of a handheld's display glass on its picture (picture pixels) and the glass's width along its top edge: the
/// middle of its screen's four corners (the DS's and the 3DS's upper screen, which stands over the slot), else the middle of
/// its glass pixels (a glass that is no clean quad).
pub fn glass_middle(glass: &Glass) -> Option<((f32, f32), f32)> {
    let (x0, y0) = (glass.at.0 as f32, glass.at.1 as f32);
    let quad = glass.quad.map(|q| match q {
        crate::cabinet_tv::ScreenQuads::One(q) => q,
        crate::cabinet_tv::ScreenQuads::Two([q, _]) => q,
    });
    if let Some(q) = quad {
        let (sx, sy) = q.iter().fold((0.0, 0.0), |(a, b), p| (a + p.0 as f32, b + p.1 as f32));
        let width = (((q[1].0 - q[0].0) as f32).hypot((q[1].1 - q[0].1) as f32) + ((q[2].0 - q[3].0) as f32).hypot((q[2].1 - q[3].1) as f32)) / 2.0;
        return Some(((x0 + sx / 4.0 + 0.5, y0 + sy / 4.0 + 0.5), width));
    }
    let w = glass.at.2.max(1) as usize;
    let (mut n, mut sx, mut sy) = (0.0f32, 0.0f32, 0.0f32);
    for (i, _) in glass.mask.iter().enumerate().filter(|(_, on)| **on) {
        n += 1.0;
        sx += (i % w) as f32 + 0.5;
        sy += (i / w) as f32 + 0.5;
    }
    (n > 0.0).then(|| ((x0 + sx / n, y0 + sy / n), glass.at.2 as f32))
}

/// Where along its top edge a real handheld's rear slot is, against its screen's width from the screen's middle: on all
/// of them square behind the screen's middle, the Vita's card slot (PCH-1000) on its top left of the middle, between
/// its L button and the accessory port.
pub fn rear_slot_off_middle(system: &str) -> f32 {
    match crate::system_art::picture_id(system) {
        "psvita" => -0.2,
        _ => 0.0,
    }
}

/// The slope (radians, clockwise positive) of `sprite`'s outline along its top through the middle two fifths of its
/// width: the median of the slopes between columns at least a twelfth of that apart, so a bump (a button, a cartridge
/// hump) on the way does not tip it.
pub fn top_edge_angle(sprite: &crate::system_art::Sprite) -> Option<f32> {
    let (w, h) = (sprite.w as usize, sprite.h as usize);
    let top = |x: usize| (0..h).find(|&y| sprite.px[y * w + x] >> 24 > 128);
    let cols: Vec<usize> = (0..w).filter(|&x| top(x).is_some()).collect();
    let (x0, x1) = (*cols.first()?, *cols.last()?);
    let span = (x1 - x0) as f32;
    let pts: Vec<(f32, f32)> = (x0 + (span * 0.3) as usize..x0 + (span * 0.7) as usize)
        .filter_map(|x| top(x).map(|y| (x as f32, y as f32)))
        .collect();
    let apart = (span / 12.0).max(2.0);
    let mut slopes: Vec<f32> = Vec::new();
    for (i, a) in pts.iter().enumerate() {
        for b in &pts[i + 1..] {
            if b.0 - a.0 >= apart {
                slopes.push((b.1 - a.1) / (b.0 - a.0));
            }
        }
    }
    if slopes.is_empty() {
        return None;
    }
    let mid = slopes.len() / 2;
    let (_, m, _) = slopes.select_nth_unstable_by(mid, f32::total_cmp);
    Some(m.atan())
}

/// The display glass of `system`'s handheld picture `sprite` (`insert_scene::plain_display`), found at the picture's own
/// size. None for a console without a display of its own (a home console, a computer) or when none is found there.
pub fn console_glass(system: &str, sprite: &crate::system_art::Sprite) -> Option<Glass> {
    let d = crate::insert_scene::plain_display(system)?;
    let body = crate::cabinet_tv::handheld_body(sprite, d.at, d.fuzz, d.lit, sprite.w as i32, sprite.h as i32)?;
    // Same size: the glass's box is on the picture itself.
    (body.pic.w == sprite.w as i32 && body.pic.h == sprite.h as i32).then_some(Glass { at: body.glass, mask: body.mask, quad: body.quad })
}

/// `sprite` with `screen` (the glass box's size: the game's picture laid into the tilted glass, `cabinet_tv::lcd_for`)
/// showing in its display glass. Everything outside the glass stays the picture's own.
pub fn lit_console(sprite: &crate::system_art::Sprite, glass: &Glass, screen: &crate::cabinet_art::Pic) -> crate::system_art::Sprite {
    let mut px = sprite.px.clone();
    let (gx, gy, gw, gh) = glass.at;
    let (w, h) = (sprite.w as i32, sprite.h as i32);
    for y in 0..gh.min(screen.h) {
        for x in 0..gw.min(screen.w) {
            let (sx, sy) = (gx + x, gy + y);
            if sx < 0 || sy < 0 || sx >= w || sy >= h || !glass.mask.get((y * gw + x) as usize).copied().unwrap_or(false) {
                continue;
            }
            px[(sy * w + sx) as usize] = 0xff00_0000 | (screen.px[(y * screen.w + x) as usize] & 0x00ff_ffff);
        }
    }
    crate::system_art::Sprite { w: sprite.w, h: sprite.h, px }
}

/// The display glass of a rigged handheld's display frame (`insert_scene::Rigged::display_frame`), found from the rig's
/// own seeds (`Rigged::display_seeds`) on the frame at its art's own pixels (the middle of each drawn block) and laid
/// over the frame as drawn: the deck lays the game's picture into the same glass the shelf start lights. On the enlarged
/// photographed frame the blend between a black screen's edge and a black case (the DS's Jet Black) was within the
/// display's fuzz, and the lower screen's glass ran over the whole lower case. None without a display or when none is
/// found there.
pub fn rig_glass(rig: &crate::insert_scene::Rigged) -> Option<Glass> {
    let (frame, drawn) = rig.display_frame()?;
    let (seeds, fuzz, light) = rig.display_seeds()?;
    // Screen pixels a pixel of the art is in `frame` (an enlarged frame; a front drawn enlarged is at the art's size).
    let blocks = if (drawn - 1.0).abs() < 1e-3 { rig.scale.max(1e-3) } else { 1.0 };
    let (aw, ah) = (((frame.w as f32 / blocks).round() as i32).max(1), ((frame.h as f32 / blocks).round() as i32).max(1));
    let mut px = Vec::with_capacity((aw * ah) as usize);
    for y in 0..ah {
        let fy = (((y as f32 + 0.5) * blocks) as i32).min(frame.h - 1);
        for x in 0..aw {
            let fx = (((x as f32 + 0.5) * blocks) as i32).min(frame.w - 1);
            px.push(frame.px[(fy * frame.w + fx) as usize]);
        }
    }
    let art = crate::system_art::Sprite { w: aw as u32, h: ah as u32, px };
    let body = crate::cabinet_tv::handheld_body(&art, &seeds, fuzz, light, frame.w, frame.h)?;
    ((body.pic.w - frame.w).abs() <= 1 && (body.pic.h - frame.h).abs() <= 1).then_some(Glass { at: body.glass, mask: body.mask, quad: body.quad })
}

/// `screen` (the glass box's size, the game's picture laid into the tilted glass, `cabinet_tv::lcd_for`) where `glass` is
/// glass, clear everywhere else: drawn over the frame at the glass's box, it puts the game's picture in the display and
/// leaves the rest of the frame (and a cartridge in front of it) as drawn.
pub fn glass_picture(glass: &Glass, screen: &crate::cabinet_art::Pic) -> crate::cabinet_art::Pic {
    let (_, _, gw, gh) = glass.at;
    let mut px = vec![0u32; (gw.max(0) * gh.max(0)) as usize];
    for y in 0..gh.min(screen.h) {
        for x in 0..gw.min(screen.w) {
            let i = (y * gw + x) as usize;
            if glass.mask.get(i).copied().unwrap_or(false) {
                px[i] = 0xff00_0000 | (screen.px[(y * screen.w + x) as usize] & 0x00ff_ffff);
            }
        }
    }
    crate::cabinet_art::Pic::of(gw, gh, px)
}

/// How wide the medium on the table is against its console's body (`SlotAt::body` of the console's picture), as the real
/// things are: a DS card 3.3 cm against a DS's 14.8, a Game Boy Advance cartridge 5.7 against 14.4, a PlayStation disc
/// 12 against 27, a GameCube mini disc 8 against 15, a Super Nintendo cartridge 13.6 against 24. The shelf start's
/// pictures have no common scale, so the deck sizes the medium from its console (the disc was wider than the
/// PlayStation's lid, the DS card a speck).
pub fn medium_share(kind: crate::media::Game, handheld: bool) -> f32 {
    use crate::media::Game;
    match kind {
        Game::Card | Game::Card3ds => 0.25,
        // A 3.5-inch disk 9 cm against an Amiga's or a PC's 40 to 47, a 5.25-inch one 13.3 beside a C64 and its drive.
        Game::Floppy35 => 0.2,
        Game::Floppy525 => 0.22,
        // A tape 10 cm against the ZX Spectrum +2's 44.
        Game::Tape => 0.23,
        // A Quick Disk 7.6 cm against the Famicom on its Disk System drive, seen turned (`insert_scene::slot_share`).
        Game::QuickDisk => 0.21,
        Game::Umd => 0.38,
        // An 8 cm mini disc against the GameCube's 15 (its picture shows two of its faces).
        Game::MiniDisc => 0.42,
        k if k.is_round() => 0.44,
        _ if handheld => 0.40,
        _ => 0.52,
    }
}

/// Target width (pixels) of a game's medium resting on the table beside its box (`box_w`) and console (`console_w` x
/// `console_h`, with `body` the console's horizontal share of its picture), capped to `lane_max`.
///
/// Upright optical consoles (PS2, Wii) are much taller than they are wide, so a disc's console reference uses the
/// console's larger extent (`(console_w * body).max(console_h)`) and stays in realistic proportion to the game case
/// standing beside it (a 12 cm disc is 72-85 % of its CD/DVD case width; an 8 cm GameCube mini disc 48-59 %).
pub fn deck_medium_width(kind: crate::media::Game, handheld: bool, (console_w, console_h): (i32, i32), body: f32, box_w: Option<i32>, lane_max: f32) -> i32 {
    use crate::media::Game;
    let span = if kind.spins_in_box() {
        (console_w as f32 * body).max(console_h as f32)
    } else {
        console_w as f32 * body
    };
    let mut want = span * medium_share(kind, handheld);
    if let Some(bw) = box_w.filter(|&w| w > 0) {
        let bw = bw as f32;
        match kind {
            Game::Disc => want = want.clamp(bw * 0.72, bw * 0.85),
            Game::MiniDisc => want = want.clamp(bw * 0.48, bw * 0.59),
            _ => {}
        }
    }
    want.min(lane_max).round() as i32
}

/// Keep the identifying end of a long title (episode or disc number) in view.
pub fn fit_title(text: &mut crate::text::Text, px: u32, title: &str, room: i32) -> String {
    use crate::text::Face;
    if text.width_drawable(Face::Title, px, title) <= room {
        return title.to_owned();
    }
    let mut tail = "";
    for (i, _) in title.char_indices().rev() {
        let candidate = &title[i..];
        if text.width_drawable(Face::Title, px, candidate) > room / 2 {
            break;
        }
        tail = candidate;
    }
    if let Some(space) = tail.find(' ') {
        if tail[space..].chars().count() * 2 >= tail.chars().count() {
            tail = &tail[space..];
        }
    }
    let rest = room - text.width_drawable(Face::Title, px, tail);
    let prefix = text.fit_name(Face::Title, px, title, rest);
    format!("{prefix}{tail}")
}

/// The strip's third line: what the case knows, the save slots that hold a save, joined by " · " (nothing: None).
pub fn knows_line(case: Option<&str>, slots: Option<(usize, usize)>) -> Option<String> {
    let mut parts: Vec<String> = Vec::new();
    if let Some(c) = case.filter(|c| !c.trim().is_empty()) {
        parts.push(c.to_string());
    }
    // Empty slots say nothing the play line doesn't ("Not played yet"): only slots that hold a save are counted.
    if let Some((filled, all)) = slots.filter(|(filled, all)| *all > 0 && *filled > 0) {
        parts.push(format!("{filled} of {all} save slots"));
    }
    (!parts.is_empty()).then(|| parts.join(" · "))
}

#[cfg(test)]
mod tests {

    /// The companion's desk while playing (no card under the table): on the Duo's lower display (1280x960, the desk
    /// 1280x691), a square one (720x720, the desk 720x518) and a wide one (1920x1080), the table reaches the picture's
    /// foot with room in front of the floor, the horizon stays near the middle, and the console's room is larger than
    /// at rest with the card (where it shares the screen with the card).
    #[test]
    fn the_playing_desk_fills_its_picture_with_the_table_and_a_large_console() {
        for (w, h) in [(1280, 960), (720, 720), (1920, 1080), (1024, 768)] {
            let (dw, dh) = crate::lower_deck::desk_size(w as u32, h as u32);
            let (dw, dh) = (dw as i32, dh as i32);
            let d = layout_desk(dw, dh);
            let rest = layout(w, h);
            assert_eq!((d.strip.1, d.strip.3), (dh, 0), "{w}x{h}: no card on the desk");
            assert!(d.floor < dh && dh - d.floor >= dh / 14, "{w}x{h}: the table in front of the floor ({} of {dh})", d.floor);
            assert!(d.table_top * 100 >= dh * 40 && d.table_top * 100 <= dh * 60, "{w}x{h}: horizon near the middle ({} of {dh})", d.table_top);
            assert!(d.floor - d.table_top >= dh / 5, "{w}x{h}: a table deep enough to stand on");
            assert!(d.console_room.1 * 100 >= dh * 60, "{w}x{h}: the console large in its picture ({} of {dh})", d.console_room.1);
            assert!(d.console_room.1 * h >= rest.console_room.1 * dh, "{w}x{h}: larger in its picture than at rest");
            assert!(d.floor - d.console_room.1 >= 0, "{w}x{h}: the console's room inside the picture");
            assert!(desk_case_h(&d) > 0 && desk_case_h(&d) < d.console_room.1, "{w}x{h}: the medium smaller than the console");
        }
    }

    use super::*;

    #[test]
    fn long_titles_keep_the_disc_and_fit_the_card() {
        use crate::text::{Face, Text};
        let mut text = Text::new();
        for title in ["Castlevania - Symphony of the Night (Disc 2)", "Final Fantasy VII - Episode Three (Disc 3)"] {
            let full = text.width_drawable(Face::Title, 40, title);
            assert_eq!(fit_title(&mut text, 40, title, full), title);
            let short = fit_title(&mut text, 40, title, full * 2 / 3);
            assert!(short.starts_with(&title[..4]) && short.ends_with(&title[title.len()-8..]), "{short}");
            assert!(text.width_drawable(Face::Title, 40, &short) <= full * 2 / 3, "{short}");
        }
    }

    /// The calm table centres the console and its medium as one group at every lower panel size: the group's middle is
    /// the table's middle (to a pixel of rounding), a console alone stands in the middle, and a group wider than half
    /// the table never leaves it on the left.
    #[test]
    fn the_calm_table_centres_console_and_medium_as_one_group() {
        for (w, h) in [(1024, 768), (640, 480), (1280, 960), (1240, 1080), (1920, 1080), (720, 720)] {
            let l = layout(w, h);
            let mid = table_mid(&l);
            for (console_w, lead) in [(l.console_room.0 / 2, l.strip.2 / 6), (l.console_room.0, l.strip.2 / 5), (l.console_room.0 / 3, 0)] {
                let x = l.console_cx - console_w / 2;
                let moved = x + group_shift(&l, x, console_w, lead);
                let (left, right) = (moved - lead, moved + console_w);
                assert!(((left + right) / 2 - mid).abs() <= 1, "{w}x{h}: group {left}..{right} not centred on {mid}");
                assert!(left >= l.strip.0 && right <= l.strip.0 + l.strip.2, "{w}x{h}: group {left}..{right} leaves the table");
            }
            let wide = l.strip.2 - 4;
            let x = l.console_cx;
            assert!(x + group_shift(&l, x, wide, l.strip.2 / 3) - l.strip.2 / 3 >= l.strip.0, "{w}x{h}: a too wide group keeps its left on the table");
        }
    }

    /// At every size a 4:3 two-screen handheld has (and the 16:9 and square ones the renders compare), the parts are in
    /// order top to bottom, inside the screen, and the console and the medium don't meet.
    #[test]
    fn the_deck_fits_every_screen_in_order() {
        for (w, h) in [(1024, 768), (640, 480), (1280, 720), (720, 720), (1280, 960), (1240, 1080), (1920, 1080), (1344, 1892), (1800, 1350)] {
            let l = layout(w, h);
            assert!(l.header_y > 0 && l.header_y + l.header_size < l.table_top, "{w}x{h}: header over the table");
            assert!(l.table_top < l.floor && l.floor < l.strip.1, "{w}x{h}: the table, then the strip");
            assert!(l.strip.0 >= 0 && l.strip.0 + l.strip.2 <= w && l.strip.1 + l.strip.3 <= h, "{w}x{h}: strip off screen");
            assert!(l.title_size + l.line_size * 2 < l.strip.3, "{w}x{h}: two lines and the title fit the strip");
            assert!(l.medium_cx < l.console_cx - l.console_room.0 / 2 + (w as f32 * 0.05) as i32, "{w}x{h}: medium left of the console");
            assert!(l.console_cx + l.console_room.0 / 2 <= w, "{w}x{h}: console room on screen");
        }
        // The first RG DS is the Plus at 5/8: the same picture, smaller.
        let (plus, ds) = (layout(1024, 768), layout(640, 480));
        assert!((ds.k - 0.625).abs() < 1e-3 && (plus.k - 1.0).abs() < 1e-3);
        assert!((ds.floor as f32 / 480.0 - plus.floor as f32 / 768.0).abs() < 0.01);
    }

    /// The box and its medium keep the table's left part at every size: the console's room starts where their lane ends,
    /// so no console, however wide its picture, takes the box's place (the GBA's box was left out on the AYN Thor). A
    /// screen taller than 4:3 raises the table's back edge instead of growing an empty wall: the wall over the table is
    /// never more than half the screen.
    #[test]
    fn the_box_keeps_its_lane_and_the_wall_stays_in_proportion() {
        for (w, h) in [(1024, 768), (640, 480), (1280, 960), (1240, 1080), (1920, 1080), (1800, 1350), (1344, 1892)] {
            let l = layout(w, h);
            assert!(l.lane.0 == l.strip.0 && l.lane.1 > l.lane.0, "{w}x{h}: the lane at the table's left");
            assert!(l.console_cx - l.console_room.0 / 2 >= l.lane.1, "{w}x{h}: the console's room reaches into the box's lane");
            assert!((l.lane.1 - l.lane.0) as f32 >= l.strip.2 as f32 * 0.4, "{w}x{h}: the lane is too narrow for a box and its medium");
            if h * 4 <= w * 3 + 4 || h > w {
                continue;
            }
            assert!(l.table_top * 2 <= h, "{w}x{h}: the wall takes {} of {h} rows", l.table_top);
            let flat = layout(w, w * 3 / 4);
            assert!((l.table_top as f32 / h as f32) < flat.table_top as f32 / (w * 3 / 4) as f32, "{w}x{h}: the horizon isn't higher than on 4:3");
        }
        // Large text needs a taller card: the card grows, the table moves up with it, the lane stays.
        let (normal, large) = (layout_with(1240, 1080, 0), layout_with(1240, 1080, 300));
        assert!(large.strip.3 == 300 && large.floor < normal.floor && large.lane == normal.lane);
    }

    /// The paused deck at every lower panel: Continue large and on screen, the four slots side by side in the window and
    /// apart, each picture inside its card; Swap screens on its own place between Continue and the slots, and the same
    /// layout without it (the player's file keeps only Swap screens' pixels twice). Without slots (pocket-core's pause on
    /// the RG DS Plus) the Continue card stands alone under the name. A thumb's size where the density is known.
    #[test]
    fn the_pause_keeps_its_controls_large_apart_and_on_screen() {
        let t = PauseType { title: 40, line: 27, label: 27, touch: 0, swap_label: 150 };
        let apart = |a: Rect, b: Rect| a.0 + a.2 <= b.0 || b.0 + b.2 <= a.0 || a.1 + a.3 <= b.1 || b.1 + b.3 <= a.1;
        let within = |a: Rect, b: Rect| a.0 >= b.0 && a.1 >= b.1 && a.0 + a.2 <= b.0 + b.2 && a.1 + a.3 <= b.1 + b.3;
        for (w, h) in [(1024, 768), (1280, 960), (1240, 1080), (1920, 1080), (1800, 1350), (1344, 1892), (960, 720)] {
            for large in [false, true] {
                let t = if large { PauseType { title: 52, line: 36, label: 36, swap_label: 320, ..t } } else { t };
                let p = pause_layout(w, h, true, true, t);
                let at = format!("{w}x{h} large {large}");
                let win = p.window.unwrap_or_else(|| panic!("{at}: no window"));
                assert!(within(win, (0, 0, w, h)), "{at}: window {win:?} off screen");
                assert!(within(p.cont, win) && p.cont.2 * 2 >= w, "{at}: Continue {:?}", p.cont);
                let (slots, pics, swap) = (p.slots.unwrap(), p.slot_pics.unwrap(), p.swap.unwrap());
                for i in 0..4 {
                    assert!(within(slots[i], win), "{at}: slot {} {:?} outside the window {win:?}", i + 1, slots[i]);
                    assert!(within(pics[i], slots[i]), "{at}: slot {}'s picture outside its card", i + 1);
                    assert!(apart(slots[i], p.cont) && apart(slots[i], swap), "{at}: slot {} under another control", i + 1);
                    assert!(slots[i + 1..].iter().all(|s| apart(slots[i], *s)), "{at}: slot {} meets the next", i + 1);
                    assert!(p.slot_label_base <= slots[i].1 + slots[i].3, "{at}: slot {}'s name under its card", i + 1);
                }
                assert!(swap.1 >= p.cont.1 + p.cont.3 && swap.1 + swap.3 <= slots[0].1 && within(swap, win), "{at}: Swap {swap:?}");
                assert!(swap.2 >= t.swap_label.min(p.cont.2 / 2), "{at}: Swap screens {swap:?} narrower than its words");
                assert!(p.line_base < win.1 && p.title_base < p.line_base, "{at}: the name over the window");
                let no_swap = pause_layout(w, h, true, false, t);
                assert_eq!((no_swap.swap, PauseLayout { swap: Some(swap), ..no_swap }), (None, p), "{at}: Swap screens moves nothing");
            }
            let alone = pause_layout(w, h, false, false, t);
            assert!(alone.window.is_none() && alone.slots.is_none() && within(alone.cont, (0, 0, w, h)), "{w}x{h}: the card alone");
            assert!(alone.console_room.1 > 0 && alone.floor < alone.title_base, "{w}x{h}: the console over the name");
        }
        let thumb = pause_layout(960, 720, true, false, PauseType { touch: 130, ..t });
        assert!(thumb.cont.3 >= 130 && thumb.slot_pics.unwrap().iter().all(|p| p.3 >= 130), "a thumb's size where the density is known");
    }

    /// A: the medium leaves the table at once (the console is already there), is in by the shelf's own moment, the slot
    /// lights, and the screen is black by the end; Quick is the same, faster. Nothing waits for it above.
    #[test]
    fn the_start_below_runs_on_the_shelf_starts_clock() {
        for cozy in [true, false] {
            let at_rest = moment(Duration::ZERO, cozy);
            assert_eq!((at_rest.fly, at_rest.sink, at_rest.fade), (0.0, 0.0, 0.0), "cozy {cozy}: at rest");
            let len = start_len(cozy);
            let inside = moment(cabinet::in_at(cozy), cozy);
            assert!(inside.fly == 1.0 && inside.sink > 0.98, "cozy {cozy}: in at the shelf's moment {inside:?}");
            assert!(inside.fade == 0.0, "cozy {cozy}: no fade before it is in");
            assert_eq!(moment(len, cozy).fade, 1.0, "cozy {cozy}: black at the end");
            let half = moment(cabinet::in_at(cozy) / 2, cozy);
            assert!(half.fly > 0.0 && half.fly < 1.0, "cozy {cozy}: on its way half way {half:?}");
        }
        assert!(start_len(true) <= Duration::from_millis(1700) && start_len(false) <= Duration::from_millis(500));
        assert!(start_len(false) < start_len(true));
    }

    /// A game ends: the medium starts in its slot on a black screen, comes up out of it, flies back to the table and lies
    /// there at rest at the end, as the deck shows it; Quick is the same, faster.
    #[test]
    fn the_eject_takes_the_medium_back_to_the_table() {
        for cozy in [true, false] {
            let first = eject_moment(Duration::ZERO, cozy);
            assert_eq!((first.fly, first.sink, first.fade), (1.0, 1.0, 1.0), "cozy {cozy}: in the slot, black {first:?}");
            let up = eject_moment(eject_len(cozy) * 2 / 5, cozy);
            assert!(up.sink < 0.01 && up.fly > 0.99 && up.fade == 0.0, "cozy {cozy}: out of the slot first {up:?}");
            let end = eject_moment(eject_len(cozy), cozy);
            assert_eq!((end.fly, end.sink, end.glow, end.fade), (0.0, 0.0, 0.0, 0.0), "cozy {cozy}: at rest at the end");
            let mut last = first.fly;
            for i in 0..=20 {
                let m = eject_moment(eject_len(cozy) * i / 20, cozy);
                assert!(m.fly <= last + 1e-6, "cozy {cozy}: never back towards the console {m:?}");
                last = m.fly;
            }
        }
        assert!(eject_len(false) < eject_len(true) && eject_len(true) <= Duration::from_secs(1));
    }

    /// The medium never vanishes on its way: between the table and the slot (not yet sinking, or risen out again) it is
    /// drawn whole, in the start and in the eject; only going in or coming out of the slot is it cut at the slot's edge.
    /// (Cut from half way before, so the cartridge disappeared half way to the slot and on the way back.)
    #[test]
    fn the_medium_is_whole_on_its_way() {
        for cozy in [true, false] {
            for i in 0..=40 {
                for m in [moment(start_len(cozy) * i / 40, cozy), eject_moment(eject_len(cozy) * i / 40, cozy)] {
                    if m.fly > 0.0 && m.fly < 1.0 && m.sink == 0.0 {
                        assert!(!cut_at_slot(&m), "cozy {cozy}: cut on its way {m:?}");
                    }
                }
            }
            assert!(cut_at_slot(&eject_moment(Duration::ZERO, cozy)), "in the slot at the eject's start");
        }
        assert!(cut_at_slot(&IN_SLOT));
    }

    /// Every medium is narrower than its console, a card much narrower, a home console's cartridge the widest.
    #[test]
    fn the_medium_keeps_its_real_share_of_its_console() {
        use crate::media::Game;
        for kind in [Game::Card, Game::Umd, Game::Gba, Game::Snes, Game::Nes, Game::N64] {
            for handheld in [true, false] {
                let s = medium_share(kind, handheld);
                assert!(s > 0.15 && s < 0.6, "{kind:?}: {s}");
            }
        }
        assert!(medium_share(Game::Card, true) < medium_share(Game::Gba, true));
        assert!(medium_share(Game::Gba, true) < medium_share(Game::Snes, false));
    }

    /// The strip never shows an empty second line: what the case knows and the slots, or nothing at all.
    #[test]
    fn the_strip_says_what_is_known_and_nothing_empty() {
        assert_eq!(knows_line(Some("Crono Lv. 24"), Some((3, 8))).as_deref(), Some("Crono Lv. 24 · 3 of 8 save slots"));
        assert_eq!(knows_line(None, Some((0, 8))), None, "empty slots: the play line says it");
        assert_eq!(knows_line(None, Some((1, 8))).as_deref(), Some("1 of 8 save slots"));
        assert_eq!(knows_line(Some("  "), None), None);
        assert_eq!(knows_line(None, Some((0, 0))), None, "a game without slots (RetroArch, standalone)");
    }

    /// Real Retroid Pocket Duo lower panel (1280x960, density 320 dpi, FLAG_PRESENTATION): native 1:1 canvas,
    /// clean density scaling in Normal and Large text, and crisp non-overlapping deck and pause layouts.
    #[test]
    fn retroid_duo_1280x960_density_320_scales_cleanly_in_normal_and_large() {
        let panel = (1280u32, 960u32);
        assert_eq!(crate::scaled_layout::logical_size_for(panel, true), panel, "1280x960 draws natively 1:1");
        let ppi = crate::type_scale::android_ppi_from(320.0, 320.0, 320.0, panel).unwrap();
        assert_eq!(ppi, 320.0);
        let density = crate::type_scale::density_from_ppi(ppi, panel, panel).unwrap();
        let touch = (density * crate::type_scale::BRICK_PX_PER_MM * TOUCH_MM).round() as i32;
        assert!((100..=130).contains(&touch), "9 mm thumb target at 320 dpi should be ~113 px, got {touch}");

        let prev_size = crate::type_scale::get();
        let prev_ppi = crate::type_scale::second_ppi();
        crate::type_scale::set_second_ppi(Some(ppi));
        for size in [crate::settings::TextSize::Normal, crate::settings::TextSize::Large] {
            crate::type_scale::set(size);
            let ((title_px, line_px), used) = crate::type_scale::on_second_display(panel, panel, || {
                (crate::type_scale::px(40) as i32, crate::type_scale::px(27) as i32)
            });
            assert!(used);
            assert!(title_px >= 40 && line_px >= 27, "{size:?}: {title_px}/{line_px}");
            let base = layout(1280, 960);
            let px = |n: f32| (n * base.k).round() as i32;
            let frame = 2 * crate::retro::frame_inset(crate::retro::U);
            let need = title_px + 2 * (px(12.0) + line_px) - px(3.0) + 2 * px(16.0) + frame;
            let l = layout_with(1280, 960, need);
            assert!(l.table_top < l.floor && l.floor < l.strip.1, "{size:?}: table above strip");
            assert!(l.strip.1 + l.strip.3 <= 960 && l.strip.3 >= need, "{size:?}: strip fits all lines");
            assert!(l.console_room.0 > 500 && l.console_room.1 > 350, "{size:?}: ample console room {:?}", l.console_room);
            let p = pause_layout(1280, 960, true, true, PauseType { title: title_px, line: line_px, label: line_px, touch, swap_label: 240 });
            let win = p.window.unwrap();
            assert!(win.1 > p.line_base && p.title_base < p.line_base && p.console_room.1 > 0, "{size:?}: pause hierarchy");
            assert!(p.cont.3 >= touch, "{size:?}: Continue >= 9 mm thumb target");
        }
        crate::type_scale::set_second_ppi(prev_ppi);
        crate::type_scale::set(prev_size);
    }

    #[test]
    fn rear_slot_occlusion_and_flight_arc() {
        let rest = Moment { fly: 0.0, sink: 0.0, glow: 0.0, fade: 0.0 };
        let flying = Moment { fly: 0.5, sink: 0.0, glow: 0.0, fade: 0.0 };
        let over = Moment { fly: 1.0, sink: 0.0, glow: 0.0, fade: 0.0 };
        let sinking = Moment { fly: 1.0, sink: 0.4, glow: 0.0, fade: 0.0 };
        assert!(!medium_behind_console(&rest, true));
        assert!(medium_behind_console(&flying, true), "rear-slot flight stays behind the console to prevent a mid-air front-to-back snap");
        assert!(medium_behind_console(&over, true));
        assert!(medium_behind_console(&sinking, true));
        assert!(medium_behind_console(&IN_SLOT, true));
        assert!(!medium_behind_console(&sinking, false));
        assert!(!medium_behind_console(&IN_SLOT, false));
        assert_eq!(rear_flight(0.0), (0.0, 0.0));
        assert_eq!(rear_flight(1.0), (1.0, 1.0));
        let (ax, ay) = rear_flight(0.5);
        assert!(ay > 0.8 && ax < 0.35 && ay < 1.0, "lifts vertically beside the handheld before crossing horizontally: ({ax}, {ay})");
    }

    /// Upright optical consoles (PS2, Wii) and wide-controller pictures (PS1) must never shrink a 12 cm disc to a tiny
    /// coin beside its DVD/CD box, while an 8 cm GameCube mini disc stays proportionally smaller than every 12 cm disc.
    #[test]
    fn upright_and_flat_disc_consoles_keep_realistic_disc_proportions() {
        use crate::media::{Game, Medium};
        let disc_systems = ["ps2", "wii", "psx", "ps3", "wiiu", "dreamcast", "saturn", "xbox", "3do", "neocd", "segacd", "pcenginecd"];
        for (w, h) in [(1280, 960), (1024, 768), (640, 480), (1240, 1080), (1920, 1080)] {
            let l = layout(w, h);
            let lane_w = (l.lane.1 - l.lane.0) as f32;
            let lane_max = lane_w * 0.45;
            let max_box_w = (w as f32 * 0.26).min(lane_w * 0.62);
            let max_box_h = (h as f32 * 0.40).min(l.floor as f32 - h as f32 * 0.08);
            let box_w_of = |m: Medium| {
                let (mw, mh) = m.mm();
                let f = (max_box_w / mw).min(max_box_h / mh);
                (mw * f).round().max(1.0) as i32
            };

            let gc_sp = crate::system_art::scene_get("gamecube").expect("gamecube").fitted(l.console_room.0, l.console_room.1);
            let gc_box = box_w_of(Medium::of("gamecube"));
            let gc_w = deck_medium_width(Game::MiniDisc, false, (gc_sp.w as i32, gc_sp.h as i32), crate::insert_scene::slot_of("gamecube").body, Some(gc_box), lane_max);
            let gc_ratio = gc_w as f32 / gc_box as f32;
            assert!((0.45..=0.62).contains(&gc_ratio), "{w}x{h} gamecube: mini disc {gc_w} vs box {gc_box} ({gc_ratio:.2})");

            for sys in disc_systems {
                let sp = crate::system_art::scene_get(sys).expect(sys).fitted(l.console_room.0, l.console_room.1);
                let body = crate::insert_scene::slot_of(sys).body;
                let bw = box_w_of(Medium::of(sys));
                let dw = deck_medium_width(Game::Disc, false, (sp.w as i32, sp.h as i32), body, Some(bw), lane_max);
                let ratio = dw as f32 / bw as f32;
                assert!((0.68..=0.86).contains(&ratio), "{w}x{h} {sys}: 12 cm disc {dw} vs box {bw} ({ratio:.2})");
                assert!(dw > gc_w, "{w}x{h} {sys}: 12 cm disc ({dw}) must be larger than 8 cm GameCube mini disc ({gc_w})");
            }
        }
        assert!(medium_share(Game::MiniDisc, false) < medium_share(Game::Disc, false));
    }

    /// The unified deck rig timeline drives Rest, Start, Paused, and Eject consistently across every mechanism class
    /// (lid, tray, cartridge, front-loader door, clamshell, and front-turning handheld) in Cozy and Quick.
    #[test]
    fn rig_deck_timeline_covers_rest_start_paused_and_eject() {
        use crate::insert_rig as ir;
        use crate::media::Game;
        let samples = [
            ("ps2", Game::Disc),
            ("gamecube", Game::MiniDisc),
            ("psx", Game::Disc),
            ("gba-sp", Game::Gba),
            ("nds", Game::Card),
            ("snes", Game::Snes),
            ("nes", Game::Nes),
            ("psp", Game::Umd),
        ];
        for (sys, kind) in samples {
            let f = ir::files(sys, kind).unwrap_or_else(|| panic!("{sys}: rig files"));
            let has_front = f.front.is_some();
            let (rest, rest_cl) = rig_rest_pose(has_front);
            assert_eq!((rest.fly, rest.drop, rest.open, rest.led, rest_cl), (0.0, 0.0, 0.0, 0.0, 0.0), "{sys}: rest");
            for cozy in [true, false] {
                let (s0, cl0, f0) = rig_start_pose(&f.rig, has_front, Duration::ZERO, cozy);
                assert_eq!((s0.fly, s0.drop, s0.open, cl0, f0), (0.0, 0.0, 0.0, 0.0, 0.0), "{sys} cozy={cozy}: start 0");
                let in_at = cabinet::in_at(cozy);
                let (sin, clin, fin) = rig_start_pose(&f.rig, has_front, in_at, cozy);
                assert_eq!((sin.fly, sin.drop, sin.landed, fin), (1.0, 1.0, 1.0, 0.0), "{sys} cozy={cozy}: seated at in_at");
                if f.rig.clamshell.is_some() {
                    assert_eq!(clin, 1.0, "{sys}: clamshell open before insertion");
                }
                if cozy && f.rig.kind() != ir::Kind::Cart {
                    let (open_p, _, _) = rig_start_pose(&f.rig, has_front, Duration::from_millis(740), true);
                    assert!(open_p.open > 0.95, "{sys}: mechanism open before drop ({:?})", open_p.open);
                    let shut_at = cabinet::IN_AT_COZY + ir::SHUT_AFTER;
                    let (shut_p, _, shut_f) = rig_start_pose(&f.rig, has_front, shut_at, true);
                    assert!(shut_p.open.abs() < 0.02 && shut_p.shut_in && shut_f == 0.0, "{sys}: shuts before fade");
                }
                let (_, _, end_f) = rig_start_pose(&f.rig, has_front, start_len(cozy), cozy);
                assert_eq!(end_f, 1.0, "{sys} cozy={cozy}: black at start_len");

                let (e0, _, ef0) = rig_eject_pose(&f.rig, has_front, Duration::ZERO, cozy);
                assert_eq!((e0.fly, e0.drop, ef0), (1.0, 1.0, 1.0), "{sys} cozy={cozy}: eject starts seated in black");
                if cozy && f.rig.kind() != ir::Kind::Cart && !has_front {
                    let (emid, _, _) = rig_eject_pose(&f.rig, has_front, Duration::from_millis(180), true);
                    assert!(emid.open > 0.85, "{sys}: eject opens lid/tray/door ({:?})", emid.open);
                }
                let (eend, ecl, efend) = rig_eject_pose(&f.rig, has_front, eject_len(cozy), cozy);
                assert_eq!((eend, ecl, efend), (rest, rest_cl, 0.0), "{sys} cozy={cozy}: eject ends bit-for-bit at rest");
            }
            let (paused, pcl) = rig_paused_pose(&f.rig, has_front);
            assert_eq!((paused.fly, paused.drop, paused.open, paused.led), (1.0, 1.0, 0.0, 1.0), "{sys}: paused");
            assert_eq!(paused.shut_in, f.rig.kind() != ir::Kind::Cart, "{sys}: paused shut_in");
            assert_eq!(pcl, if f.rig.clamshell.is_some() { 1.0 } else { 0.0 }, "{sys}: paused clamshell");
        }
    }

    /// Every compiled-in rig fits cleanly inside the deck's console room on both Duo (1280x960) and RG DS Plus (1024x768).
    #[test]
    fn every_compiled_rig_fits_inside_the_deck_console_room() {
        use crate::media::Game;
        for (w, h) in [(1280, 960), (1024, 768)] {
            let room = layout(w, h).console_room;
            for id in crate::insert_rig::rig_ids() {
                let kind = if id == "snes-us" { Game::SnesUs } else { Game::of(id, "test.rom") };
                let blocks = crate::insert_scene::rig_blocks_in(id, kind, room).unwrap_or_else(|| panic!("{id}: no blocks"));
                let (aw, ah) = crate::insert_rig::base_size(id, kind).unwrap();
                let (sw, sh) = ((aw as f32 * blocks).round() as i32, (ah as f32 * blocks).round() as i32);
                assert!(sw <= room.0 + 1 && sh <= room.1 + 1, "{w}x{h} {id}: {sw}x{sh} exceeds room {room:?}");
            }
        }
    }

    /// The deck's console for `system` at the deck's size for a `w` x `h` lower screen, as `app_console_deck` fits it.
    fn deck_sprite(system: &str, (w, h): (i32, i32)) -> crate::system_art::Sprite {
        let room = layout(w, h).console_room;
        crate::system_art::scene_get(system).unwrap_or_else(|| panic!("{system}: a picture")).fitted_to_room(room.0, room.1)
    }

    /// Red, green and blue as a player sees them (each a clear majority over the other two channels).
    fn hue(p: u32) -> Option<char> {
        let (r, g, b) = ((p >> 16 & 0xff) as i32, (p >> 8 & 0xff) as i32, (p & 0xff) as i32);
        if r > 150 && r > g + 80 && r > b + 80 {
            Some('r')
        } else if g > 150 && g > r + 80 && g > b + 80 {
            Some('g')
        } else if b > 150 && b > r + 80 && b > g + 80 {
            Some('b')
        } else {
            None
        }
    }

    /// Every handheld on the deck (the Retroid Pocket Duo's 1280x960 lower panel, the RG DS Plus's 1024x768, the first RG
    /// DS's 640x480, a 1920x1080 one) shows the game's picture in its display: the picture fills the glass, the console
    /// around it keeps every pixel, and a DS or 3DS shows the frame's top half in its top screen and its bottom half in
    /// its bottom screen, each tilted as the console stands (two glasses, not one picture stretched over the hinge).
    #[test]
    fn a_handheld_on_the_deck_shows_the_game_in_its_display() {
        const HANDHELDS: &[&str] = &["nds", "3ds", "gb", "gbc", "gba", "psp", "gamegear", "ngpc", "wonderswan", "atarilynx", "pokemini", "psvita"];
        // A two-screen frame: red above, blue below (the DS's 256x384 as an emulator keeps it); a one-screen frame green.
        let two = crate::image::Image { w: 256, h: 384, px: (0..256 * 384).map(|i| if i / 256 < 192 { 0xe02020 } else { 0x2020e0 }).collect() };
        let one = crate::image::Image { w: 240, h: 160, px: vec![0x20d020; 240 * 160] };
        for size in [(1280, 960), (1024, 768), (640, 480), (1920, 1080)] {
            for &system in HANDHELDS {
                let sp = deck_sprite(system, size);
                let glass = console_glass(system, &sp).unwrap_or_else(|| panic!("{system} at {size:?}: its display is found on the deck's console"));
                let dual = matches!(system, "nds" | "3ds");
                assert_eq!(matches!(glass.quad, Some(crate::cabinet_tv::ScreenQuads::Two(_))), dual, "{system} at {size:?}: {:?}", glass.quad);
                let screen = crate::cabinet_tv::lcd_for(if dual { &two } else { &one }, glass.at.2, glass.at.3, glass.quad);
                let lit = lit_console(&sp, &glass, &screen);
                assert_eq!((lit.w, lit.h), (sp.w, sp.h));
                let (gx, gy, gw, _) = glass.at;
                let in_glass = |x: i32, y: i32| x >= gx && y >= gy && x < gx + gw && glass.mask.get(((y - gy) * gw + x - gx) as usize).copied().unwrap_or(false);
                let (mut outside_changed, mut glass_px, mut seen) = (0usize, 0usize, std::collections::HashMap::<char, (usize, i64)>::new());
                for y in 0..sp.h as i32 {
                    for x in 0..sp.w as i32 {
                        let i = (y * sp.w as i32 + x) as usize;
                        if !in_glass(x, y) {
                            outside_changed += usize::from(lit.px[i] != sp.px[i]);
                            continue;
                        }
                        glass_px += 1;
                        if let Some(c) = hue(lit.px[i]) {
                            let e = seen.entry(c).or_default();
                            *e = (e.0 + 1, e.1 + y as i64);
                        }
                    }
                }
                assert_eq!(outside_changed, 0, "{system} at {size:?}: the console around its display stays as it is");
                let count = |c: char| seen.get(&c).map_or(0, |e| e.0);
                let mean_y = |c: char| seen.get(&c).map_or(0, |e| e.1 / e.0.max(1) as i64);
                if dual {
                    let (red, blue) = (count('r'), count('b'));
                    assert!(red * 4 >= glass_px && blue * 4 >= glass_px, "{system} at {size:?}: both screens show their half (red {red}, blue {blue} of {glass_px})");
                    assert!(red + blue >= glass_px * 4 / 5, "{system} at {size:?}: the picture fills both screens ({} of {glass_px})", red + blue);
                    assert!(mean_y('r') < mean_y('b'), "{system} at {size:?}: the frame's top half in the top screen");
                } else {
                    assert!(count('g') >= glass_px * 4 / 5, "{system} at {size:?}: the picture fills the display ({} of {glass_px})", count('g'));
                }
            }
        }
    }

    /// The game's picture lights up a one-screen handheld's whole screen on its plain picture (the TV's handheld,
    /// `cabinet_tv::handheld`, finds its glass there as `console_glass` does): what shows green fills the four-cornered
    /// piece its own corners span, corners and all. The PSP's and the Vita's glass carry a drawn reflection in
    /// lighter shades; the glass was only the darker part, so a PSP game's picture showed as a triangle in the lower
    /// right of the screen.
    #[test]
    fn a_handheld_s_whole_screen_shows_the_game_square_in_it() {
        const ONE_SCREEN: &[&str] = &["gb", "gbc", "gba", "psp", "psvita", "gamegear", "ngpc", "wonderswan", "atarilynx", "pokemini"];
        let one = crate::image::Image { w: 480, h: 272, px: vec![0x20d020; 480 * 272] };
        for &system in ONE_SCREEN {
            let sp = crate::system_art::scene_get(system).expect(system);
            let glass = console_glass(system, sp).unwrap_or_else(|| panic!("{system}: its display"));
            let screen = crate::cabinet_tv::lcd_for(&one, glass.at.2, glass.at.3, glass.quad);
            let lit = lit_console(sp, &glass, &screen);
            let (w, h) = (sp.w as i32, sp.h as i32);
            // In the glass's box (the PSP's power light is green too).
            let (gx, gy, gw, gh) = glass.at;
            let green: Vec<bool> = lit.px.iter().enumerate().map(|(i, &p)| {
                let (x, y) = (i as i32 % w, i as i32 / w);
                x >= gx && y >= gy && x < gx + gw && y < gy + gh && hue(p) == Some('g')
            }).collect();
            // Along its own corners (`cabinet_tv::glass_quad`: its top edge and its sides, sheared as a picture seen
            // three-quarter or in perspective shows them), the picture fills the four-cornered piece they span.
            let q = crate::cabinet_tv::glass_quad(&green, w, h).unwrap_or_else(|| panic!("{system}: the picture in pieces"));
            let unit = |a: (i32, i32), b: (i32, i32)| {
                let d = ((b.0 - a.0) as f32, (b.1 - a.1) as f32);
                let l = d.0.hypot(d.1).max(1e-3);
                (d.0 / l, d.1 / l)
            };
            let (u, v) = (unit(q[0], q[1]), unit(q[0], q[3]));
            let det = u.0 * v.1 - u.1 * v.0;
            let (mut n, mut p0, mut p1, mut q0, mut q1) = (0usize, f32::MAX, f32::MIN, f32::MAX, f32::MIN);
            for (i, _) in green.iter().enumerate().filter(|(_, g)| **g) {
                let (x, y) = ((i as i32 % w) as f32 + 0.5, (i as i32 / w) as f32 + 0.5);
                let (p, q) = ((x * v.1 - y * v.0) / det, (u.0 * y - u.1 * x) / det);
                (n, p0, p1, q0, q1) = (n + 1, p0.min(p), p1.max(p), q0.min(q), q1.max(q));
            }
            assert!(n > 0, "{system}: no picture on its screen");
            let area = (p1 - p0 + 1.0) * (q1 - q0 + 1.0) * det.abs();
            assert!(n as f32 >= area * 0.9, "{system}: the picture fills {n} of the {area:.0} pixels of its rectangle on the screen");
        }
    }

    /// A console without a display of its own (a home console, a computer, the arcade cabinet) shows no picture on the
    /// deck: nothing is laid over it.
    #[test]
    fn a_console_without_a_display_keeps_its_picture() {
        for system in ["snes", "psx", "n64", "megadrive", "amiga", "arcade"] {
            let sp = deck_sprite(system, (1280, 960));
            assert!(console_glass(system, &sp).is_none(), "{system}: no display to light");
        }
    }

    /// On the deck the PSP's UMD goes in at the back, behind the console, as the DS's card does; the shelf start's plain
    /// animation keeps showing none (its PSP takes the UMD in its rig, turned round), and the systems with no medium to
    /// show still show none on the deck.
    #[test]
    fn the_deck_shows_the_psp_s_umd_going_in_behind_it() {
        use crate::media::Game;
        for system in ["psp", "pspminis"] {
            let ff = cabinet::FormFactor::of(system);
            let game = Game::of(crate::insert_scene::scene_system(system), "Game.iso");
            assert!(!shows_no_medium(system), "{system}: its UMD is on the deck's table");
            assert!(rear_slot(system, game, ff), "{system}: its UMD goes in behind the console");
            assert_eq!(rear_depth(system, game, ff), 1.0, "{system}: all the way in, its door closes over it");
            assert!(crate::insert_scene::lights_up_only(crate::insert_scene::scene_system(system)), "{system}: the shelf start's plain animation is left as it is");
        }
        for system in ["arcade", "msx", "j2me", "zx81"] {
            assert!(shows_no_medium(system), "{system}: nothing goes in on the deck either");
        }
        for system in ["snes", "psx", "n64"] {
            assert!(!rear_slot(system, Game::of(system, "Game.rom"), cabinet::FormFactor::of(system)), "{system}: its slot is on top, in front");
        }
    }

    /// The handhelds whose cartridge or card goes in at their back. Their pictures are drawn turned (the DS, the Game
    /// Gear) or seen three-quarter (the Game Boy): the medium follows the case's own axes, never the picture's.
    const REAR_SLOT: [&str; 12] = ["gba", "nds", "3ds", "gamegear", "ngpc", "wonderswan", "gb", "gbc", "psp", "psvita", "atarilynx", "pokemini"];

    fn deg(d: (f32, f32)) -> f32 {
        d.1.atan2(d.0).to_degrees()
    }

    #[test]
    fn handheld_axes_run_along_the_screen_not_the_picture_or_its_shoulders() {
        // The plain pictures (the Lynx and the Pokémon mini show their rig's photographed picture on the deck).
        for system in REAR_SLOT.into_iter().filter(|s| !matches!(*s, "atarilynx" | "pokemini")) {
            // At the picture's own pixels, as the deck measures them (`app_console_deck::deck_axes`).
            let sp = crate::system_art::scene_get(system).expect(system);
            let glass = console_glass(system, sp);
            let (u, v) = handheld_axes(sp, glass.as_ref()).unwrap_or_else(|| panic!("{system}: no axes"));
            // Every one of them is drawn tilted: a cartridge square to the picture stands crooked against it.
            let slant = deg(u);
            assert!((8.0..=24.0).contains(&slant), "{system}: the top edge runs at {slant:.1} degrees");
            // The screen and the outline's straight top through the middle agree on it (a shoulder button or a cartridge
            // hump at the ends tips neither).
            let outline = top_edge_angle(sp).expect(system).to_degrees();
            assert!((slant - outline).abs() <= 3.5, "{system}: screen {slant:.1} against outline {outline:.1} degrees");
            // Sides run down the case, never up or flat; the Game Boys' stand upright under their slanted top (the
            // picture is three-quarter), the DS's are square to its turned top (the whole picture is turned).
            assert!(v.1 > 0.9, "{system}: sides {v:?}");
            if matches!(system, "gb" | "gbc") {
                assert!(v.0.abs() <= 0.03, "{system}: upright sides {v:?}");
            }
            if matches!(system, "nds" | "3ds") {
                assert!((deg(v) - 90.0 - slant).abs() <= 3.0, "{system}: sides at {:.1} against top {slant:.1}", deg(v) - 90.0);
            }
        }
    }

    /// The shelf start's rigs carry their seat in data (`rig.json`): each rear-slot handheld's cartridge or card lies along
    /// its screen's top edge, goes in down the screen's sides, and comes down onto the slot along that same line.
    #[test]
    fn shelf_rear_slot_seats_follow_each_handheld_s_own_glass() {
        use crate::media::Game;
        let (mut checked, mut wrong) = (0, Vec::new());
        for system in REAR_SLOT {
            let game = Game::of(system, "x.rom");
            let Some(f) = crate::insert_rig::files(system, game) else { continue };
            // The picture the shelf start draws and the seat that goes with it.
            let (data, seat, display): (&[u8], _, _) = match (f.rig.pixel_rig, f.pixel_frames.as_ref()) {
                (Some(p), Some(frames)) => {
                    let closed_glass = matches!(p.effective_mode(), crate::insert_rig::PixelMode::SlotFeed | crate::insert_rig::PixelMode::UmdFlip);
                    (if closed_glass { frames.closed.as_ref() } else { frames.open.as_ref() }, p.seat, p.display)
                }
                _ => (f.base.as_ref(), f.rig.seat, f.rig.display),
            };
            if !f.rig.behind && system != "psp" {
                continue;
            }
            let Some(display) = display else { continue };
            let art = crate::system_art::decode(data).expect(system);
            let (w, h) = (art.w as i32, art.h as i32);
            let mask = crate::insert_rig::display_mask(&art.px, w as usize, h as usize, [display.a], display.fuzz);
            // The glass's own box, as `handheld_body` hands it to `glass_quad` on the deck.
            let on: Vec<(i32, i32)> = (0..w * h).filter(|&i| mask[i as usize]).map(|i| (i % w, i / w)).collect();
            let (x0, y0) = (on.iter().map(|p| p.0).min().unwrap(), on.iter().map(|p| p.1).min().unwrap());
            let (bw, bh) = (on.iter().map(|p| p.0).max().unwrap() - x0 + 1, on.iter().map(|p| p.1).max().unwrap() - y0 + 1);
            let mut boxed = vec![false; (bw * bh) as usize];
            for (x, y) in on {
                boxed[((y - y0) * bw + x - x0) as usize] = true;
            }
            let quad = crate::cabinet_tv::glass_quad(&boxed, bw, bh).unwrap_or_else(|| panic!("{system}: its glass"));
            let glass = Glass { at: (x0, y0, bw, bh), mask: boxed, quad: Some(crate::cabinet_tv::ScreenQuads::One(quad)) };
            let (u, v) = handheld_axes(&art, Some(&glass)).expect(system);
            let off_u = deg(seat.u) - deg(u);
            let off_v = deg(seat.v) - deg(v);
            let travel = (seat.at.0 - seat.hover.0, seat.at.1 - seat.hover.1);
            let off_drop = deg(travel) - deg(v);
            if system == "psp" {
                // The UMD's door turns with the PSP's back (its own mechanism): only its slant is the PSP's.
                assert!(off_u.abs() <= 2.0, "psp: the UMD lies {off_u:.1} degrees off the screen's top edge");
                checked += 1;
                continue;
            }
            if off_u.abs() > 1.0 {
                wrong.push(format!("{system}: the cartridge lies {off_u:.1} degrees off the screen's top edge"));
            }
            // The Lynx's and the Pokémon mini's photographed screens are drawn in perspective, their sides leaning more
            // than square to their top: the card keeps its own square shape and goes in down those sides.
            if off_v.abs() > 1.5 && !matches!(system, "atarilynx" | "pokemini") {
                wrong.push(format!("{system}: its sides run {off_v:.1} degrees off the screen's"));
            }
            if off_drop.abs() > 1.5 || travel.1 <= 0.0 {
                wrong.push(format!("{system}: it comes down {off_drop:.1} degrees off the handheld's sides"));
            }
            checked += 1;
        }
        assert!(wrong.is_empty(), "{wrong:#?}");
        assert!(checked >= 11, "checked {checked} rear-slot seats");
    }


    /// `(p, q)` of `d` along `u` and `v`.
    fn along((u, v): ((f32, f32), (f32, f32)), d: (f32, f32)) -> (f32, f32) {
        let det = u.0 * v.1 - u.1 * v.0;
        ((d.0 * v.1 - d.1 * v.0) / det, (u.0 * d.1 - u.1 * d.0) / det)
    }

    fn solid(sp: &crate::system_art::Sprite, (x, y): (f32, f32)) -> bool {
        let (x, y) = (x.floor() as i32, y.floor() as i32);
        x >= 0 && y >= 0 && x < sp.w as i32 && y < sp.h as i32 && sp.px[(y as u32 * sp.w + x as u32) as usize] >> 24 > 128
    }

    /// How far the edge from `a` to `b` stands out over the shell of `sp` (picture pixels, 0: under its outline all
    /// along): for points along it, the distance down `down` (a unit vector) to the shell's first solid pixel.
    fn standing_out(sp: &crate::system_art::Sprite, a: (f32, f32), b: (f32, f32), down: (f32, f32)) -> f32 {
        let mut most = 0.0f32;
        for i in 0..=40 {
            let t = i as f32 / 40.0;
            let p = (a.0 + (b.0 - a.0) * t, a.1 + (b.1 - a.1) * t);
            // Half a pixel in: the edge itself lies on its own row.
            let start = (p.0 + 0.5 * down.0, p.1 + 0.5 * down.1);
            let out = (0..400).map(|s| s as f32 * 0.5).find(|&q| solid(sp, (start.0 + q * down.0, start.1 + q * down.1))).unwrap_or(200.0);
            most = most.max(out);
        }
        most
    }

    /// The picture a rig `f` draws at the end of a start (the pixel-art frame with its display, or the photographed base)
    /// with its seat and its screen's glass at that picture's own pixels (as `handheld_body` hands it to `glass_quad`).
    fn rig_picture(f: &crate::insert_rig::Files, pixel: bool) -> Option<(crate::system_art::Sprite, crate::insert_rig::Seat, Glass)> {
        let (data, seat, display): (&[u8], _, _) = match (pixel, f.rig.pixel_rig, f.pixel_frames.as_ref()) {
            (true, Some(p), Some(frames)) => {
                let closed_glass = matches!(p.effective_mode(), crate::insert_rig::PixelMode::SlotFeed | crate::insert_rig::PixelMode::UmdFlip);
                (if closed_glass { frames.closed.as_ref() } else { frames.open.as_ref() }, p.seat, p.display)
            }
            (true, _, _) => return None,
            (false, _, _) => (f.base.as_ref(), f.rig.seat, f.rig.display),
        };
        let display = display?;
        let art = crate::system_art::decode(data)?;
        let (w, h) = (art.w as i32, art.h as i32);
        let mask = crate::insert_rig::display_mask(&art.px, w as usize, h as usize, [display.a], display.fuzz);
        let on: Vec<(i32, i32)> = (0..w * h).filter(|&i| mask[i as usize]).map(|i| (i % w, i / w)).collect();
        let (x0, y0) = (on.iter().map(|p| p.0).min()?, on.iter().map(|p| p.1).min()?);
        let (bw, bh) = (on.iter().map(|p| p.0).max()? - x0 + 1, on.iter().map(|p| p.1).max()? - y0 + 1);
        let mut boxed = vec![false; (bw * bh) as usize];
        for (x, y) in on {
            boxed[((y - y0) * bw + x - x0) as usize] = true;
        }
        let quad = crate::cabinet_tv::glass_quad(&boxed, bw, bh).map(crate::cabinet_tv::ScreenQuads::One);
        Some((art, seat, Glass { at: (x0, y0, bw, bh), mask: boxed, quad }))
    }

    /// Every handheld's rig, in every colour, as the shelf start and the deck both draw it (`insert_rig::is_desk_pixel_rig`):
    /// its cartridge or card sits square behind the middle of its screen (the Vita's left of it, as on the PCH-1000)
    /// and, in, all of it is behind the case: its top edge under the outline across its whole width (a real handheld's
    /// cartridge closes flush with its case). The pixel-art frames and the photographed rigs a colour draws (the GBA's,
    /// the GBC's, the DS's and the 3DS's colours) alike. Before, the Game Boy's and the GBC's cartridges sat 10 to 11
    /// pixels right of the screen's middle and stood 23 to 26 out over the top, the Lynx's card 57 right of it. The
    /// PSP's UMD goes into the door on its back (its own mechanism, `shelf_rear_slot_seats_follow_…`).
    #[test]
    fn every_handheld_rig_and_colour_seats_its_medium_behind_the_screen_s_middle_and_flush() {
        let (mut checked, mut wrong) = (0, Vec::new());
        for id in crate::insert_rig::HANDHELD_RIGS {
            if matches!(id, "psp" | "gba-sp") {
                continue;
            }
            let default = crate::insert_rig::files_of(id, None).unwrap_or_else(|| panic!("{id}: its rig"));
            assert!(default.rig.behind, "{id}: its medium goes in behind it");
            // What is drawn: the pixel-art frames where the rig has them in that colour, else the photographed base.
            let mut variants = vec![(id.to_string(), default)];
            for colour in crate::system_art::colours_of(id) {
                variants.push((format!("{id} {}", colour.id), crate::insert_rig::files_of(id, Some(colour.rig())).expect(id)));
            }
            for (name, f) in variants {
                let pixel = f.rig.pixel_rig.is_some() && f.pixel_frames.is_some();
                let (art, seat, glass) = rig_picture(&f, pixel).unwrap_or_else(|| panic!("{name}: its picture and display"));
                let axes = handheld_axes(&art, Some(&glass)).unwrap_or_else(|| panic!("{name}: axes"));
                let ((gx, gy), gw) = glass_middle(&glass).unwrap();
                // The middle of its top edge, what shows over the case on its way in (the Lynx's and the Pokémon mini's
                // card is square, their screens' sides lean in perspective: its middle is not on that line).
                let (p, _) = along(axes, (seat.at.0 - seat.v.0 - gx, seat.at.1 - seat.v.1 - gy));
                let want = rear_slot_off_middle(id) * gw;
                let unit = |d: (f32, f32)| {
                    let n = d.0.hypot(d.1);
                    (d.0 / n, d.1 / n)
                };
                let top = (seat.at.0 - seat.v.0, seat.at.1 - seat.v.1);
                let out = standing_out(&art, (top.0 - seat.u.0, top.1 - seat.u.1), (top.0 + seat.u.0, top.1 + seat.u.1), unit(seat.v));
                println!("{name}: middle {p:+.1} px from the screen's (wants {want:+.1}), stands out {out:.1} px");
                if (p - want).abs() > 1.0 {
                    wrong.push(format!("{name}: the seat {p:.1} px along the top edge from the screen's middle, wants {want:.1}"));
                }
                if out > 0.5 {
                    wrong.push(format!("{name}: seated, its top edge stands {out:.1} px out over the shell"));
                }
                checked += 1;
            }
        }
        assert!(wrong.is_empty(), "{wrong:#?}");
        assert!(checked >= 19, "checked {checked} rigs");
    }

    /// One rig for each handheld on the deck and on the shelf start (`insert_rig::is_desk_pixel_rig`): the deck draws the
    /// shelf's rig, its seat and its slot (no second, deck-only way in), and lays the game's picture into the display of
    /// the frame it draws (`Rigged::display_frame`, `rig_glass`), whole and square in it. Before, the deck drew the
    /// plain picture with a way in of its own (another slot, another depth: the cartridge a third out).
    #[test]
    fn every_handheld_takes_one_rig_on_the_deck_and_the_shelf_and_shows_the_game_in_it() {
        use crate::media::Game;
        let one = crate::image::Image { w: 480, h: 272, px: vec![0x20d020; 480 * 272] };
        let two = crate::image::Image { w: 256, h: 384, px: (0..256 * 384).map(|i| if i / 256 < 192 { 0xe02020 } else { 0x2020e0 }).collect() };
        let mut checked = 0;
        for id in crate::insert_rig::HANDHELD_RIGS {
            let (system, game) = if id == "gba-sp" { ("gba", Game::Gba) } else { (id, Game::of(id, "x.rom")) };
            if id != "gba-sp" {
                assert_eq!(crate::insert_rig::rig_id(system, game), Some(id), "{system}: its rig");
                assert!(crate::insert_rig::is_desk_pixel_rig(system, game), "{system}: the deck draws its rig, as the shelf start does");
            }
            // The rig in each of its colours (Console page), as `insert_rig::files` hands it to the shelf and the deck.
            let mut rigs = vec![(id.to_string(), crate::insert_rig::files_of(id, None).expect(id))];
            for colour in crate::system_art::colours_of(id) {
                rigs.push((format!("{id} {}", colour.id), crate::insert_rig::files_of(id, Some(colour.rig())).expect(id)));
            }
            for (name, files) in rigs {
                // Its display's own glass at the art's size (`insert_rig::display_mask`, as the shelf start lights it).
                let (art_data, display) = match (files.rig.pixel_rig, files.pixel_frames.as_ref()) {
                    (Some(p), Some(f)) => (if p.effective_mode() == crate::insert_rig::PixelMode::Clamshell { f.open.to_vec() } else { f.closed.to_vec() }, p.display),
                    _ if files.front.is_some() => (files.front.as_deref().unwrap().to_vec(), files.rig.front_display),
                    _ => (files.base.to_vec(), files.rig.display),
                };
                let display = display.unwrap_or_else(|| panic!("{name}: its display"));
                let art = crate::system_art::decode(&art_data).expect(&name);
                let art_glass = crate::insert_rig::display_mask(&art.px, art.w as usize, art.h as usize, display.seeds_of(), display.fuzz).iter().filter(|m| **m).count();
                for size in [(1920, 1080), (1280, 960)] {
                    let l = layout(size.0, size.1);
                    let blocks = crate::insert_scene::rig_blocks_in(system, game, l.console_room).expect(system).min((2.0 * l.k).ceil().max(3.0));
                    let rig = crate::insert_scene::Rigged::of_files(files.clone(), blocks).unwrap_or_else(|| panic!("{name}: its rig on the deck"));
                    let glass = rig_glass(&rig).unwrap_or_else(|| panic!("{name} at {size:?}: its display on the rig's frame"));
                    let dual = matches!(id, "nds" | "3ds");
                    assert_eq!(matches!(glass.quad, Some(crate::cabinet_tv::ScreenQuads::Two(_))), dual, "{name} at {size:?}: {:?}", glass.quad);
                    // As large as the rig's own glass, enlarged as the frame is (the photographed frame's black case never in it).
                    let (_, drawn) = rig.display_frame().unwrap();
                    let enlarged = if (drawn - 1.0).abs() < 1e-3 { rig.scale } else { 1.0 };
                    let want = art_glass as f32 * enlarged * enlarged;
                    let got = glass.mask.iter().filter(|m| **m).count() as f32;
                    assert!(got >= want * 0.8 && got <= want * 1.35, "{name} at {size:?}: its glass on the deck is {got} pixels, the rig's {want:.0}");
                    let screen = crate::cabinet_tv::lcd_for(if dual { &two } else { &one }, glass.at.2, glass.at.3, glass.quad);
                    let pic = glass_picture(&glass, &screen);
                    let (mut n, mut lit) = (0usize, 0usize);
                    for &p in &pic.px {
                        if p >> 24 != 0 {
                            n += 1;
                            lit += usize::from(hue(p).is_some());
                        }
                    }
                    assert!(lit * 5 >= n * 4, "{name} at {size:?}: the game's picture fills {lit} of the display's {n} pixels");
                    if !dual {
                        // Square in it: the lit glass fills the four-cornered piece its corners span (a triangle fills half).
                        let q = crate::cabinet_tv::glass_quad(&glass.mask, glass.at.2, glass.at.3).expect(&name);
                        let unit = |a: (i32, i32), b: (i32, i32)| {
                            let d = ((b.0 - a.0) as f32, (b.1 - a.1) as f32);
                            let l = d.0.hypot(d.1).max(1e-3);
                            (d.0 / l, d.1 / l)
                        };
                        let (u, v) = (unit(q[0], q[1]), unit(q[0], q[3]));
                        let det = u.0 * v.1 - u.1 * v.0;
                        let (mut p0, mut p1, mut q0, mut q1) = (f32::MAX, f32::MIN, f32::MAX, f32::MIN);
                        for (i, p) in pic.px.iter().enumerate() {
                            if hue(*p).is_some() {
                                let (x, y) = ((i as i32 % pic.w) as f32 + 0.5, (i as i32 / pic.w) as f32 + 0.5);
                                let (p, q) = ((x * v.1 - y * v.0) / det, (u.0 * y - u.1 * x) / det);
                                (p0, p1, q0, q1) = (p0.min(p), p1.max(p), q0.min(q), q1.max(q));
                            }
                        }
                        let area = (p1 - p0 + 1.0) * (q1 - q0 + 1.0) * det.abs();
                        assert!(lit as f32 >= area * 0.9, "{name} at {size:?}: the picture is {lit} of the {area:.0} pixels of its four-cornered piece (a corner or a triangle of it)");
                    }
                    checked += 1;
                }
            }
        }
        assert!(checked >= 2 * 25, "checked {checked} rigs");
    }

    /// The GBA SP takes its cartridge in its front edge: in, the cartridge's end lies in the slot's line (0 to 2 pixels of
    /// its edge in the slot), across the slot's middle, on the shelf and the deck alike (both draw the pixel-art rig).
    #[test]
    fn gba_sp_cartridge_closes_flush_with_its_front_slot() {
        let f = crate::insert_rig::files("gba-sp", crate::media::Game::Gba).expect("gba-sp rig");
        let seat = f.rig.pixel_rig.expect("pixel rig").seat;
        let (s0, s1) = seat.slot.expect("its slot");
        let along_slot = {
            let d = (s1.0 - s0.0, s1.1 - s0.1);
            let n = d.0.hypot(d.1);
            (d.0 / n, d.1 / n)
        };
        // Out of the slot: away from the case, the way the cartridge comes from (`hover`).
        let normal = {
            let n = (-along_slot.1, along_slot.0);
            let to_hover = (seat.hover.0 - s0.0, seat.hover.1 - s0.1);
            if n.0 * to_hover.0 + n.1 * to_hover.1 > 0.0 { n } else { (-n.0, -n.1) }
        };
        let end = (seat.at.0 - seat.v.0, seat.at.1 - seat.v.1);
        let d = (end.0 - s0.0, end.1 - s0.1);
        let out = d.0 * normal.0 + d.1 * normal.1;
        let mid = (s1.0 - s0.0).hypot(s1.1 - s0.1) / 2.0;
        let off = d.0 * along_slot.0 + d.1 * along_slot.1 - mid;
        println!("gba-sp: its end {out:+.1} px out of the slot, {off:+.1} px from the slot's middle");
        assert!((-0.5..=2.0).contains(&out), "gba-sp: in, the cartridge's end is {out:.1} px out of its slot");
        assert!(off.abs() <= 1.5, "gba-sp: the cartridge {off:.1} px off the slot's middle");
    }

    #[test]
    fn wide_16_9_deck_stage_is_centered_and_width_capped_while_4_3_fills_width() {
        let wide = layout(1920, 1080);
        let left_margin = wide.strip.0;
        let right_margin = 1920 - (wide.strip.0 + wide.strip.2);
        assert!((left_margin - right_margin).abs() <= 1, "1920x1080 strip centered: left={left_margin} right={right_margin}");
        assert!(wide.strip.2 < 1600 && wide.strip.2 > 1350, "1920x1080 strip capped cleanly: {}", wide.strip.2);
        assert!(wide.console_cx < 1920 * 3 / 4, "1920x1080 console pulled inward: {}", wide.console_cx);

        for (w, h) in [(1024, 768), (1280, 960), (1240, 1080)] {
            let l = layout(w, h);
            let m = (40.0 * l.k).round() as i32;
            assert_eq!(l.strip.0, m, "{w}x{h} keeps full width");
            assert_eq!(l.strip.2, w - 2 * m, "{w}x{h} strip fills full width");
        }
    }
}
