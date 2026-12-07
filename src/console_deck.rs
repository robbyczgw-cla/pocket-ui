//! The console deck (docs/DUAL-SCREEN.md, Variant C): what a two-screen handheld's lower screen shows below the shelf.
//! The selected game's console stands on a wooden table, its cartridge, card or disc on the table in front of it, and a
//! short strip says where you are (last played, time played, save slots, what the case knows). A starts the game right
//! there: the medium goes into the console's slot, the slot lights up, the screen fades. No other picture comes between.
//!
//! This file has the numbers (where things stand at any 4:3 size, where the medium is a moment after A); the painting is
//! `app_console_deck`, which uses the shelf start's own pictures (`insert_scene`, `media`).

use std::time::Duration;

use crate::cabinet;

/// Where the deck's parts are on a `w` x `h` screen (1024x768 on the RG DS Plus, 640x480 on the first RG DS).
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
    /// The console's centre and the room it may take (right part of the table).
    pub console_cx: i32,
    pub console_room: (i32, i32),
    /// The medium's centre at rest (left part of the table).
    pub medium_cx: i32,
    /// The strip under the table: x, y, w, h.
    pub strip: (i32, i32, i32, i32),
    /// The strip's title and line sizes.
    pub title_size: i32,
    pub line_size: i32,
}

/// The deck's layout on a `w` x `h` screen.
pub fn layout(w: i32, h: i32) -> Layout {
    let k = (w as f32 / 1024.0).min(h as f32 / 768.0).max(0.1);
    let px = |n: f32| (n * k).round() as i32;
    let margin = px(40.0);
    let strip_h = px(150.0);
    let strip = (margin, h - px(24.0) - strip_h, w - 2 * margin, strip_h);
    // Things stand in the middle of a deep table top: the horizon sits higher, the stage less bottom-heavy.
    let floor = strip.1 - px(64.0);
    Layout {
        k,
        header_y: px(26.0),
        header_size: px(24.0).max(12),
        table_top: floor - px(130.0),
        floor,
        console_cx: (w as f32 * 0.64).round() as i32,
        console_room: ((w as f32 * 0.58).round() as i32, (h as f32 * 0.48).round() as i32),
        medium_cx: (w as f32 * 0.22).round() as i32,
        strip,
        title_size: px(40.0).max(14),
        line_size: px(27.0).max(12),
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

/// How wide the medium on the table is against its console's body (`SlotAt::body` of the console's picture), as the real
/// things are: a DS card 3.3 cm against a DS's 14.8, a Game Boy Advance cartridge 5.7 against 14.4, a PlayStation disc
/// 12 against 27, a Super Nintendo cartridge 13.6 against 24. The shelf start's pictures have no common scale, so the deck
/// sizes the medium from its console (the disc was wider than the PlayStation's lid, the DS card a speck).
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
        k if k.is_round() => 0.44,
        _ if handheld => 0.40,
        _ => 0.52,
    }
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
        for (w, h) in [(1024, 768), (640, 480), (1280, 720), (720, 720), (1280, 960)] {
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
}
