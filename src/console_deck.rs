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
    /// The table's left part, kept for the game's box and its medium: from x `.0` to `.1`. The console never takes it,
    /// however wide its picture (a Game Boy Advance or a PSP lying across the table pushed the box out before: the AYN
    /// Thor showed no box beside the GBA at all).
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

/// The share of the table's width the box and its medium keep (`Layout::lane`).
pub const LANE_SHARE: f32 = 0.44;

/// The deck's layout on a `w` x `h` screen with an info card at least `card_min` high (its lines in the lower panel's
/// type: Large text needs a taller card). A screen taller than 4:3 (the Thor's lower panel, a Duo held upright) gives its
/// extra height to the card and to a deeper table: the table's back edge comes up instead of an empty wall growing over it.
pub fn layout_with(w: i32, h: i32, card_min: i32) -> Layout {
    let k = (w as f32 / 1024.0).min(h as f32 / 768.0).max(0.1);
    let px = |n: f32| (n * k).round() as i32;
    let margin = px(40.0);
    // The extra height of a screen taller than 4:3, as far as the deck uses it (the Thor's lower panel all of it); a
    // screen held upright (a Duo's) keeps the rest as wall over the table, under the studio light, not as a wooden floor.
    let extra = (h as f32 - 768.0 * k).max(0.0).min(h as f32 * 0.18);
    let strip_h = ((150.0 * k + extra * 0.25).round() as i32).max(card_min).min(h * 2 / 5);
    let strip = (margin, h - px(24.0) - strip_h, w - 2 * margin, strip_h);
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
        console_room: (console_w, ((h as f32 * 0.48).round() as i32).min(floor - px(20.0))),
        medium_cx: (lane.0 + lane.1) / 2,
        lane,
        strip,
        title_size: px(40.0).max(14),
        line_size: px(27.0).max(12),
    }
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

/// How wide the medium on the table is against its console's body (`SlotAt::body` of the console's picture), as the real
/// things are: a DS card 3.3 cm against a DS's 14.8, a Game Boy Advance cartridge 5.7 against 14.4, a PlayStation disc
/// 12 against 27, a GameCube mini disc 8 against 15, a Super Nintendo cartridge 13.6 against 24. The shelf start's
/// pictures have no common scale, so the deck sizes the medium from its console (the disc was wider than the
/// PlayStation's lid, the DS card a speck).
pub fn medium_share(kind: crate::media::Game, handheld: bool) -> f32 {
    use crate::media::Game;
    match kind {
        Game::Card => 0.25,
        // A 3.5-inch disk 9 cm against an Amiga's or a PC's 40 to 47, a 5.25-inch one 13.3 beside a C64 and its drive.
        Game::Floppy35 => 0.2,
        Game::Floppy525 => 0.22,
        // A tape 10 cm against the ZX Spectrum +2's 44.
        Game::Tape => 0.23,
        Game::Umd => 0.38,
        Game::MiniDisc => 0.30,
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
    use super::*;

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
}
