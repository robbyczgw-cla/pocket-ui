//! The Android player on a host: the game's own pieces (`android/player/src/`: the touch pad, the controls card, the
//! picture, the screen frames and the GLES compositor) painted and measured at the screens people really own (20:9
//! phones, a fold open and closed, two tablets, the Retroid Pocket Mini V2), upright and turned. What a player notices: every
//! touch button whole and reachable, nothing of the pad over an upright picture, the frame Linux draws around exactly the
//! picture, the console's buttons named by place.
#![allow(dead_code)]
#[path = "../android/player/src/play_cards.rs"]
mod play_cards;
#[path = "../android/player/src/player_touch.rs"]
mod painted_touch;
#[path = "../android/player/src/picture.rs"]
mod picture;
#[path = "../android/player/src/player_graphics.rs"]
mod graphics;
/// Compiled on the host too: the undo/rollback transaction of the player's moments.
#[path = "../android/player/src/moments.rs"]
mod moments;
use pocket_ui::{bezel, controls::Target, gfx::Canvas, text::Text, text_size::TextSize, type_scale};

/// (name, width, height upright in px, density = dpi / 160). The names are the screens as their makers print them.
#[cfg(test)]
pub const PHONES: [(&str, u32, u32, f32); 8] = [
    ("phone-1080x2400", 1080, 2400, 2.625),
    ("phone-1440x3200", 1440, 3200, 3.5),
    ("phone-1080x2340", 1080, 2340, 2.625),
    ("small-720x1600", 720, 1600, 2.0),
    ("fold-inner-1812x2176", 1812, 2176, 2.625),
    ("fold-outer-1080x2520", 1080, 2520, 2.625),
    ("tablet-1600x2560", 1600, 2560, 1.75),
    ("tablet-1200x1920", 1200, 1920, 1.5),
];

/// What Android takes from the launcher's screen, in dp (`SafeInsets.read(…, gestureSides = false)`), as measured on an
/// Android 15 emulator with gesture navigation, immersive: the launcher keeps 8 dp round its content; the status bar's
/// swipe zone (24 dp) stays free at the top, the gesture bar (32 dp) at the bottom, a camera hole (about 52 dp) and its
/// 12 dp zone on its side.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Cut {
    /// A flat screen.
    Flat,
    /// A camera hole or notch at the top (the left when turned).
    Hole,
}

/// The Retroid Pocket Mini V2's screen (1240x1080, built-in controller, no camera hole, no system bars) at the densities it may
/// report (320, 400 and the 420 dpi a 3.9 inch panel of this size gets by default). Its player is the main Android test device.
#[cfg(test)]
pub const MINI_V2: [(&str, u32, u32, f32); 3] = [("miniv2-1240x1080-d2", 1240, 1080, 2.0), ("miniv2-1240x1080-d2.5", 1240, 1080, 2.5), ("miniv2-1240x1080-d2.625", 1240, 1080, 2.625)];

/// The player's safe area (`SafeInsets.read(…, gestureSides = true)`), measured the same way: the back-gesture zones
/// (30 dp) on both sides, the top and bottom as the launcher's, the camera hole instead of the left zone when turned.
#[cfg(test)]
pub fn player_safe_area((w, h): (u32, u32), density: f32, cut: Cut) -> (u32, u32) {
    let d = |dp: f32| (dp * density).round() as u32;
    let (l, t, r, b) = match (cut, w > h) {
        (Cut::Flat, _) => (30.0, 24.0, 30.0, 32.0),
        (Cut::Hole, false) => (30.0, 64.0, 30.0, 32.0),
        (Cut::Hole, true) => (52.0, 24.0, 30.0, 32.0),
    };
    (w - d(l) - d(r), h - d(t) - d(b))
}

/// (system, native width, native height, display aspect) of the consoles that have their own pad.
#[cfg(test)]
pub const PAD_SYSTEMS: [(&str, u32, u32, f64); 9] = [
    ("gb", 160, 144, 160.0 / 144.0), ("gba", 240, 160, 1.5), ("nes", 256, 240, 4.0 / 3.0), ("snes", 256, 224, 4.0 / 3.0),
    ("megadrive", 320, 224, 4.0 / 3.0), ("psx", 320, 240, 4.0 / 3.0), ("n64", 320, 240, 4.0 / 3.0), ("psp", 480, 272, 480.0 / 272.0),
    ("nds", 256, 384, 256.0 / 384.0),
];

/// The pad over `system`'s picture on a `w` x `h` screen: what covers the picture, what is out of reach or too small.
#[cfg(test)]
pub fn pad_look(system: &str, native: (u32, u32), aspect: f64, (w, h): (u32, u32), density: f32, cut: Cut, shot: Option<&std::path::Path>) -> Vec<String> {
    let (vw, vh) = player_safe_area((w, h), density, cut);
    let (lw, lh) = pocket_ui::scaled_layout::mobile_size((vw, vh), density);
    let dp = lw as f32 / (vw as f32 / density.max(0.5));
    let dir = tempfile::tempdir().unwrap();
    let settings = picture::Settings::load(dir.path(), system, std::path::Path::new("k"), picture::mobile_start());
    let rect = settings.rect((lw as i32, lh as i32), (vw as i32, vh as i32), native, aspect, true);
    thread_local! {
        static PAD_TEXT: std::cell::RefCell<Text> = std::cell::RefCell::new(Text::builtin());
    }
    let mut pad = vec![0u32; (lw * lh) as usize];
    let (controls, dpad, menu) = PAD_TEXT.with(|t| {
        painted_touch::touch_controls(&mut Canvas::new(&mut pad, lw, lh), &mut t.borrow_mut(), system, (lw as i32, lh as i32), dp, Some(rect), 0)
    });
    let mut out = Vec::new();
    let (lwi, lhi) = (lw as i32, lh as i32);
    let mut all: Vec<(String, pocket_ui::touch::Area)> = controls.iter().map(|(a, bit)| (format!("button{bit}"), *a)).collect();
    all.push(("Pause".into(), menu));
    for (name, a) in &all {
        if a.x < 0 || a.y < 0 || a.x + a.w > lwi || a.y + a.h > lhi {
            out.push(format!("OFFSCREEN {name} {:?}", (a.x, a.y, a.w, a.h)));
        }
        if (a.w.min(a.h) as f32) < 36.0 * dp {
            out.push(format!("SMALLBUTTON {name} {:.0}x{:.0}dp", a.w as f32 / dp, a.h as f32 / dp));
        }
    }
    for (i, (na, a)) in all.iter().enumerate() {
        for (nb, b) in &all[i + 1..] {
            let (ox, oy) = ((a.x + a.w).min(b.x + b.w) - a.x.max(b.x), (a.y + a.h).min(b.y + b.h) - a.y.max(b.y));
            if ox > 0 && oy > 0 && (ox * oy) as f32 > 0.25 * (a.w * a.h).min(b.w * b.h) as f32 {
                out.push(format!("PADOVERLAP {na} {nb}"));
            }
        }
    }
    // The pad's own ink over the picture: a pad that hides the game is worse than no pad.
    let inked = |x: i32, y: i32| pad[(y * lwi + x) as usize] != 0;
    let (mut over, mut total) = (0u64, 0u64);
    for y in rect.y.max(0)..(rect.y + rect.h).min(lhi) {
        for x in rect.x.max(0)..(rect.x + rect.w).min(lwi) {
            total += 1;
            over += inked(x, y) as u64;
        }
    }
    let share = over as f64 / total.max(1) as f64;
    if share > 0.03 {
        out.push(format!("COVERS {:.1}% of the picture", share * 100.0));
    }
    // The picture itself should be big enough to play: at least 40 % of the screen's short side in landscape, and not
    // squeezed below a hand's width in portrait.
    let short_dp = (rect.w.min(rect.h)) as f32 / dp;
    if short_dp < 140.0 {
        out.push(format!("TINYPICTURE {:.0}x{:.0}dp", rect.w as f32 / dp, rect.h as f32 / dp));
    }
    // Thumb zone, portrait: the face buttons and the D-pad lie in the lower half of the screen.
    if lhi > lwi {
        if let Some((_, cy, _)) = dpad {
            if cy < lhi as f32 * 0.5 { out.push(format!("HIGHDPAD at {:.0}% of the height", cy / lhi as f32 * 100.0)); }
        }
    }
    if let Some(path) = shot {
        let mut frame = vec![0x101018u32; (lw * lh) as usize];
        for y in rect.y.max(0)..(rect.y + rect.h).min(lhi) {
            for x in rect.x.max(0)..(rect.x + rect.w).min(lwi) { frame[(y * lwi + x) as usize] = 0x305070; }
        }
        for (f, p) in frame.iter_mut().zip(&pad) {
            if *p != 0 {
                let a = (*p >> 24).max(1).min(255);
                let mix = |s: u32, d: u32| (s * a + d * (255 - a)) / 255;
                *f = (mix((*p >> 16) & 255, (*f >> 16) & 255) << 16) | (mix((*p >> 8) & 255, (*f >> 8) & 255) << 8) | mix(*p & 255, *f & 255);
            }
        }
        let rgb: Vec<u8> = frame.iter().flat_map(|p| [(p >> 16) as u8, (p >> 8) as u8, *p as u8]).collect();
        std::fs::write(path, pocket_ui::screenshot::encode_rgb(lw, lh, &rgb).unwrap()).unwrap();
    }
    out
}

#[cfg(test)]
#[test]
#[ignore]
fn android_phone_pad_sweep() {
    let shots = std::env::var_os("PHONES_SHOTS").map(std::path::PathBuf::from);
    let matching = std::env::var("PHONES_MATCH").unwrap_or_default();
    let mut report = String::new();
    for (name, pw, ph, density) in PHONES {
        for (turn, (w, h)) in [("up", (pw, ph)), ("turned", (ph, pw))] {
            for cut in [Cut::Flat, Cut::Hole] {
                for (system, nw, nh, aspect) in PAD_SYSTEMS {
                    let ctx = format!("{name} {turn} {cut:?} {system}");
                    let path = shots.as_ref().filter(|_| !matching.is_empty() && ctx.contains(&matching)).map(|d| {
                        std::fs::create_dir_all(d).unwrap();
                        d.join(format!("pad_{}.png", ctx.replace(' ', "_")))
                    });
                    for l in pad_look(system, (nw, nh), aspect, (w, h), density, cut, path.as_deref()) { report += &format!("{ctx}\t{l}\n"); }
                }
            }
        }
    }
    let out = std::env::var("PHONES_PAD_REPORT").unwrap_or_else(|_| "/tmp/phones-pad-report.tsv".into());
    std::fs::write(&out, &report).unwrap();
    println!("PAD-REPORT written to {out}: {} lines", report.lines().count());
}

/// The touch pad over a game on every phone, foldable and tablet format, upright and turned, with and without a camera
/// hole: every button whole on the screen and at least 36 dp across, no two on each other, the D-pad in the lower half
/// of an upright screen, and nothing of the pad over the picture when the phone stands upright (the pad lies under it).
#[test]
fn android_touch_pad_fits_phone_formats_and_leaves_the_upright_picture_alone() {
    let mut faults = Vec::new();
    for (name, pw, ph, density) in PHONES {
        for (turn, (w, h)) in [("up", (pw, ph)), ("turned", (ph, pw))] {
            for cut in [Cut::Flat, Cut::Hole] {
                for (system, nw, nh, aspect) in PAD_SYSTEMS {
                    for l in pad_look(system, (nw, nh), aspect, (w, h), density, cut, None) {
                        // Turned, the pad lies on a wide picture's edge (PSP's 16:9, a fold's near-square screen): a decision about the
                        // picture's room, not a fault of the pad.
                        if l.starts_with("COVERS") && w > h { continue; }
                        faults.push(format!("{name} {turn} {cut:?} {system}: {l}"));
                    }
                }
            }
        }
    }
    assert!(faults.is_empty(), "{} faults, the first ones: {:#?}", faults.len(), &faults[..faults.len().min(40)]);
}

/// The pause sheet's rows fit under its head on the phone formats, with the gesture bar, the back-gesture zones and a camera
/// hole taken off: all of Save & quit's rows on the screen, in two columns of at least 300 when held across.
#[test]
fn the_pause_sheet_fits_phone_formats_with_gesture_bar_and_camera_hole() {
    let mut faults = Vec::new();
    for (name, pw, ph, density) in PHONES.into_iter().chain(MINI_V2) {
        for (turn, (w, h)) in [("up", (pw, ph)), ("turned", (ph, pw))] {
            for cut in [Cut::Flat, Cut::Hole] {
                let (vw, vh) = player_safe_area((w, h), density, cut);
                let (lw, lh) = pocket_ui::scaled_layout::mobile_size((vw, vh), density);
                for card in [false, true] {
                    if !pocket_ui::pause_head::rows_fit(lw as i32, lh as i32, card) {
                        faults.push(format!("{name} {turn} {cut:?} memory card {card}: the sheet is {lw}x{lh}"));
                    }
                }
            }
        }
    }
    assert!(faults.is_empty(), "{faults:#?}");
}

// ---- Screen frames around the picture --------------------------------------------------------------------------------
// The frames are Linux's (`pocket_ui::bezel`), drawn by the same layer behind the picture. What a player notices: the
// frame is there (never silently left out), it never touches a pixel of the picture, never reaches into the system bars,
// the notch or the gesture zones (outside the viewport) and never lies under a touch button; and the picture stays big.

/// Everything a frame case works out, as the player does it (`player.rs`: `paint`).
#[cfg(test)]
pub struct FrameCase {
    pub logical: (i32, i32),
    pub view: (i32, i32, i32, i32),
    /// The picture's own space (`picture::Settings::place`); `game`, `room` and `plan` are in it.
    pub space: picture::Space,
    pub game: pocket_ui::touch::Area,
    pub room: pocket_ui::touch::Area,
    pub plan: Option<bezel::Placed>,
    /// Touch buttons (logical), empty with no pad.
    pub pad: Vec<pocket_ui::touch::Area>,
    pub frameless: pocket_ui::touch::Area,
    /// The pad as the player paints it (logical pixels, alpha in the top byte); empty with no pad.
    pub overlay: Vec<u32>,
}

#[cfg(test)]
pub fn frame_case(system: &str, native: (u32, u32), aspect: f64, (w, h): (u32, u32), density: f32, cut: Cut, frame: usize, touch: bool) -> FrameCase {
    let (vw, vh) = player_safe_area((w, h), density, cut);
    // The viewport sits inside the screen (the insets are around it); only its size matters to the frame.
    let view = (((w - vw) / 2) as i32, ((h - vh) / 2) as i32, vw as i32, vh as i32);
    let (lw, lh) = pocket_ui::scaled_layout::mobile_size((vw, vh), density);
    let logical = (lw as i32, lh as i32);
    let dp = lw as f32 / (vw as f32 / density.max(0.5));
    let dir = tempfile::tempdir().unwrap();
    let mut settings = picture::Settings::load(dir.path(), system, std::path::Path::new("k"), picture::mobile_start());
    let window = (w as i32, h as i32);
    let frameless = settings.place(window, view, logical, native, aspect, touch).game;
    settings.set_values(&[("frame", ["none", "auto", "crt"][frame as usize].to_string())]).unwrap();
    // As `player.rs` `paint`: the picture's own space (the overlay's with the touch pad, the whole screen without).
    let space = settings.place(window, view, logical, native, aspect, touch);
    let game = space.game;
    let mut text = Text::builtin();
    let pad_at = if touch { painted_touch::pad_extent(&mut text, system, logical, dp, Some(game)) } else { (0, space.size.1) };
    let room = picture::Settings::frame_room(space.size, touch, game, pad_at);
    let plan = settings.frame_plan(system, space.size, space.view, room, game, native.0);
    let mut pad = Vec::new();
    let mut overlay = vec![0u32; (lw * lh) as usize];
    if touch {
        let (controls, _, menu) = painted_touch::touch_controls(&mut Canvas::new(&mut overlay, lw, lh), &mut text, system, logical, dp, Some(game), 0);
        pad.extend(controls.iter().map(|(a, _)| *a));
        pad.push(menu);
    }
    FrameCase { logical, view, space, game, room, plan, pad, frameless, overlay }
}

/// What is wrong with the frame of one case (empty: nothing).
#[cfg(test)]
pub fn frame_faults(c: &FrameCase, density: f32) -> Vec<String> {
    let mut out = Vec::new();
    let Some(plan) = c.plan else { return vec!["NOPLAN: a frame was asked for and none is planned".into()] };
    let (vw, vh) = (c.space.view.2, c.space.view.3);
    let (x, y, rw, rh) = plan.room;
    if x < 0 || y < 0 || x + rw as i32 > vw || y + rh as i32 > vh {
        out.push(format!("OUTSIDEVIEW the room {:?} leaves the viewport {vw}x{vh}", plan.room));
    }
    let Some(b) = bezel::generate(plan.style, rw, rh, plan.hole, plan.px) else {
        out.push(format!("NOFRAME {:?} draws nothing for the picture {:?} in {rw}x{rh}", plan.style, plan.hole));
        return out;
    };
    let alpha = |bx: u32, by: u32| b.rgba[((by * b.w + bx) * 4 + 3) as usize];
    let hole = plan.hole;
    if hole.x + hole.w > rw || hole.y + hole.h > rh { out.push(format!("HOLEOUTSIDE {hole:?} in {rw}x{rh}")); return out; }
    // The DS frame's hinge (`inlay`) lies inside the picture's rectangle on purpose, between the two screens.
    let inlay = b.inlay;
    'hole: for by in hole.y..hole.y + hole.h {
        for bx in hole.x..hole.x + hole.w {
            if inlay.is_some_and(|r| bx >= r.x && bx < r.x + r.w && by >= r.y && by < r.y + r.h) { continue; }
            if alpha(bx, by) != 0 { out.push(format!("COVERSPICTURE at {bx},{by}")); break 'hole; }
        }
    }
    let bands = bezel::bands(plan.style, rw, rh, hole);
    let widest = bands.iter().cloned().fold(0.0, f32::max);
    if widest < 5.0 * density { out.push(format!("THINFRAME the widest band is {widest:.0} px ({:.1} dp)", widest / density)); }
    // The picture stays big: a frame may take a margin, not a third of the picture.
    let (fw, fh) = (c.frameless.w as f32, c.frameless.h as f32);
    let share = (c.game.w as f32 / fw).min(c.game.h as f32 / fh);
    if share < 0.75 { out.push(format!("SMALLERPICTURE {:.0} % of the frameless picture", share * 100.0)); }
    // No touch button over a frame pixel (the pad lies on black). A button that reaches into the picture's own rows (upright) or
    // columns (turned), as on a near-square fold where the pad has no room beside or under the picture, lies over the frame's
    // sides as it lies over the picture.
    let portrait = c.logical.0 < c.logical.1;
    let in_picture_band = |a: &pocket_ui::touch::Area| if portrait { a.y < c.game.y + c.game.h && a.y + a.h > c.game.y } else { a.x < c.game.x + c.game.w && a.x + a.w > c.game.x };
    let (lw, lh) = (c.logical.0 as i64, c.logical.1 as i64);
    let top_of_room = vh - y - rh as i32;
    for a in c.pad.iter().filter(|a| !in_picture_band(a)) {
        let (x0, x1) = ((a.x as i64 * vw as i64 / lw) as i32, ((a.x + a.w) as i64 * vw as i64 / lw) as i32);
        let (y0, y1) = ((a.y as i64 * vh as i64 / lh) as i32, ((a.y + a.h) as i64 * vh as i64 / lh) as i32);
        for py in (y0..y1).step_by(3) {
            for px in (x0..x1).step_by(3) {
                let (bx, by) = (px - x, py - top_of_room);
                if bx >= 0 && by >= 0 && (bx as u32) < rw && (by as u32) < rh && alpha(bx as u32, by as u32) != 0 {
                    out.push(format!("UNDERPAD the frame lies under the button at logical {:?}", (a.x, a.y, a.w, a.h)));
                    return out;
                }
            }
        }
    }
    out
}

/// Console is Linux's Auto for every console it knows, CRT TV is Linux's CRT frame, None draws no frame.
#[test]
fn the_consoles_frame_is_the_one_linux_picks_for_that_console() {
    let dir = tempfile::tempdir().unwrap();
    let mut settings = picture::Settings::load(dir.path(), "gba", std::path::Path::new("k"), picture::mobile_start());
    assert_eq!(settings.frame_style("gba"), None, "a phone starts with the clean picture, as Linux does");
    let mut systems: Vec<&str> = pocket_ui::hostsys::SYSTEMS.iter().flat_map(|s| s.names.iter().copied()).collect();
    systems.extend(PAD_SYSTEMS.iter().map(|s| s.0));
    systems.extend(["gamegear", "atari2600", "wonderswan", "virtualboy", "unknown-console"]);
    settings.set_values(&[("frame", ["none", "auto", "crt"][1 as usize].to_string())]).unwrap();
    for system in systems {
        assert_eq!(settings.frame_style(system), Some(bezel::style_for(system)), "Console on {system}");
    }
    assert_eq!(settings.frame_style("gba"), Some(bezel::Style::Wide));
    assert_eq!(settings.frame_style("gb"), Some(bezel::Style::Brick(bezel::BrickColour::Grey)));
    assert_eq!(settings.frame_style("snes"), Some(bezel::Style::Monitor));
    settings.set_values(&[("frame", ["none", "auto", "crt"][2 as usize].to_string())]).unwrap();
    assert_eq!(settings.frame_style("snes"), Some(bezel::Style::Crt(bezel::Cabinet::Plastic)));
}

/// Every phone, foldable and tablet format, upright and turned, with the pad (and without it, on a few): Console and CRT TV
/// give a frame that is whole, clear of the picture, inside the viewport and off the touch buttons.
#[test]
fn screen_frames_fit_phone_formats_with_the_touch_pad() {
    let mut faults = Vec::new();
    for (name, pw, ph, density) in PHONES {
        for (turn, (w, h)) in [("up", (pw, ph)), ("turned", (ph, pw))] {
            for (system, nw, nh, aspect) in PAD_SYSTEMS {
                for (frame, touch) in [(1usize, true), (2, true), (1, false)] {
                    // The CRT and the no-pad cases on three consoles are enough; the Console frame on all nine.
                    if (frame != 1 || !touch) && !["gba", "snes", "nds"].contains(&system) { continue; }
                    let c = frame_case(system, (nw, nh), aspect, (w, h), density, Cut::Flat, frame, touch);
                    for f in frame_faults(&c, density) {
                        faults.push(format!("{name} {turn} {system} frame {frame} touch {touch}: {f}"));
                    }
                }
            }
        }
    }
    assert!(faults.is_empty(), "{} faults, the first ones: {:#?}", faults.len(), &faults[..faults.len().min(40)]);
}

// ---- With a controller the picture is Linux's picture -------------------------------------------------------------------
// 15.11. on the Odin 2 Mini (1920x1080): a GBA game filled a small part of the screen. The player laid the picture
// out inside the safe area meant for its touch pad (the Odin's insets: the back-gesture zones and the gesture bar), 1782x951,
// and Integer got 5x (1200x800) where Linux on the same screen shows 6x (1440x960). With the built-in pad (no touch pad on
// the screen) the picture is placed on the whole screen exactly as pocket-core places it (`video::dest_rect`).

/// Android handhelds and a phone with a clip-on pad: (name, width, height, density, the player's insets [left, top, right,
/// bottom] in physical pixels). The Odin's are the ones its player logged (`player viewport: … insets=[69, 55, 69, 74]`);
/// the others are the player's safe area as `player_safe_area` measures it.
#[cfg(test)]
pub fn controller_screens() -> Vec<(&'static str, i32, i32, f32, [i32; 4])> {
    let safe = |w: u32, h: u32, density: f32| {
        let d = |dp: f32| (dp * density).round() as i32;
        let (vw, vh) = player_safe_area((w, h), density, Cut::Flat);
        let (l, t) = (d(30.0), d(24.0));
        [l, t, w as i32 - vw as i32 - l, h as i32 - vh as i32 - t]
    };
    vec![
        ("odin2mini-1920x1080", 1920, 1080, 2.30625, [69, 55, 69, 74]),
        ("rp5-1920x1080", 1920, 1080, 2.5, safe(1920, 1080, 2.5)),
        ("miniv2-1240x1080", 1240, 1080, 2.0, safe(1240, 1080, 2.0)),
        ("4:3-1280x960", 1280, 960, 2.0, safe(1280, 960, 2.0)),
        ("phone-2400x1080", 2400, 1080, 2.625, safe(2400, 1080, 2.625)),
    ]
}

/// (system, native width, native height, the core's display aspect): the cores' own sizes. SNES twice: Snes9x reports 4:3,
/// a core that reports the pixels' 8:7 is drawn at 8:7 on both.
#[cfg(test)]
pub const CONTROLLER_SYSTEMS: [(&str, u32, u32, f64); 8] = [
    ("gb", 160, 144, 160.0 / 144.0), ("gbc", 160, 144, 160.0 / 144.0), ("gba", 240, 160, 1.5), ("snes", 256, 224, 4.0 / 3.0),
    ("snes", 256, 224, 8.0 / 7.0), ("psx", 320, 240, 4.0 / 3.0), ("n64", 320, 240, 4.0 / 3.0), ("nds", 256, 384, 256.0 / 384.0),
];

/// Where the player puts `system`'s picture on a screen with a controller (no touch pad), physical pixels from the
/// top-left of the screen: `player.rs` `paint`'s own steps (`picture::Settings::place`, `Space::on_window`).
#[cfg(test)]
pub fn android_controller_picture(settings: &picture::Settings, (w, h, density, insets): (i32, i32, f32, [i32; 4]), native: (u32, u32), aspect: f64) -> (i32, i32, i32, i32) {
    let [left, top, right, bottom] = insets;
    let view = (left, bottom, (w - left - right).max(1), (h - top - bottom).max(1));
    let logical = pocket_ui::scaled_layout::mobile_size((view.2 as u32, view.3 as u32), density);
    settings.place((w, h), view, (logical.0 as i32, logical.1 as i32), native, aspect, false).on_window(h)
}

/// With the built-in pad, every Android screen shows the picture where pocket-core shows it on a screen of that size: the
/// start setting the handheld view hands over (its Options → Picture: Integer, Aspect for disc consoles and the DS), and
/// each of the three Scaling rows, with and without a Screen frame.
#[test]
fn with_a_controller_the_picture_is_where_linux_puts_it_on_the_same_screen() {
    use pocket_ui::video::{dest_rect, Scaling, VideoSettings};
    let data = tempfile::tempdir().unwrap();
    let mut faults = Vec::new();
    let mut checked = 0;
    for (name, w, h, density, insets) in controller_screens() {
        for (system, nw, nh, aspect) in CONTROLLER_SYSTEMS {
            let linux_at = |scaling: Scaling| {
                let r = dest_rect(scaling, w as u32, h as u32, nw, nh, pocket_ui::hostsys::display_aspect(system, nw, nh, aspect as f32));
                (r.x as i32, r.y as i32, r.w as i32, r.h as i32)
            };
            // The start: Linux's Options → Picture of a game nobody changed, as the handheld view hands it to the player.
            let effective = pocket_ui::options::GameSettings::load(data.path(), system, std::path::Path::new("/roms/game.bin")).effective();
            let settings = picture::Settings::load(data.path(), system, std::path::Path::new("k"), effective.clone());
            let mut cases = vec![("start".to_string(), settings.clone(), linux_at(VideoSettings::from_values(&effective).scaling))];
            for (row, scaling) in [(0usize, Scaling::Aspect), (1, Scaling::Native), (2, Scaling::Fullscreen)] {
                for frame in [0usize, 1, 2] {
                    let mut handed = effective.clone();
                    handed.insert("scaling".into(), ["aspect", "native", "fullscreen"][row].into());
                    handed.insert("frame".into(), ["none", "auto", "crt"][frame].into());
                    let s = picture::Settings::load(data.path(), system, std::path::Path::new("k"), handed);
                    // Linux never makes the picture smaller for a frame: the frame fills what the picture leaves.
                    cases.push((format!("scaling {row} frame {frame}"), s, linux_at(scaling)));
                }
            }
            for (case, s, linux) in cases {
                checked += 1;
                let android = android_controller_picture(&s, (w, h, density, insets), (nw, nh), aspect);
                if android != linux {
                    faults.push(format!("{name} {system} {aspect:.3} {case}: Android {android:?}, Linux {linux:?}"));
                }
            }
        }
    }
    assert!(faults.is_empty(), "{} of {checked} pictures differ from Linux's, the first ones: {:#?}", faults.len(), &faults[..faults.len().min(40)]);
}


// ---- The real GLES compositor against Linux's own composition ----------------------------------------------------------

static GL_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// A headless GLES context with the player's compositor and a `w` x `h` framebuffer; None where the machine has no GLES
/// (`POCKET_REQUIRE_GL=1` makes that a failure, as the gate runs it).
#[cfg(test)]
fn gl_player(w: i32, h: i32) -> Option<(graphics::Graphics, pocket_ui::headless_gl::Headless)> {
    use glow::HasContext;
    let (gl, headless) = match pocket_ui::headless_gl::context() {
        Ok(context) => context,
        Err(error) if std::env::var_os("POCKET_REQUIRE_GL").is_some() => panic!("no headless GLES: {error}"),
        Err(error) => { eprintln!("GLES frame test skipped: {error}"); return None; }
    };
    unsafe {
        let fbo = gl.create_framebuffer().unwrap();
        gl.bind_framebuffer(glow::FRAMEBUFFER, Some(fbo));
        let color = gl.create_renderbuffer().unwrap();
        gl.bind_renderbuffer(glow::RENDERBUFFER, Some(color));
        gl.renderbuffer_storage(glow::RENDERBUFFER, glow::RGBA8, w, h);
        gl.framebuffer_renderbuffer(glow::FRAMEBUFFER, glow::COLOR_ATTACHMENT0, glow::RENDERBUFFER, Some(color));
        assert_eq!(gl.check_framebuffer_status(glow::FRAMEBUFFER), glow::FRAMEBUFFER_COMPLETE);
    }
    Some((graphics::Graphics::from_context(gl).unwrap(), headless))
}

/// The framebuffer's pixels, RGBA, bottom row first (a second loader reads the compositor's current context).
#[cfg(test)]
fn gl_read(w: i32, h: i32) -> Vec<u8> {
    use glow::HasContext;
    let lib = unsafe { libloading::Library::new("libEGL.so.1").unwrap() };
    let get: libloading::Symbol<unsafe extern "C" fn(*const std::ffi::c_char) -> *const std::ffi::c_void> = unsafe { lib.get(b"eglGetProcAddress").unwrap() };
    let gl = unsafe { glow::Context::from_loader_function_cstr(|n| get(n.as_ptr())) };
    let mut rgba = vec![0u8; (w * h * 4) as usize];
    unsafe {
        gl.read_pixels(0, 0, w, h, glow::RGBA, glow::UNSIGNED_BYTE, glow::PixelPackData::Slice(&mut rgba));
        assert_eq!(gl.get_error(), glow::NO_ERROR);
    }
    rgba
}

/// A picture that looks like a game, for the sheets: sky, ground, a grid, a bright sprite, a white edge.
#[cfg(test)]
fn game_pattern((w, h): (u32, u32)) -> pocket_ui::image::Image {
    let mut px = Vec::with_capacity((w * h) as usize);
    for y in 0..h {
        for x in 0..w {
            let sky = if y < h * 2 / 3 { 0x2a4fa0 + ((y * 90 / h) << 8) } else { 0x3a7a2a - ((y - h * 2 / 3) * 40 / h) };
            let mut c = sky;
            if (x / 8 + y / 8) % 2 == 0 && y > h * 2 / 3 { c = c.saturating_sub(0x101010); }
            if x > w / 3 && x < w / 3 + w / 8 && y > h / 2 && y < h / 2 + h / 6 { c = 0xe8c040; }
            if x < 2 || y < 2 || x + 2 >= w || y + 2 >= h { c = 0xffffff; }
            px.push(c);
        }
    }
    pocket_ui::image::Image { w, h, px }
}

/// What the player's compositor puts on a `screen` for `c`: the frame, the picture, the pad's overlay (RGBA, top row first).
#[cfg(test)]
fn render_android(gfx: &mut graphics::Graphics, c: &FrameCase, screen: (i32, i32), image: &pocket_ui::image::Image, pad: bool) -> Vec<u8> {
    let transparent = vec![0u32; c.overlay.len()];
    let overlay = if pad { &c.overlay } else { &transparent };
    gfx.present(overlay, c.logical, c.view, Some((image, c.game)), true, &[], c.plan.as_ref(), (c.space.size, c.space.view));
    let bottom_up = gl_read(screen.0, screen.1);
    let row = (screen.0 * 4) as usize;
    bottom_up.chunks_exact(row).rev().flatten().copied().collect()
}

/// Android's GLES compositor draws exactly Linux's frame around exactly the rectangle of the picture, in the room the
/// viewport allows: every pixel of the screen equals Linux's composition (`bezel::compose`, the desktop preview of the
/// renderer's output) of the same frame, picture and viewport; the system bars' insets keep the backdrop. Console and CRT
/// TV, upright and turned, on a screen where the logical overlay is scaled up (720 px for 360 logical).
#[test]
fn the_players_compositor_draws_linux_frames_pixel_for_pixel_inside_the_viewport() {
    let _lock = GL_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let backdrop = 0x102030u32;
    let mut faults = Vec::new();
    let mut checked = 0;
    for (system, nw, nh, aspect) in PAD_SYSTEMS {
        for (turn, (w, h)) in [("up", (720u32, 1600u32)), ("turned", (1600, 720))] {
            for frame in [1usize, 2] {
                if frame == 2 && !["gba", "snes"].contains(&system) { continue; }
                let c = frame_case(system, (nw, nh), aspect, (w, h), 2.0, Cut::Hole, frame, true);
                let plan = c.plan.expect("a frame is planned");
                let Some((mut gfx, _context)) = gl_player(w as i32, h as i32) else { return };
                gfx.backdrop = backdrop;
                gfx.frame_in_background(false);
                let image = pocket_ui::image::Image { w: nw, h: nh, px: vec![0x33aa55; (nw * nh) as usize] };
                let got = render_android(&mut gfx, &c, (w as i32, h as i32), &image, false);
                // Linux's composition of the same frame and picture, then put where the viewport has its room.
                let (rx, ry, rw, rh) = plan.room;
                let b = bezel::generate(plan.style, rw, rh, plan.hole, plan.px).expect("a frame");
                let linux = bezel::compose(rw, rh, plan.hole, Some(&b), nw, nh, &image.px);
                let mut want = vec![0u8; got.len()];
                for p in want.chunks_exact_mut(4) { p.copy_from_slice(&[(backdrop >> 16) as u8, (backdrop >> 8) as u8, backdrop as u8, 255]); }
                let (left, from_bottom) = (c.view.0 + rx, c.view.1 + ry);
                for y in 0..rh as i32 {
                    let screen_y = h as i32 - 1 - (from_bottom + rh as i32 - 1 - y);
                    for x in 0..rw as i32 {
                        let (s, d) = (((y as u32 * rw + x as u32) * 4) as usize, (((screen_y as u32) * w + (left + x) as u32) * 4) as usize);
                        want[d..d + 4].copy_from_slice(&linux[s..s + 4]);
                    }
                }
                let bad = got.chunks_exact(4).zip(want.chunks_exact(4)).enumerate().filter(|(_, (a, b))| a.iter().zip(b.iter()).any(|(x, y)| x.abs_diff(*y) > 2)).map(|(i, _)| i).collect::<Vec<_>>();
                checked += 1;
                if !bad.is_empty() {
                    faults.push(format!("{system} {turn} frame {frame} {:?}: {} pixels differ from Linux's composition, the first at ({}, {})", plan.style, bad.len(), bad[0] % w as usize, bad[0] / w as usize));
                }
            }
        }
    }
    assert!(faults.is_empty(), "{} of {checked} cases: {faults:#?}", faults.len());
}

// ---- Contact sheets: Linux's composition against the player's, per console ---------------------------------------------

#[cfg(test)]
fn shrink(rgb: &[u8], (w, h): (u32, u32), (tw, th): (u32, u32)) -> Vec<u8> {
    let mut out = vec![0u8; (tw * th * 3) as usize];
    for ty in 0..th {
        let (y0, y1) = (ty * h / th, ((ty + 1) * h / th).max(ty * h / th + 1));
        for tx in 0..tw {
            let (x0, x1) = (tx * w / tw, ((tx + 1) * w / tw).max(tx * w / tw + 1));
            let mut sum = [0u32; 3];
            for y in y0..y1.min(h) { for x in x0..x1.min(w) { for k in 0..3 { sum[k] += rgb[((y * w + x) * 3) as usize + k] as u32; } } }
            let n = ((y1.min(h) - y0) * (x1.min(w) - x0)).max(1);
            for k in 0..3 { out[((ty * tw + tx) * 3) as usize + k] = (sum[k] / n) as u8; }
        }
    }
    out
}

#[cfg(test)]
fn paste(sheet: &mut [u8], sheet_w: u32, (x, y): (u32, u32), rgb: &[u8], (w, h): (u32, u32)) {
    for row in 0..h {
        let (d, s) = ((((y + row) * sheet_w + x) * 3) as usize, (row * w * 3) as usize);
        sheet[d..d + (w * 3) as usize].copy_from_slice(&rgb[s..s + (w * 3) as usize]);
    }
}

#[cfg(test)]
fn drop_alpha(rgba: &[u8]) -> Vec<u8> { rgba.chunks_exact(4).flat_map(|p| [p[0], p[1], p[2]]).collect() }

/// `FRAME_SHEETS=<dir> cargo test android_frame_sheets -- --ignored`: one picture per console and frame (Console, CRT TV),
/// Linux's composition on the Pocket's 1240x1080 screen on the left, the player's on a 20:9 phone upright, a foldable's
/// inner screen and the phone turned (touch pad over it as the player paints it), all in the same pictures of the game.
#[test]
#[ignore = "writes pictures: FRAME_SHEETS=<dir>"]
fn android_frame_sheets() {
    let _lock = GL_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let Some(dir) = std::env::var_os("FRAME_SHEETS").map(std::path::PathBuf::from) else { return };
    std::fs::create_dir_all(&dir).unwrap();
    let only = std::env::var("FRAME_ONLY").unwrap_or_default();
    let phone = ("phone", 1080u32, 2400u32, 2.625f32);
    let fold = ("fold", 1812u32, 2176u32, 2.625f32);
    for (system, nw, nh, aspect) in PAD_SYSTEMS {
        for frame in [1usize, 2] {
            let label = format!("{system}-{}", if frame == 1 { "console" } else { "crt" });
            if !only.is_empty() && !label.contains(&only) { continue; }
            let image = game_pattern((nw, nh));
            let (sw, sh) = (1280u32, 960u32);
            let mut sheet = vec![24u8; (sw * sh * 3) as usize];
            // Linux: the renderer's own rectangle (Integer, smaller) and the style Auto or CRT picks.
            let rect = pocket_ui::video::dest_rect(pocket_ui::video::Scaling::IntegerSmaller, 1240, 1080, nw, nh, aspect as f32);
            let style = if frame == 1 { bezel::style_for(system) } else { bezel::Style::Crt(bezel::Cabinet::Plastic) };
            let bz = bezel::generate(style, 1240, 1080, rect, rect.w as f32 / nw as f32);
            let linux = bezel::compose(1240, 1080, rect, bz.as_ref(), nw, nh, &image.px);
            paste(&mut sheet, sw, (0, 0), &shrink(&drop_alpha(&linux), (1240, 1080), (560, 488)), (560, 488));
            let mut x = 580;
            for (name, pw, ph, density) in [phone, fold] {
                let c = frame_case(system, (nw, nh), aspect, (pw, ph), density, Cut::Flat, frame, true);
                let Some((mut gfx, _context)) = gl_player(pw as i32, ph as i32) else { return };
                gfx.frame_in_background(false);
                let shot = drop_alpha(&render_android(&mut gfx, &c, (pw as i32, ph as i32), &image, true));
                let width = (pw * 488 / ph).min(sw - x);
                paste(&mut sheet, sw, (x, 0), &shrink(&shot, (pw, ph), (width, 488)), (width, 488));
                x += width + 20;
                let _ = name;
            }
            let c = frame_case(system, (nw, nh), aspect, (2400, 1080), 2.625, Cut::Flat, frame, true);
            let Some((mut gfx, _context)) = gl_player(2400, 1080) else { return };
            gfx.frame_in_background(false);
            let shot = drop_alpha(&render_android(&mut gfx, &c, (2400, 1080), &image, true));
            paste(&mut sheet, sw, (0, 500), &shrink(&shot, (2400, 1080), (1000, 450)), (1000, 450));
            let png = pocket_ui::screenshot::encode_rgb(sw, sh, &sheet).unwrap();
            std::fs::write(dir.join(format!("{label}.png")), png).unwrap();
        }
    }
}

/// `PICTURE_SHOTS=<dir> cargo test android_controller_picture_shots -- --ignored`: a GBA game at the handheld view's start
/// setting (Integer) on the Odin 2 Mini's 1920x1080 screen with its insets, the real compositor: `odin-gba-before.png`
/// (laid out in the safe area, as before 15.11.), `odin-gba-after.png` (`Settings::place`) and `linux-gba.png`
/// (pocket-core's `dest_rect`, `bezel::compose` without a frame).
#[test]
#[ignore = "writes pictures: PICTURE_SHOTS=<dir>"]
fn android_controller_picture_shots() {
    let _lock = GL_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let Some(dir) = std::env::var_os("PICTURE_SHOTS").map(std::path::PathBuf::from) else { return };
    std::fs::create_dir_all(&dir).unwrap();
    let (w, h, density, [left, top, right, bottom]) = (1920i32, 1080i32, 2.30625f32, [69, 55, 69, 74]);
    let (nw, nh) = (240u32, 160u32);
    let image = game_pattern((nw, nh));
    let data = tempfile::tempdir().unwrap();
    let mut settings = picture::Settings::load(data.path(), "gba", std::path::Path::new("k"), picture::mobile_start());
    settings.set_values(&[("scaling", ["aspect", "native", "fullscreen"][1 as usize].to_string())]).unwrap();
    let view = (left, bottom, w - left - right, h - top - bottom);
    let logical = pocket_ui::scaled_layout::mobile_size((view.2 as u32, view.3 as u32), density);
    let logical = (logical.0 as i32, logical.1 as i32);
    let before = picture::Space { size: logical, view, game: settings.rect(logical, (view.2, view.3), (nw, nh), 1.5, false) };
    let after = settings.place((w, h), view, logical, (nw, nh), 1.5, false);
    let transparent = vec![0u32; (logical.0 * logical.1) as usize];
    for (name, space) in [("odin-gba-before", before), ("odin-gba-after", after)] {
        let Some((mut gfx, _context)) = gl_player(w, h) else { return };
        gfx.present(&transparent, logical, view, Some((&image, space.game)), true, &[], None, (space.size, space.view));
        let bottom_up = gl_read(w, h);
        let rgba: Vec<u8> = bottom_up.chunks_exact((w * 4) as usize).rev().flatten().copied().collect();
        println!("{name}: {:?}", space.on_window(h));
        std::fs::write(dir.join(format!("{name}.png")), pocket_ui::screenshot::encode_rgb(w as u32, h as u32, &drop_alpha(&rgba)).unwrap()).unwrap();
    }
    let rect = pocket_ui::video::dest_rect(pocket_ui::video::Scaling::Native, w as u32, h as u32, nw, nh, 1.5);
    println!("linux-gba: {rect:?}");
    let linux = bezel::compose(w as u32, h as u32, rect, None, nw, nh, &image.px);
    std::fs::write(dir.join("linux-gba.png"), pocket_ui::screenshot::encode_rgb(w as u32, h as u32, &drop_alpha(&linux)).unwrap()).unwrap();
}

/// `cargo test android_frame_cost -- --ignored --nocapture`: what a frame costs. How long Linux's drawing code takes for each
/// console's frame at phone sizes (it runs on a thread when a game starts), and what the player's compositor spends per
/// presented picture with and without a frame (software GLES, so only the difference means anything; the Odin's numbers come
/// from the device run in ANDROID-FRAMES.md).
#[test]
#[ignore = "measurement"]
fn android_frame_cost() {
    let _lock = GL_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    for (name, w, h, density) in [("phone-1080x2400", 1080u32, 2400u32, 2.625f32), ("phone-1440x3200", 1440, 3200, 3.5), ("odin-1920x1080", 1920, 1080, 2.625)] {
        let mut line = format!("generate {name}:");
        for (system, nw, nh, aspect) in PAD_SYSTEMS {
            let c = frame_case(system, (nw, nh), aspect, (w, h), density, Cut::Flat, 1, true);
            let plan = c.plan.unwrap();
            let t = std::time::Instant::now();
            let b = bezel::generate(plan.style, plan.room.2, plan.room.3, plan.hole, plan.px);
            line += &format!(" {system} {:.1} ms{}", t.elapsed().as_secs_f32() * 1000.0, if b.is_some() { "" } else { " (none)" });
        }
        println!("{line}");
    }
    for (system, nw, nh, aspect) in [("gba", 240u32, 160u32, 1.5), ("psx", 320, 240, 4.0 / 3.0), ("nds", 256, 384, 2.0 / 3.0)] {
        let (w, h) = (1080u32, 2400u32);
        let image = game_pattern((nw, nh));
        let Some((mut gfx, _context)) = gl_player(w as i32, h as i32) else { return };
        gfx.frame_in_background(false);
        for frame in [0usize, 1, 2] {
            let c = frame_case(system, (nw, nh), aspect, (w, h), 2.625, Cut::Flat, frame, true);
            let transparent = vec![0u32; c.overlay.len()];
            for _ in 0..5 { gfx.present(&transparent, c.logical, c.view, Some((&image, c.game)), false, &[], c.plan.as_ref(), (c.space.size, c.space.view)); }
            let mut times = Vec::new();
            for _ in 0..60 {
                let t = std::time::Instant::now();
                gfx.present(&transparent, c.logical, c.view, Some((&image, c.game)), false, &[], c.plan.as_ref(), (c.space.size, c.space.view));
                let _ = gl_read(1, 1);
                times.push(t.elapsed().as_secs_f32() * 1000.0);
            }
            times.sort_by(|a, b| a.partial_cmp(b).unwrap());
            println!("present {system} frame={frame} ({}): median {:.2} ms, p95 {:.2} ms, max {:.2} ms", ["none", "console", "crt tv"][frame], times[30], times[57], times[59]);
        }
    }
}


/// The player repaints only a pressed control's band of the touch pad (`Player::paint_pad_band`): starting from the pad
/// as uploaded, the band cleared and the pad painted clipped to it must give exactly the pixels a whole repaint gives,
/// for every control of every system's pad, portrait and landscape (labels included: a label drawn twice over itself
/// would come out bolder, a cut one would lose its edge).
#[test]
fn a_band_repaint_of_the_touch_pad_equals_a_whole_repaint() {
    let glow = 24; // `PAD_GLOW` in android/player/src/player.rs
    for system in ["snes", "gba", "psp", "n64", "nes", "megadrive"] {
        for logical in [(800, 1872), (2046, 1102)] {
            let (lw, lh) = (logical.0 as u32, logical.1 as u32);
            let mut text = Text::builtin();
            let paint = |text: &mut Text, buf: &mut Vec<u32>, pressed: u16| {
                painted_touch::touch_controls(&mut Canvas::new(buf, lw, lh), text, system, logical, 2.0, None, pressed)
            };
            let mut base = vec![0u32; (lw * lh) as usize];
            let (controls, dpad, _) = paint(&mut text, &mut base, 0);
            // Every control, and every D-pad direction (bits 4-7).
            let mut presses: Vec<u16> = controls.iter().map(|(_, bit)| 1u16 << bit).collect();
            presses.extend([1 << 4, 1 << 5, 1 << 6, 1 << 7, (1 << 4) | (1 << 7)]);
            for pressed in presses {
                let mut whole = vec![0u32; (lw * lh) as usize];
                paint(&mut text, &mut whole, pressed);
                let dpad_span = dpad.filter(|_| pressed & 0xf0 != 0).map(|(_, cy, r)| ((cy - r * 1.5) as i32, (r * 3.0) as i32));
                let spans = controls.iter().filter(|(_, bit)| pressed & (1 << bit) != 0).map(|(a, _)| (a.y, a.h)).chain(dpad_span);
                let (y0, y1) = crate::damage::band(spans, glow, logical.1).expect("a band");
                let mut band = base.clone();
                band[(y0 as u32 * lw) as usize..(y1 as u32 * lw) as usize].fill(0);
                painted_touch::clipped_to((y0, y1), || paint(&mut text, &mut band, pressed));
                let diff = band.iter().zip(&whole).position(|(a, b)| a != b);
                assert!(diff.is_none(), "{system} {logical:?} pressed {pressed:#06x}: band {y0}..{y1} differs at pixel {:?} (row {})",
                    diff, diff.map_or(0, |i| i as u32 / lw));
            }
        }
    }
}

// ---- The controls card, notes over the game, pads and folders (shared with the handheld view) --------------------------

#[cfg(test)]
static CARD_TEST_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

#[test]
fn android_and_in_app_font_preferences_take_the_larger_size_and_reflow_controls() {
    let _lock = CARD_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    type_scale::set(TextSize::Normal);
    type_scale::set_system_scale(2.0);
    assert_eq!(type_scale::px(28), 56);
    assert!(type_scale::line(28, 22) > type_scale::px(28) as i32);
    type_scale::set(TextSize::Large);
    type_scale::set_system_scale(1.0);
    assert_eq!(type_scale::px(28), 32);
    let mut text = Text::builtin();
    let mut p = vec![0; 960 * 720];
    let (back, max) = play_cards::paint_controls(&mut Canvas::new(&mut p, 960, 720), &mut text, "gba", "", &[], false, 0);
    assert_eq!(max, 0, "the card fits one screen with large text: nothing to scroll to");
    assert!(back.y >= 0 && back.y + back.h <= 720 && back.x + back.w <= 960, "Back remains on screen");
    assert!(back.w < 960 / 2, "Back is a button beside the title, not a bar across the screen");
    type_scale::set_system_scale(1.0);
    type_scale::set(TextSize::Normal);
    assert_eq!(play_cards::text_size(TextSize::Large, 1.0), TextSize::Large);
}

#[cfg(test)] // fixtures: cores' raw names and game names, never painted (i18n-extract skips it)
#[test]
fn the_android_card_names_console_buttons_by_place_and_never_shows_raw_core_strings() {
    let _lock = CARD_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    pocket_ui::i18n::set(pocket_ui::i18n::Lang::En);
    // What mGBA and friends report: actions and extras no box prints.
    let names = vec![
        Target { id: 0, label: "Jump".into() },
        Target { id: 8, label: "Run".into() },
        Target { id: 9, label: "Turbo Run".into() },
        Target { id: 14, label: "Darken Solar Sensor".into() },
    ];
    let lines = play_cards::control_lines("gba", "Garden", &names, false);
    let data = tempfile::tempdir().unwrap();
    play_cards::remember_names(data.path(), "game-with-core", &names).unwrap();
    assert_eq!(
        play_cards::control_lines("gba", "Garden", &play_cards::remembered_names(data.path(), "game-with-core"), false),
        lines,
        "the launcher's card keeps the actual core's names after the player exits"
    );
    assert!(play_cards::remembered_names(data.path(), "another-game").is_empty(), "another game's action names are never guessed");
    assert_eq!(lines[0], "Game Boy Advance");
    for want in ["Right button: A", "Bottom button: B", "L1: L", "R1: R", "Select: Select", "Start: Start", "BACK: Pause menu"] {
        assert!(lines.iter().any(|s| s == want), "{want}: {lines:?}");
    }
    for raw in ["Jump", "Run", "Turbo", "Solar", "Android gamepad", "D-pad: D-pad"] {
        assert!(!lines.iter().any(|s| s.contains(raw)), "{raw} on the card: {lines:?}");
    }
    // Boktai needs its sun: the sensor shows for it, on the buttons that press it.
    let boktai = play_cards::control_lines("gba", "Boktai - The Sun Is in Your Hand (USA)", &names, false);
    assert!(boktai.iter().any(|s| s == "L3: Less sunlight") && boktai.iter().any(|s| s == "R3: More sunlight"), "{boktai:?}");
    let n64 = play_cards::control_lines("n64", "", &[], false);
    assert!(n64.iter().any(|s| s == "Right stick: C buttons") && n64.iter().any(|s| s.contains("Hold R2")), "{n64:?}");
    // Touch only: the on-screen buttons carry the names; Pause is the menu.
    let touch = play_cards::control_lines("snes", "", &[], true);
    assert!(touch.iter().any(|s| s == "Pause: Pause menu") && touch.iter().any(|s| s.contains("on the screen")), "{touch:?}");
}

/// Real drawn labels and TalkBack lines on Android's controls help card reflect actual player remaps (swapped buttons,
/// unbound Off slot, D-pad as analog stick) and differ from the unremapped default.
#[test]
fn android_controls_help_reflects_real_remaps_in_graphic_and_talkback() {
    let _lock = CARD_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    pocket_ui::i18n::set(pocket_ui::i18n::Lang::En);
    type_scale::set_system_scale(1.0);
    type_scale::set(TextSize::Normal);

    let default_map = pocket_ui::controls::Mapping::defaults("gba");
    let mut remapped = default_map.clone();
    // Swap Right button (8 -> default A) with Bottom button (0 -> default B), and unbind L1 (10 -> None).
    remapped.target[8] = Some(0);
    remapped.target[0] = Some(8);
    remapped.target[10] = None;

    fn make_state<'a>(mapping: &'a pocket_ui::controls::Mapping) -> play_cards::ControlsState<'a> {
        play_cards::ControlsState {
            split: false,
            system: "gba",
            game: "",
            mapping,
            core_names: &[],
            touch: false,
            pause_key: "BACK",
            ff_speed: pocket_ui::play_speed::FastForward::Times(4),
            hotkeys: Default::default(),
            rewind_on: true,
            hardcore: false,
            no_states: None,
        }
    }

    let def_lines = play_cards::control_lines_for(&make_state(&default_map));
    let remap_lines = play_cards::control_lines_for(&make_state(&remapped));
    assert_ne!(def_lines, remap_lines, "remapping must visibly change the controls card");
    for want in ["Right button: B", "Bottom button: A", "L1: Off", "R1: R"] {
        assert!(remap_lines.iter().any(|s| s == want), "TalkBack missing {want}: {remap_lines:?}");
    }

    let mut text = Text::builtin();
    let mut p = vec![0; 1280 * 720];
    let (_, drawn) = pocket_ui::text::boxes::capture_drawn(|| {
        play_cards::paint_controls_for(&mut Canvas::new(&mut p, 1280, 720), &mut text, &make_state(&remapped), 0)
    });
    let painted: Vec<&str> = drawn.iter().map(|(_, _, s)| s.as_str()).collect();
    assert!(painted.iter().any(|s| s.contains("Off")), "graphic must paint unbound L1 as Off: {painted:?}");
    assert!(painted.iter().any(|s| s.contains("Options › Controls")), "graphic must show colour-change note: {painted:?}");
    let label_pos = |lbl: &str| drawn.iter().filter(|(_, _, s)| s == lbl).map(|(r, _, _)| ((r.0 + r.2) / 2, (r.1 + r.3) / 2)).collect::<Vec<_>>();
    let a_pts = label_pos("A");
    let b_pts = label_pos("B");
    assert!(!a_pts.is_empty() && !b_pts.is_empty(), "face labels A/B painted: {painted:?}");
    assert!(
        b_pts.iter().any(|(bx, _)| a_pts.iter().any(|(ax, _)| bx > ax)),
        "after swapping A and B, painted B stands to the right of painted A: A={a_pts:?} B={b_pts:?}"
    );

    // D-pad remapped to N64 analog stick appears in BOTH graphic and TalkBack.
    let mut n64_map = pocket_ui::controls::Mapping::defaults("n64");
    n64_map.dpad_stick = true;
    let n64_state = play_cards::ControlsState {
        split: false,
        system: "n64",
        game: "",
        mapping: &n64_map,
        core_names: &[],
        touch: false,
        pause_key: "BACK",
        ff_speed: pocket_ui::play_speed::FastForward::Times(4),
        hotkeys: Default::default(),
        rewind_on: false,
        hardcore: false,
        no_states: None,
    };
    let n64_lines = play_cards::control_lines_for(&n64_state);
    assert!(n64_lines.iter().any(|s| s == "D-pad: Control stick"), "N64 dpad_stick in TalkBack: {n64_lines:?}");
    let (_, n64_drawn) = pocket_ui::text::boxes::capture_drawn(|| {
        play_cards::paint_controls_for(&mut Canvas::new(&mut p, 1280, 720), &mut text, &n64_state, 0)
    });
    assert!(
        n64_drawn.iter().any(|(_, _, s)| s == "Control stick"),
        "N64 dpad_stick painted in graphic: {:?}",
        n64_drawn.iter().map(|d| &d.2).collect::<Vec<_>>()
    );
}

/// Graphic and TalkBack text on Android's controls help card name the exact same pause/chord key (BACK vs HOME vs Pause),
/// active fast-forward speed, rewind availability and player limitations (Rewind off, Hardcore, no-states core, experimental)
/// in both English and German.
#[test]
fn android_controls_help_matches_active_key_speed_rewind_and_limitations_in_graphic_and_text() {
    let _lock = CARD_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    type_scale::set_system_scale(1.0);
    type_scale::set(TextSize::Normal);

    let gba = pocket_ui::controls::Mapping::defaults("gba");
    let saturn = pocket_ui::controls::Mapping::defaults("saturn");
    let paint_and_read = |state: &play_cards::ControlsState<'_>| -> (Vec<String>, Vec<String>) {
        let mut text = Text::builtin();
        let mut p = vec![0; 1280 * 720];
        let (_, drawn) = pocket_ui::text::boxes::capture_drawn(|| {
            play_cards::paint_controls_for(&mut Canvas::new(&mut p, 1280, 720), &mut text, state, 0)
        });
        let painted = drawn.into_iter().map(|(_, _, s)| s).collect();
        let spoken = play_cards::control_lines_for(state);
        (painted, spoken)
    };

    for lang in [pocket_ui::i18n::Lang::En, pocket_ui::i18n::Lang::De] {
        pocket_ui::i18n::set(lang);
        let ff_word = if lang == pocket_ui::i18n::Lang::De { "Vorspulen" } else { "Fast-forward" };
        let rw_word = if lang == pocket_ui::i18n::Lang::De { "Zurückspulen" } else { "Rewind" };

        // 1. Active pause key BACK vs HOME with Rewind ON and custom ff_speed (2x and max): graphic & TalkBack agree 100%.
        for (key, other, speed, speed_str) in [
            ("BACK", "HOME", pocket_ui::play_speed::FastForward::Times(2), "2x"),
            ("HOME", "BACK", pocket_ui::play_speed::FastForward::Max, "max"),
        ] {
            let state = play_cards::ControlsState {
                split: false,
                system: "gba",
                game: "",
                mapping: &gba,
                core_names: &[],
                touch: false,
                pause_key: key,
                ff_speed: speed,
                hotkeys: Default::default(),
                rewind_on: true,
                hardcore: false,
                no_states: None,
            };
            let (painted, spoken) = paint_and_read(&state);
            let pjoin = painted.join(" | ");
            let sjoin = spoken.join(" | ");
            let want_ff = format!("{ff_word} ({speed_str})");
            let want_r2 = format!("{key} + R2");
            let want_l2 = if lang == pocket_ui::i18n::Lang::De { format!("{key} + L2 halten") } else { format!("Hold {key} + L2") };
            assert!(painted.iter().any(|s| s == key), "{lang:?} {key}: graphic missing keycap {key}: {pjoin}");
            assert!(spoken.iter().any(|s| s.starts_with(&format!("{key}: "))), "{lang:?} {key}: TalkBack missing {key}: {sjoin}");
            assert!(!pjoin.contains(other) && !sjoin.contains(other), "{lang:?} {key}: wrong key {other} leaked: graphic={pjoin} spoken={sjoin}");
            assert!(pjoin.contains(&want_r2) && pjoin.contains(&want_ff), "{lang:?} {key}: graphic missing {want_r2} / {want_ff}: {pjoin}");
            assert!(sjoin.contains(&format!("{want_r2}: {want_ff}")), "{lang:?} {key}: TalkBack missing {want_r2}: {want_ff}: {sjoin}");
            assert!(pjoin.contains(&want_l2) && pjoin.contains(rw_word), "{lang:?} {key}: graphic missing rewind chord {want_l2}: {pjoin}");
            assert!(sjoin.contains(&format!("{want_l2}: {rw_word}")), "{lang:?} {key}: TalkBack missing rewind chord: {sjoin}");
        }

        // 2. Rewind OFF: neither graphic nor TalkBack claims Hold BACK + L2 works; both explain where to turn it on.
        let rw_off = play_cards::ControlsState {
            split: false,
            system: "gba",
            game: "",
            mapping: &gba,
            core_names: &[],
            touch: false,
            pause_key: "BACK",
            ff_speed: pocket_ui::play_speed::FastForward::Times(4),
            hotkeys: Default::default(),
            rewind_on: false,
            hardcore: false,
            no_states: None,
        };
        let (p, s) = paint_and_read(&rw_off);
        let (pj, sj) = (p.join(" "), s.join(" "));
        assert!(!pj.contains("+ L2") && !sj.contains("+ L2"), "{lang:?} rewind_off must not show L2 chord: p={pj} s={sj}");
        let off_hint = if lang == pocket_ui::i18n::Lang::De { "Tempo & Vibration" } else { "Speed & rumble" };
        assert!(pj.contains(off_hint) && sj.contains(off_hint), "{lang:?} rewind_off must guide to {off_hint}: p={pj} s={sj}");

        // 3. Hardcore ON (even when rewind_on=true): suppresses L2 chord and explains Hardcore in both graphic and TalkBack.
        let hc = play_cards::ControlsState {
            split: false,
            system: "gba",
            game: "",
            mapping: &gba,
            core_names: &[],
            touch: false,
            pause_key: "BACK",
            ff_speed: pocket_ui::play_speed::FastForward::Times(4),
            hotkeys: Default::default(),
            rewind_on: true,
            hardcore: true,
            no_states: None,
        };
        let (p, s) = paint_and_read(&hc);
        let (pj, sj) = (p.join(" "), s.join(" "));
        assert!(!pj.contains("+ L2") && !sj.contains("+ L2"), "{lang:?} hardcore must not show L2 chord: p={pj} s={sj}");
        assert!(pj.contains("Hardcore") && sj.contains("Hardcore"), "{lang:?} hardcore notice missing: p={pj} s={sj}");

        // 4. Core without save states (no_states) + experimental system: suppresses L2 chord and states both reasons honestly.
        let no_st = play_cards::ControlsState {
            split: false,
            system: "saturn",
            game: "",
            mapping: &saturn,
            core_names: &[],
            touch: false,
            pause_key: "BACK",
            ff_speed: pocket_ui::play_speed::FastForward::Times(4),
            hotkeys: Default::default(),
            rewind_on: true,
            hardcore: false,
            no_states: Some("Save states are disabled for this core."),
        };
        let (p, s) = paint_and_read(&no_st);
        let (pj, sj) = (p.join(" "), s.join(" "));
        assert!(!pj.contains("+ L2") && !sj.contains("+ L2"), "{lang:?} no_states must not show L2 chord: p={pj} s={sj}");
        assert!(pj.contains("Save states are disabled") && sj.contains("Save states are disabled"), "{lang:?} no_states notice missing: p={pj} s={sj}");
        let exp = if lang == pocket_ui::i18n::Lang::De { "Experimentell" } else { "Experimental" };
        assert!(pj.contains(exp) && sj.contains(exp), "{lang:?} experimental notice missing: p={pj} s={sj}");

        // 5. Touch-only mode: uses Pause, omits physical BACK/HOME + R2/L2 chords in both graphic and TalkBack.
        let touch = play_cards::ControlsState {
            split: false,
            system: "gba",
            game: "",
            mapping: &gba,
            core_names: &[],
            touch: true,
            pause_key: "BACK",
            ff_speed: pocket_ui::play_speed::FastForward::Times(4),
            hotkeys: Default::default(),
            rewind_on: true,
            hardcore: false,
            no_states: None,
        };
        let (p, s) = paint_and_read(&touch);
        let (pj, sj) = (p.join(" "), s.join(" "));
        assert!(p.iter().any(|x| x == "Pause") && s.iter().any(|x| x.starts_with("Pause: ")), "{lang:?} touch uses Pause: p={pj} s={sj}");
        assert!(!pj.contains("+ R2") && !pj.contains("+ L2") && !sj.contains("+ R2") && !sj.contains("+ L2"), "{lang:?} touch omits physical chords: p={pj} s={sj}");
    }
    pocket_ui::i18n::set(pocket_ui::i18n::Lang::En);
}

/// Controls help card renders cleanly inside canvas bounds across every target screen size, Normal & Large text, and
/// Barlow + Retro (Departure Mono & Pixelify) styles with zero edge clipping.
#[test]
fn android_controls_help_fits_all_target_screens_styles_and_text_sizes() {
    let _lock = CARD_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    pocket_ui::i18n::set(pocket_ui::i18n::Lang::En);
    type_scale::set_system_scale(1.0);

    let mut remapped = pocket_ui::controls::Mapping::defaults("gba");
    remapped.target[8] = Some(0);
    remapped.target[0] = Some(8);
    let state = play_cards::ControlsState {
        split: false,
        system: "gba",
        game: "",
        mapping: &remapped,
        core_names: &[],
        touch: false,
        pause_key: "BACK",
        ff_speed: pocket_ui::play_speed::FastForward::Times(4),
        hotkeys: Default::default(),
        rewind_on: true,
        hardcore: false,
        no_states: None,
    };

    let sizes = [(640u32, 480u32), (720, 720), (960, 720), (1024, 768), (1280, 720), (1920, 1080), (2560, 1600)];
    let styles = [
        ("barlow", pocket_ui::font_style::FontStyle::Barlow, pocket_ui::font_style::RetroLetters::Departure),
        ("retro-departure", pocket_ui::font_style::FontStyle::Retro, pocket_ui::font_style::RetroLetters::Departure),
        ("retro-pixelify", pocket_ui::font_style::FontStyle::Retro, pocket_ui::font_style::RetroLetters::Pixelify),
    ];
    let mut faults = Vec::new();
    for (style_name, style, letters) in styles {
        let _style = pocket_ui::font_style::for_this_thread(style, letters);
        for text_size in [TextSize::Normal, TextSize::Large] {
            type_scale::set(text_size);
            let mut text = Text::builtin().following_font();
            for (w, h) in sizes {
                let mut p = vec![0; (w * h) as usize];
                let ((back, max), drawn) = pocket_ui::text::boxes::capture_drawn(|| {
                    play_cards::paint_controls_for(&mut Canvas::new(&mut p, w, h), &mut text, &state, 0)
                });
                if max != 0 {
                    faults.push(format!("{style_name} {text_size:?} {w}x{h}: unexpected scroll max={max}"));
                }
                if back.x < 0 || back.y < 0 || back.x + back.w > w as i32 || back.y + back.h > h as i32 {
                    faults.push(format!("{style_name} {text_size:?} {w}x{h}: Back button out of bounds: {back:?}"));
                }
                for (r, _, s) in &drawn {
                    if r.0 < 0 || r.1 < 0 || r.2 > w as i32 || r.3 > h as i32 {
                        faults.push(format!("{style_name} {text_size:?} {w}x{h}: {s:?} clipped at ({},{})..({},{})", r.0, r.1, r.2, r.3));
                    }
                }
            }
        }
    }
    type_scale::set(TextSize::Normal);
    assert!(faults.is_empty(), "{} layout problem(s):\n{}", faults.len(), faults.join("\n"));
}

#[test]
fn pinch_and_drag_reach_dialogue_and_stay_inside_the_frozen_frame() {
    let mut z = play_cards::Zoom::new("gba");
    assert_eq!(z.part(240, 160), (60, 80, 120, 80), "opens where the handheld dialogue is");
    z.magnify(1.5);
    assert_eq!(z.part(240, 160).2, 80);
    z.pan(-100.0, -100.0);
    assert_eq!(z.part(240, 160), (0, 0, 80, 53));
    z.pan(100.0, 100.0);
    let (x, y, w, h) = z.part(240, 160);
    assert_eq!((x + w, y + h), (240, 160));
    z.magnify(0.001);
    assert_eq!(z.part(240, 160), (0, 0, 240, 160));
}

#[test]
fn a_toggled_button_releases_on_pause_and_state_load() {
    let mut held = pocket_ui::controls::HoldToggle::default();
    assert_eq!(held.apply(1, Some(0)), 1);
    assert_eq!(held.apply(0, Some(0)), 1, "release keeps running");
    assert_eq!(held.apply(1, Some(0)), 0, "next tap lets go");
    held.apply(0, Some(0));
    held.apply(1, Some(0));
    held = Default::default();
    assert_eq!(held.apply(0, Some(0)), 0, "returning from a pause/load never keeps a button latched");
}

#[test]
fn old_short_psp_moment_gets_a_clear_explanation_and_remains_loadable() {
    use pocket_ui::{frozen_phone, libretro::Resume, slots};
    let d = tempfile::tempdir().unwrap();
    let base = d.path().join("Game");
    let raw = base.with_extension("pstate.auto");
    let old = b"old short PSP moment";
    std::fs::write(raw, old).unwrap();
    let mut session = pocket_ui::moments::open(&base, d.path(), pocket_ui::moments::Rotates::No).begin(std::time::Duration::ZERO);
    let boot = pocket_ui::resume_gate::Loaded::new(session.epochs());
    assert!(matches!(session.claim(&boot), pocket_ui::moments::Claim::Ready(_)));
    session.refuse();
    let notice = frozen_phone::after_resume(&base, Resume::Failed, session.put_aside());
    assert!(notice.iter().any(|s| s.contains("slot 1")));
    assert_eq!(std::fs::read(slots::state_path(&base, 0)).unwrap(), old);
    assert!(play_cards::recovery_note("ppsspp", Resume::Failed).unwrap().contains("in-game save is safe"));
    assert!(play_cards::recovery_note("ppsspp", Resume::Resumed).is_none());
}

#[test]
fn the_short_note_over_the_game_keeps_its_sentences_apart() {
    // Night QA 27.11.2026: "… neu gestartet Der Moment … letzten Platz Dieser PSP-Moment …" in the pill over the game.
    // The recovery page drew every line on its own, only the pill joined them with a bare space.
    use pocket_ui::i18n::{for_this_thread, tr, Lang};
    let lines = ["Couldn't go back to that moment: started fresh", "Its moment is kept under Load, after the last slot",
        play_cards::recovery_note("ppsspp", pocket_ui::libretro::Resume::Failed).unwrap()];
    for lang in [Lang::En, Lang::De, Lang::Es, Lang::Pt, Lang::Fr, Lang::It, Lang::Ko, Lang::Vi] {
        let _l = for_this_thread(lang);
        let translated: Vec<String> = lines.iter().map(|l| tr(l)).collect();
        let msg = play_cards::note_sentences(&translated);
        for pair in translated.windows(2) {
            let joint = &msg[msg.find(pair[0].as_str()).unwrap() + pair[0].len()..];
            assert!(joint.starts_with(". ") || (pair[0].ends_with('.') && joint.starts_with(' ')), "{lang:?}: {msg}");
        }
        assert!(!msg.contains(".."), "{lang:?}: no doubled stop in {msg}");
    }
    for lang in [Lang::Zh, Lang::Ja] {
        let _l = for_this_thread(lang);
        let translated: Vec<String> = lines.iter().map(|l| tr(l)).collect();
        let msg = play_cards::note_sentences(&translated);
        assert_eq!(msg.matches(['。', '.', '！', '？']).count() >= 2, true, "{lang:?}: {msg}");
        assert!(!msg.contains("。。"), "{lang:?}: {msg}");
    }
    let one = vec!["Slot 1 saved".to_string()];
    assert_eq!(play_cards::note_sentences(&one), "Slot 1 saved", "a single line stays as it was");
}

#[test]
fn a_return_after_a_long_break_is_quiet_and_optional() {
    use pocket_ui::where_was_i::{card, Facts, AWAY};
    let f = Facts {
        on: true,
        last_played: Some(100),
        play_secs: 3600,
        easy: true,
        note: "",
        ..Default::default()
    };
    assert!(card(&f, 101).is_none());
    assert!(card(&f, 101 + AWAY).unwrap().played.is_none());
    assert!(card(&Facts { on: false, ..f }, 101 + AWAY).is_none());
}

/// The whole class: every button a launcher or player hint can name comes from some key of an Android pad, and every
/// libretro joypad button (L3/R3 included) has its Android key.
#[test]
fn every_pad_button_a_hint_names_arrives_from_an_android_key() {
    use pocket_ui::pad::{android, Button};
    let reached: std::collections::HashSet<Button> = (0..300).filter_map(android::button).collect();
    for b in [Button::Up, Button::Down, Button::Left, Button::Right, Button::South, Button::East, Button::North, Button::West,
              Button::L1, Button::R1, Button::L2, Button::R2, Button::L3, Button::R3, Button::Select, Button::Start] {
        assert!(reached.contains(&b), "{b:?} has no Android key");
    }
    let bits: std::collections::HashSet<u16> = (0..300).filter_map(android::retro_bit).collect();
    assert_eq!(bits, (0..16).collect(), "every libretro joypad button");
}

#[test]
fn android_other_card_folders_classify_ambiguous_discs_and_archives() {
    use pocket_ui::document_library::{Document, scan};
    let docs = [
        ("Game Boy Advance (GBA)/Game.zip", "gba"),
        ("Nintendo Game Boy Advance/Game.zip", "gba"),
        ("Sega Genesis/Game.bin", "megadrive"),
        ("Sony PlayStation/Game.chd", "psx"),
    ];
    for (relative, system) in docs {
        let games = scan(vec![Document { root_name: String::new(),uri: "content://qa/game".into(),id: relative.into(),authority: "qa".into(),relative: relative.into(),sheet: String::new(),size: 100}]);
        assert_eq!(games.len(), 1, "{relative} must reach the shelf");
        assert_eq!(games[0].system_id, system, "{relative}");
    }
}

#[test]
fn android_card_art_prefers_boxes_and_never_crosses_saf_grants_or_game_regions() {
    use pocket_ui::document_library::{Document, scan};
    let doc = |root: &str, path: &str, sheet: &str| Document { root_name: String::new(),uri:format!("content://qa/tree/{root}/document/{path}"),authority:"qa".into(),id:format!("{root}/{path}"),relative:path.into(),sheet:sheet.into(),size:100};
    let games = scan(vec![
        doc("a","Game Boy Advance (GBA)/Game (USA).zip",""),
        doc("a","Game Boy Advance (GBA)/images/Game (USA)-image.png",""),
        doc("a","Game Boy Advance (GBA)/Imgs/Game (USA).jpg",""),
        doc("a","Game Boy Advance (GBA)/Game (Europe).cht","cheat0_desc = \"Wrong region\"\ncheat0_code = \"123\"\n"),
        doc("b","Game Boy Advance (GBA)/covers/Game (USA).png",""),
        doc("a","Game Boy Advance (GBA)/images/Game (USA)-marquee.png",""),
    ]);
    assert_eq!(games.len(),1);
    assert_eq!(games[0].covers.len(),2);
    assert!(games[0].covers[0].contains("/Imgs/"),"the box wins over the screenshot");
    assert_eq!(games[0].pictures.len(),1);
    assert!(games[0].cheats.is_empty(),"a different region's cheats never apply");
    let games=scan(vec![doc("a","gb/Game.gb",""),doc("a","gb/Game.cht","cheat0_desc = \"Lives\"\ncheat0_code = \"010301C0\"\n"),doc("a","gb/gamelist.xml","<gameList><game><path>./Game.gb</path><image>./unknown.png</image><cover>./covers/Game.png</cover></game></gameList>"),doc("a","gb/covers/Game.png","")]);
    assert!(games[0].cheats.contains("Lives"));
    assert_eq!(games[0].covers.len(),1,"XML and folder references to the same image are deduplicated");
}

#[test]
fn android_cheat_switches_are_per_identity_and_failed_writes_leave_the_core_unchanged() {
    use pocket_ui::cheats::CheatMenu;
    let dir=tempfile::tempdir().unwrap();
    let file=dir.path().join("game-core.json");
    let text="cheat0_desc = \"Lives\"\ncheat0_code = \"010301C0\"\ncheat1_desc = \"Unsupported\"\ncheat1_address = \"12\"\ncheat1_value = \"3\"\ncheat1_cheat_type = \"1\"\n";
    let mut menu=CheatMenu::from_text("snes",file.clone(),text).unwrap();
    assert!(menu.codes().is_empty(),"cheats start off");
    menu.try_press(0).unwrap();
    assert_eq!(menu.codes(),["010301C0"]);
    assert_eq!(menu.unsupported(),1);
    let mut menu=CheatMenu::from_text("snes",file.clone(),text).unwrap();
    assert_eq!(menu.codes(),["010301C0"],"relaunch remembers the choice");
    assert!(CheatMenu::from_text("snes",dir.path().join("other-core.json"),text).unwrap().codes().is_empty());
    // Replace the containing folder with a regular file; this fails even when tests run as root.
    std::fs::remove_file(file).unwrap();
    let blocked=dir.path().join("blocked");std::fs::write(&blocked,b"not a directory").unwrap();
    let mut failed=CheatMenu::from_text("snes",blocked.join("game.json"),text).unwrap();
    assert!(failed.try_press(0).is_err());
    assert!(failed.codes().is_empty());
    menu.try_press(1).unwrap();assert!(menu.codes().is_empty(),"All off resets the codes");
}

/// The player's own files read through every fault (missing, empty, cut, flipped, wrong encoding, too big): the launcher.json
/// fallback (`android_games::load_preferences`, as `player.rs` reads it) and a game's remembered button names
/// (`android-buttons/<game>.json`): a valid name survives, a broken file still gives named controls.
#[test]
fn file_source_rule_player_preferences_and_buttons() {
    let d = tempfile::tempdir().unwrap();
    let file = d.path().join("launcher.json");
    let seed = serde_json::to_vec(&serde_json::json!({"selected_uri": "reader://game", "selected_key": "reader-game", "haptics": true})).unwrap();
    for (label, bytes) in crate::file_faults::faults(&seed) {
        let _ = std::fs::remove_file(&file);
        if let Some(bytes) = bytes { std::fs::write(&file, bytes).unwrap(); }
        let player: serde_json::Value = pocket_ui::android_games::load_preferences(d.path());
        if label == "valid" { assert_eq!(player["selected_key"], "reader-game"); }
    }
    let key = "reader-game";
    let names = vec![Target { id: 0, label: "Reader jump".into() }];
    let seed = serde_json::to_vec(&names).unwrap();
    let file = d.path().join("android-buttons/reader-game.json");
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    for (label, bytes) in crate::file_faults::faults(&seed) {
        let _ = std::fs::remove_file(&file);
        if let Some(bytes) = bytes { std::fs::write(&file, bytes).unwrap(); }
        let got = play_cards::remembered_names(d.path(), key);
        if label == "valid" { assert_eq!(got[0].label, "Reader jump"); }
        let lines = play_cards::control_lines("gba", "Reader Rule Game", &got, false);
        assert!(!lines.is_empty() && lines.iter().all(|l| !l.trim().is_empty()), "{label}: unnamed controls");
    }
}

// ---- A DS game split over two displays (`ds_dual`) ---------------------------------------------------------------------

/// A framebuffer of `w` x `h` made current in the compositor's context (the second display's surface stands in).
#[cfg(test)]
fn gl_second_target(w: i32, h: i32) {
    use glow::HasContext;
    let lib = unsafe { libloading::Library::new("libEGL.so.1").unwrap() };
    let get: libloading::Symbol<unsafe extern "C" fn(*const std::ffi::c_char) -> *const std::ffi::c_void> = unsafe { lib.get(b"eglGetProcAddress").unwrap() };
    let gl = unsafe { glow::Context::from_loader_function_cstr(|n| get(n.as_ptr())) };
    unsafe {
        let fbo = gl.create_framebuffer().unwrap();
        gl.bind_framebuffer(glow::FRAMEBUFFER, Some(fbo));
        let color = gl.create_renderbuffer().unwrap();
        gl.bind_renderbuffer(glow::RENDERBUFFER, Some(color));
        gl.renderbuffer_storage(glow::RENDERBUFFER, glow::RGBA8, w, h);
        gl.framebuffer_renderbuffer(glow::FRAMEBUFFER, glow::COLOR_ATTACHMENT0, glow::RENDERBUFFER, Some(color));
        assert_eq!(gl.check_framebuffer_status(glow::FRAMEBUFFER), glow::FRAMEBUFFER_COMPLETE);
    }
}

/// What a pixel of a split DS frame is: the upper screen (green, its last row yellow), the lower one (blue, its first row
/// red), or black.
#[cfg(test)]
fn ds_colour(p: &[u8]) -> &'static str {
    let near = |c: [u8; 3]| p[..3].iter().zip(c).all(|(a, b)| a.abs_diff(b) <= 8);
    if near([0, 0xc0, 0]) { "upper" } else if near([0xff, 0xff, 0]) { "upper edge" } else if near([0, 0, 0xc0]) { "lower" } else if near([0xff, 0, 0]) { "lower edge" } else if near([0, 0, 0]) { "black" } else { "other" }
}

/// The rows of a framebuffer read bottom row first, as (top-down row, what each pixel is) for the columns asked.
#[cfg(test)]
fn ds_rows(rgba: &[u8], (w, h): (i32, i32), columns: &[i32]) -> Vec<Vec<&'static str>> {
    (0..h).map(|y| {
        let row = (h - 1 - y) as usize * w as usize * 4;
        columns.iter().map(|&x| ds_colour(&rgba[row + x as usize * 4..row + x as usize * 4 + 4])).collect()
    }).collect()
}

/// A DS game on a dual-screen handheld: the upper display shows the DS's upper screen and nothing of the lower one, in the
/// rectangle the picture has there; the lower display shows exactly the lower screen, as large as it fits, black around
/// it: on the Retroid Pocket Duo's 1280x960 filled, on the AYN Thor's 1240x1080 with bands above and below. The screens'
/// edge rows (yellow, red) show where the cut lies: on the edge of each display's picture, never on the other display.
#[test]
fn a_split_ds_game_shows_each_screen_on_its_own_display_and_nothing_of_the_other() {
    use pocket_ui::ds_dual::Half;
    let _lock = GL_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let (fw, fh) = (256u32, 384u32);
    let px = (0..fh).flat_map(|y| (0..fw).map(move |_| match y { 191 => 0xffff00, 192 => 0xff0000, y if y < 191 => 0x00c000, _ => 0x0000c0 })).collect();
    let image = pocket_ui::image::Image { w: fw, h: fh, px };
    let (w, h) = (1920, 1080);
    let Some((mut gfx, _context)) = gl_player(w, h) else { return };
    gfx.frame_in_background(false);
    // The upper display: the DS's upper screen where Picture places one DS screen (1440x1080, centred).
    gfx.crop = Some(Half::Top);
    let rect = pocket_ui::touch::Area { x: 240, y: 0, w: 1440, h: 1080 };
    let overlay = vec![0u32; (w * h) as usize];
    gfx.present(&overlay, (w, h), (0, 0, w, h), Some((&image, rect)), true, &[], None, ((w, h), (0, 0, w, h)));
    let rows = ds_rows(&gl_read(w, h), (w, h), &[0, 239, 240, 960, 1679, 1680, 1919]);
    // The DS row a display row shows (nearest texel); None where it sits on the line between two rows.
    let ds_row = |y: i32, top: i32, height: i32| {
        let at = (y - top) as f32 + 0.5;
        let row = at * 192.0 / height as f32;
        (row - row.round()).abs().gt(&0.02).then_some(row.floor() as i32)
    };
    for (y, row) in rows.iter().enumerate() {
        let Some(ds) = ds_row(y as i32, 0, 1080) else { continue };
        let picture = if ds == 191 { "upper edge" } else { "upper" };
        assert_eq!(row, &vec!["black", "black", picture, picture, picture, "black", "black"], "upper display, row {y}");
    }
    // The lower displays: the DS's lower screen, its first row (red) at the top of its rectangle.
    for (size, top, bottom) in [((1280, 960), 0, 960), ((1240, 1080), 75, 1005), ((960, 720), 0, 720)] {
        gl_second_target(size.0, size.1);
        gfx.draw_lower(size, Some(Half::Bottom));
        let rows = ds_rows(&gl_read(size.0, size.1), size, &[0, size.0 / 2, size.0 - 1]);
        for (y, row) in rows.iter().enumerate() {
            let y = y as i32;
            let want = if y < top || y >= bottom {
                "black"
            } else {
                match ds_row(y, top, bottom - top) {
                    Some(0) => "lower edge",
                    Some(_) => "lower",
                    None => continue,
                }
            };
            assert_eq!(row, &vec![want; 3], "lower display {size:?}, row {y}");
        }
    }
    // No split picture yet (the core still changing its layout): the second display is black, not a squeezed frame.
    let side = pocket_ui::image::Image { w: 512, h: 192, px: vec![0x00c000; 512 * 192] };
    gl_second_target(1280, 960);
    gfx.crop = None;
    gfx.present(&overlay, (w, h), (0, 0, w, h), Some((&side, rect)), true, &[], None, ((w, h), (0, 0, w, h)));
    gfx.draw_lower((1280, 960), Some(Half::Bottom));
    assert!(ds_rows(&gl_read(1280, 960), (1280, 960), &[0, 640, 1279]).iter().flatten().all(|&p| p == "black"));
}

/// Options › Picture preview + 1:1 loupe and Options › Zoom on a dual-screen handheld (DS and GBA DS):
/// when the dual-screen split is active, placement uses the single active screen's shape (4:3 `1440x1080` for DS,
/// 3:2 `1620x1080` for GBA DS on a 1920x1080 upper panel, never narrow 720x1080 / 810x1080 stacked), and
/// `render_preview` + `preview::from_screen` paint only that active half so the 1:1 loupe sits cleanly in the centre
/// of the active screen instead of straddling the top/bottom seam. Swapping screens flips the preview to the other half.
#[test]
fn dual_screen_picture_preview_and_loupe_show_only_the_active_screen_for_ds_and_gba_ds() {
    use pocket_ui::ds_dual::{self, Half};
    let dir = pocket_ui::testutil::TestDir::new("dual-preview-loupe");
    let window = (1920i32, 1080i32);
    let view = (0, 0, 1920, 1080);

    // 1. Placement geometry (unconditional, runs even without EGL): exact single-screen aspect while split, stacked unsplit.
    let cases: [(&str, &str, (u32, u32), f64, (i32, i32, i32, i32), (i32, i32, i32, i32)); 2] = [
        ("nds", "melondsds", (256, 384), 256.0 / 384.0, (240, 0, 1440, 1080), (600, 0, 720, 1080)),
        ("gba", "gba_ds", (480, 640), 480.0 / 640.0, (150, 0, 1620, 1080), (555, 0, 810, 1080)),
    ];
    for &(system, core, frame_sz, av_aspect, want_split, want_unsplit) in &cases {
        let mut settings = picture::Settings::load(&dir, system, std::path::Path::new("game.rom"), Default::default());
        settings.set_values(&[("scaling", "aspect".into()), ("frame", "none".into())]).unwrap();

        let (native, aspect, crop) = ds_dual::main_screen_geometry(core, frame_sz, av_aspect, Some(Half::Top));
        assert_eq!(crop, Some(Half::Top), "{core}");
        let space = settings.place(window, view, window, native, aspect, false);
        assert_eq!(
            (space.game.x, space.game.y, space.game.w, space.game.h),
            want_split,
            "{core}: split preview must place the single screen at {want_split:?}"
        );

        let (native_full, aspect_full, crop_full) = ds_dual::main_screen_geometry(core, frame_sz, av_aspect, None);
        assert_eq!(crop_full, None, "{core} unsplit");
        let space_full = settings.place(window, view, window, native_full, aspect_full, false);
        assert_eq!(
            (space_full.game.x, space_full.game.y, space_full.game.w, space_full.game.h),
            want_unsplit,
            "{core}: unsplit preview keeps both stacked screens at {want_unsplit:?}"
        );
    }

    // 2. Real headless GLES `render_preview` + `preview::from_screen` (overview + 1:1 loupe) pixel check.
    // (`gl_player` panics when `POCKET_REQUIRE_GL=1` and skips cleanly on minimal hosts without EGL.)
    let _lock = GL_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let (pw, ph) = (640i32, 360i32); // exact 16:9 scaled down from 1920x1080 for fast Mesa readback
    let pview = (0, 0, pw, ph);
    if let Some((mut gfx, _context)) = gl_player(pw, ph) {
        gfx.frame_in_background(false);

        for &(system, core, (fw, fh), av_aspect, _, _) in &cases {
            let mid = fh / 2;
            let px = (0..fh)
                .flat_map(|y| {
                    (0..fw).map(move |_| match y {
                        y if y == mid - 1 => 0xffff00, // last row of top screen (yellow seam)
                        y if y == mid => 0xff0000,     // first row of bottom screen (red seam)
                        y if y < mid => 0x00c000,      // top screen interior (green)
                        _ => 0x0000c0,                 // bottom screen interior (blue)
                    })
                })
                .collect();
            let image = pocket_ui::image::Image { w: fw, h: fh, px };
            gfx.system = system.to_string();
            gfx.core = core.to_string();

            let mut settings = picture::Settings::load(&dir, system, std::path::Path::new("game.rom"), Default::default());
            settings.set_values(&[("scaling", "aspect".into()), ("frame", "none".into())]).unwrap();

            for (half, want_colour, forbidden_colour) in [(Half::Top, "upper", "lower"), (Half::Bottom, "lower", "upper")] {
                let (native, aspect, crop) = ds_dual::main_screen_geometry(core, (fw, fh), av_aspect, Some(half));
                let space = settings.place((pw, ph), pview, (pw, ph), native, aspect, false);
                let (rgba, drawn) = gfx
                    .render_preview((pw, ph), pview, (&image, space.game), None, (space.size, space.view), crop)
                    .expect("offscreen dual-screen preview");
                assert!(drawn, "{core} {half:?}");

                // Whole preview: black outside `space.game`, only the chosen half inside (never the opposite screen).
                let mid_row = (ph as usize / 2) * (pw as usize) * 4;
                let left_px = ds_colour(&rgba[mid_row + 4..mid_row + 8]);
                let centre_px = ds_colour(&rgba[mid_row + (pw as usize / 2) * 4..mid_row + (pw as usize / 2) * 4 + 4]);
                assert_eq!(left_px, "black", "{core} {half:?}: side letterbox must be black");
                assert_eq!(centre_px, want_colour, "{core} {half:?}: centre must show {want_colour}, not seam/other screen");

                // 1:1 loupe (`preview::from_screen`): dead centre of the active single screen, ZERO seam/opposite pixels!
                let (detail, whole) = pocket_ui::preview::from_screen(&rgba, pw as u32, ph as u32, 64, 64);
                let px_colour = |argb: u32| {
                    let rgb = [((argb >> 16) & 0xff) as u8, ((argb >> 8) & 0xff) as u8, (argb & 0xff) as u8, 255];
                    ds_colour(&rgb)
                };
                assert!(
                    detail.px.iter().all(|&p| px_colour(p) == want_colour),
                    "{core} {half:?}: 1:1 loupe hit seam or other screen (expected pure {want_colour})"
                );
                assert!(
                    whole.px.iter().all(|&p| px_colour(p) != forbidden_colour),
                    "{core} {half:?}: overview preview leaked {forbidden_colour} pixels from the other screen"
                );
            }
        }
    }
}

/// Dual-screen split Top-Lid screen frames for Nintendo DS, GBA DS and Nintendo 3DS:
/// - `frame == "none"` (`self.picture.frame == 0`) leaves pillarboxes completely black.
/// - `frame` on (`auto`, `console`, `twin`, `wide`, `clamshell` + finishes) plans the console's native-resolution
///   `Style::TopLid` in the pillarboxes without shrinking the active single screen or drawing a centre hinge.
/// - Live gameplay (`Graphics::present`) and `Options › Picture` (`Graphics::render_preview`) paint the exact same
///   Top-Lid pillarboxes and overwrite 0 pixels of the active game rectangle (both before and after Swap screens).
#[test]
fn dual_screen_split_draws_top_lid_frame_for_ds_gba_ds_and_3ds_in_live_and_picture_preview() {
    use pocket_ui::bezel::{self, Style, TopLid, TopLidFinish};
    use pocket_ui::ds_dual::{self, Half};

    let dir = pocket_ui::testutil::TestDir::new("dual-split-top-lid");

    // 1. Placement & frame_plan_for checks across 1920x1080, 1280x720 and 2560x1600 for DS, GBA DS and 3DS.
    let geometry_cases: &[(&str, (u32, u32), f64, (i32, i32), (i32, i32, i32, i32), Style, Style)] = &[
        (
            "nds", (256, 192), 4.0 / 3.0, (1920, 1080), (240, 0, 1440, 1080),
            Style::TopLid(TopLid::Ds(TopLidFinish::Onyx)),
            Style::TopLid(TopLid::Ds(TopLidFinish::Titanium)),
        ),
        (
            "nds", (256, 192), 4.0 / 3.0, (1280, 720), (160, 0, 960, 720),
            Style::TopLid(TopLid::Ds(TopLidFinish::Onyx)),
            Style::TopLid(TopLid::Ds(TopLidFinish::Titanium)),
        ),
        (
            "nds", (256, 192), 4.0 / 3.0, (2560, 1600), (213, 0, 2133, 1600),
            Style::TopLid(TopLid::Ds(TopLidFinish::Onyx)),
            Style::TopLid(TopLid::Ds(TopLidFinish::Titanium)),
        ),
        (
            "gba", (480, 320), 1.5, (1920, 1080), (150, 0, 1620, 1080),
            Style::TopLid(TopLid::GbaDs(TopLidFinish::Graphite)),
            Style::TopLid(TopLid::GbaDs(TopLidFinish::Indigo)),
        ),
        (
            "3ds", (400, 240), 5.0 / 3.0, (1920, 1080), (60, 0, 1800, 1080),
            Style::TopLid(TopLid::N3ds(TopLidFinish::Cosmo)),
            Style::TopLid(TopLid::N3ds(TopLidFinish::Titanium)),
        ),
    ];

    for &(system, native, aspect, window, want_rect, want_auto, want_console) in geometry_cases {
        let view = (0, 0, window.0, window.1);
        let mut settings = picture::Settings::load(&dir, system, std::path::Path::new("game.rom"), Default::default());

        // Off (`frame == "none"`): no frame planned.
        settings.set_values(&[("scaling", "aspect".into()), ("frame", "none".into())]).unwrap();
        assert_eq!(settings.frame, 0);
        let space = settings.place_for(window, view, window, native, aspect, false, true);
        assert_eq!((space.game.x, space.game.y, space.game.w, space.game.h), want_rect, "{system} {window:?} none");
        let room = picture::Settings::frame_room(space.size, false, space.game, (0, space.size.1));
        assert!(settings.frame_plan_for(system, space.size, space.view, room, space.game, native.0, true).is_none());

        // Auto & Console in split keep the full single-screen geometry and plan the native TopLid style.
        for (mode, want_style) in [("auto", want_auto), ("console", want_console)] {
            settings.set_values(&[("scaling", "aspect".into()), ("frame", mode.into())]).unwrap();
            assert_ne!(settings.frame, 0);
            let space = settings.place_for(window, view, window, native, aspect, false, true);
            assert_eq!(
                (space.game.x, space.game.y, space.game.w, space.game.h),
                want_rect,
                "{system} {window:?} {mode}: split frame must not shrink single screen"
            );
            let room = picture::Settings::frame_room(space.size, false, space.game, (0, space.size.1));
            let plan = settings
                .frame_plan_for(system, space.size, space.view, room, space.game, native.0, true)
                .unwrap_or_else(|| panic!("{system} {window:?} {mode}: missing split frame_plan"));
            assert_eq!(plan.style, want_style, "{system} {window:?} {mode}");
            assert_eq!(plan.room, (0, 0, window.0 as u32, window.1 as u32), "{system} {window:?} {mode}: native display pixels");
            assert_eq!(
                (plan.hole.x as i32, plan.hole.y as i32, plan.hole.w as i32, plan.hole.h as i32),
                want_rect,
                "{system} {window:?} {mode}: exact hole"
            );
            let b = bezel::generate(plan.style, plan.room.2, plan.room.3, plan.hole, plan.px)
                .unwrap_or_else(|| panic!("{system} {window:?} {mode}: bezel::generate failed"));
            assert!(b.inlay.is_none(), "{system} {window:?} {mode}: no stacked hinge");
        }
    }

    // GBA DS respects existing Clamshell colour finishes and Glow in dual-screen split.
    let mut gba = picture::Settings::load(&dir, "gba", std::path::Path::new("game.gba"), Default::default());
    gba.set_values(&[("frame", "clamshell".into()), ("frame_clamshell", "cobalt".into())]).unwrap();
    assert_eq!(gba.frame_style_for("gba", true), Some(Style::TopLid(TopLid::GbaDs(TopLidFinish::Cobalt))));
    gba.set_values(&[("frame", "glow".into())]).unwrap();
    assert_eq!(gba.frame_style_for("gba", true), Some(Style::Glow(bezel::system_colour("gba"))));

    // 2. Real headless GLES live `present` + `Options › Picture` `render_preview` pixel verification.
    let _lock = GL_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let (pw, ph) = (640i32, 360i32); // 16:9 panel ratio
    let pview = (0, 0, pw, ph);
    if let Some((mut gfx, _context)) = gl_player(pw, ph) {
        gfx.frame_in_background(false);
        let empty_overlay = vec![0u32; (pw * ph) as usize];

        let gl_cases: &[(&str, &str, (u32, u32), f64)] = &[
            ("nds", "melondsds", (256, 384), 256.0 / 384.0),
            ("gba", "gba_ds", (480, 640), 480.0 / 640.0),
        ];
        for &(system, core, (fw, fh), av_aspect) in gl_cases {
            let mid = fh / 2;
            let px = (0..fh)
                .flat_map(|y| {
                    (0..fw).map(move |_| if y < mid { 0x00c000 } else { 0x0000c0 })
                })
                .collect();
            let image = pocket_ui::image::Image { w: fw, h: fh, px };
            gfx.system = system.to_string();
            gfx.core = core.to_string();

            let mut settings = picture::Settings::load(&dir, system, std::path::Path::new("game.rom"), Default::default());

            for half in [Half::Top, Half::Bottom] {
                let want_colour = if half == Half::Top { "upper" } else { "lower" };
                let (native, aspect, crop) = ds_dual::main_screen_geometry(core, (fw, fh), av_aspect, Some(half));
                assert_eq!(crop, Some(half));

                // With frame == "auto": both live `present` and `render_preview` draw the exact same Top-Lid
                // pillarboxes and leave every pixel of the active game rectangle untouched.
                settings.set_values(&[("scaling", "aspect".into()), ("frame", "auto".into())]).unwrap();
                let space = settings.place_for((pw, ph), pview, (pw, ph), native, aspect, false, true);
                let room = picture::Settings::frame_room(space.size, false, space.game, (0, space.size.1));
                let plan = settings
                    .frame_plan_for(system, space.size, space.view, room, space.game, native.0, true)
                    .expect("TopLid plan");

                let (preview_rgba, drawn) = gfx
                    .render_preview((pw, ph), pview, (&image, space.game), Some(&plan), (space.size, space.view), crop)
                    .expect("offscreen TopLid preview");
                assert!(drawn, "{core} {half:?}: preview frame drawn");

                // `render_preview` restores framebuffer 0 (surfaceless in headless EGL); bind an offscreen target for live `present`.
                gl_second_target(pw, ph);
                gfx.crop = crop;
                gfx.present(&empty_overlay, (pw, ph), pview, Some((&image, space.game)), true, &[], Some(&plan), (space.size, space.view));
                let live_bottom_up = gl_read(pw, ph);
                let row_bytes = (pw * 4) as usize;
                let live_rgba: Vec<u8> = live_bottom_up.chunks_exact(row_bytes).rev().flatten().copied().collect();

                let gx0 = space.game.x as usize;
                let gx1 = (space.game.x + space.game.w) as usize;
                let mid_row = (ph as usize / 2) * (pw as usize) * 4;

                let has_lit = |buf: &[u8], mut xs: std::ops::Range<usize>| {
                    xs.any(|x| {
                        let i = mid_row + x * 4;
                        buf[i] > 10 || buf[i + 1] > 10 || buf[i + 2] > 10
                    })
                };
                assert!(has_lit(&live_rgba, 0..gx0), "{core} {half:?}: live left pillarbox must show TopLid");
                assert!(has_lit(&live_rgba, gx1..pw as usize), "{core} {half:?}: live right pillarbox must show TopLid");
                assert!(has_lit(&preview_rgba, 0..gx0), "{core} {half:?}: preview left pillarbox must show TopLid");
                assert!(has_lit(&preview_rgba, gx1..pw as usize), "{core} {half:?}: preview right pillarbox must show TopLid");

                // Preview and live play paint identical pillarboxes.
                assert_eq!(
                    &live_rgba[mid_row..mid_row + gx0 * 4],
                    &preview_rgba[mid_row..mid_row + gx0 * 4],
                    "{core} {half:?}: Options › Picture preview must match live TopLid left pillarbox"
                );
                assert_eq!(
                    &live_rgba[mid_row + gx1 * 4..mid_row + (pw as usize) * 4],
                    &preview_rgba[mid_row + gx1 * 4..mid_row + (pw as usize) * 4],
                    "{core} {half:?}: Options › Picture preview must match live TopLid right pillarbox"
                );

                // Every active game pixel matches the selected screen half (0 overwritten pixels, no hinge).
                for y in (space.game.y..space.game.y + space.game.h).step_by(9) {
                    let row = y as usize * pw as usize * 4;
                    for x in (gx0..gx1).step_by(9) {
                        assert_eq!(ds_colour(&live_rgba[row + x * 4..row + x * 4 + 4]), want_colour, "{core} {half:?} live ({x},{y})");
                        assert_eq!(ds_colour(&preview_rgba[row + x * 4..row + x * 4 + 4]), want_colour, "{core} {half:?} preview ({x},{y})");
                    }
                }

                // With frame == "none": pillarboxes stay completely black (0, 0, 0).
                settings.set_values(&[("scaling", "aspect".into()), ("frame", "none".into())]).unwrap();
                let none_plan = settings.frame_plan_for(system, space.size, space.view, room, space.game, native.0, true);
                assert!(none_plan.is_none());
                let (none_rgba, _) = gfx
                    .render_preview((pw, ph), pview, (&image, space.game), none_plan.as_ref(), (space.size, space.view), crop)
                    .expect("offscreen frameless preview");
                assert!(
                    (0..gx0).chain(gx1..pw as usize).all(|x| {
                        let i = mid_row + x * 4;
                        none_rgba[i] == 0 && none_rgba[i + 1] == 0 && none_rgba[i + 2] == 0
                    }),
                    "{core} {half:?}: frame == none must keep pillarboxes pure black"
                );
            }
        }
    }
}

/// Guard test (3DS + Azahar dual-screen integration): verifies that `ds_dual::supports("3ds", "azahar")`,
/// `shown_split_for`, `main_screen_geometry` (5:3 top and 4:3 cropped bottom after Swap, at 1x and 2x),
/// `picture::Settings::frame_plan_for` (`Style::TopLid(TopLid::N3ds(_))`), and both live `present` and
/// `Options › Picture` `render_preview` wire 3DS/Azahar end-to-end with zero pillarbox bleed or hinge inlay.
#[test]
fn dual_screen_3ds_azahar_top_lid_live_and_picture_with_swap() {
    use pocket_ui::bezel::{self, Style, TopLid, TopLidFinish};
    use pocket_ui::ds_dual::{self, DualProfile, Half, Split};

    assert!(ds_dual::supports("3ds", "azahar"), "Azahar 3DS must enable dual-screen split");
    let dir = crate::testutil::TestDir::new("top-lid-3ds-azahar");
    let window = (1920i32, 1080i32);
    let view = (0, 0, window.0, window.1);

    // 1. Live split resolution, geometry, and TopLid::N3ds plan across 1x (400x480) & 2x (800x960), normal & swapped.
    for frame in [(400u32, 480u32), (800u32, 960u32)] {
        assert_eq!(ds_dual::profile_for("azahar", frame), Some(DualProfile::N3ds));
        for (swapped, want_half, want_native, want_rect) in [
            (false, Half::Top, (frame.0, frame.1 / 2), (60, 0, 1800, 1080)),
            (true, Half::Bottom, (frame.0 * 4 / 5, frame.1 / 2), (240, 0, 1440, 1080)),
        ] {
            let split = Split::new(true, swapped);
            let active = ds_dual::shown_split_for("azahar", Some(split), Some(frame), true)
                .expect("3DS split active when second display is ready");
            assert_eq!(active.main, want_half);
            let (native, aspect, crop) = ds_dual::main_screen_geometry("azahar", frame, 400.0 / 480.0, Some(active.main));
            assert_eq!(native, want_native, "frame={frame:?} swapped={swapped}");
            assert_eq!(crop, Some(want_half));

            let mut settings = picture::Settings::load(&dir, "3ds", std::path::Path::new("game.3ds"), Default::default());
            for (mode, want_finish) in [("auto", TopLidFinish::Cosmo), ("console", TopLidFinish::Titanium)] {
                settings.set_values(&[("scaling", "aspect".into()), ("frame", mode.into())]).unwrap();
                let space = settings.place_for(window, view, window, native, aspect, false, crop.is_some());
                assert_eq!((space.game.x, space.game.y, space.game.w, space.game.h), want_rect, "frame={frame:?} swapped={swapped} {mode}");
                let room = picture::Settings::frame_room(space.size, false, space.game, (0, space.size.1));
                let plan = settings
                    .frame_plan_for("3ds", space.size, space.view, room, space.game, native.0, crop.is_some())
                    .expect("3DS TopLid plan");
                assert_eq!(plan.style, Style::TopLid(TopLid::N3ds(want_finish)));
                let b = bezel::generate(plan.style, plan.room.2, plan.room.3, plan.hole, plan.px)
                    .expect("TopLid::N3ds bezel");
                assert!(b.inlay.is_none(), "3DS TopLid must not draw a centre hinge");
            }
        }
    }

    // 2. Headless GLES pixel verification: live `present` and `Options › Picture` `render_preview` match for both
    //    5:3 Top screen and 4:3 horizontally-cropped Bottom screen (after Swap), with zero black-margin bleed.
    let _lock = GL_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let (pw, ph) = (640i32, 360i32);
    let pview = (0, 0, pw, ph);
    if let Some((mut gfx, _context)) = gl_player(pw, ph) {
        gfx.frame_in_background(false);
        gfx.system = "3ds".to_string();
        gfx.core = "azahar".to_string();
        let empty_overlay = vec![0u32; (pw * ph) as usize];

        let (fw, fh) = (400u32, 480u32);
        let px: Vec<u32> = (0..fh)
            .flat_map(|y| {
                (0..fw).map(move |x| {
                    if y < fh / 2 {
                        0x00c000 // top 5:3 screen: green
                    } else if x >= 40 && x < 360 {
                        0x0000c0 // bottom 4:3 active screen (u in 0.1..0.9): blue
                    } else {
                        0x000000 // Azahar bottom-half side pillarboxes: black (must be cropped out!)
                    }
                })
            })
            .collect();
        let image = pocket_ui::image::Image { w: fw, h: fh, px };
        let mut settings = picture::Settings::load(&dir, "3ds", std::path::Path::new("game.3ds"), Default::default());

        for (swapped, want_colour) in [(false, "upper"), (true, "lower")] {
            let active = ds_dual::shown_split_for("azahar", Some(Split::new(true, swapped)), Some((fw, fh)), true)
                .expect("3DS split active");
            let (native, aspect, crop) = ds_dual::main_screen_geometry("azahar", (fw, fh), 400.0 / 480.0, Some(active.main));
            assert_eq!(crop, Some(active.main));

            settings.set_values(&[("scaling", "aspect".into()), ("frame", "auto".into())]).unwrap();
            let space = settings.place_for((pw, ph), pview, (pw, ph), native, aspect, false, true);
            let room = picture::Settings::frame_room(space.size, false, space.game, (0, space.size.1));
            let plan = settings
                .frame_plan_for("3ds", space.size, space.view, room, space.game, native.0, true)
                .expect("3DS TopLid plan");
            assert_eq!(plan.style, Style::TopLid(TopLid::N3ds(TopLidFinish::Cosmo)));

            let (preview_rgba, drawn) = gfx
                .render_preview((pw, ph), pview, (&image, space.game), Some(&plan), (space.size, space.view), crop)
                .expect("3DS offscreen TopLid preview");
            assert!(drawn, "3DS swapped={swapped}: preview TopLid frame drawn");

            gl_second_target(pw, ph);
            gfx.crop = crop;
            gfx.present(&empty_overlay, (pw, ph), pview, Some((&image, space.game)), true, &[], Some(&plan), (space.size, space.view));
            let live_bottom_up = gl_read(pw, ph);
            let row_bytes = (pw * 4) as usize;
            let live_rgba: Vec<u8> = live_bottom_up.chunks_exact(row_bytes).rev().flatten().copied().collect();

            let gx0 = space.game.x as usize;
            let gx1 = (space.game.x + space.game.w) as usize;
            let mid_row = (ph as usize / 2) * (pw as usize) * 4;
            let has_lit = |buf: &[u8], mut xs: std::ops::Range<usize>| {
                xs.any(|x| {
                    let i = mid_row + x * 4;
                    buf[i] > 10 || buf[i + 1] > 10 || buf[i + 2] > 10
                })
            };
            assert!(has_lit(&live_rgba, 0..gx0), "3DS swapped={swapped}: live left pillarbox must show TopLid::N3ds");
            assert!(has_lit(&live_rgba, gx1..pw as usize), "3DS swapped={swapped}: live right pillarbox must show TopLid::N3ds");
            assert_eq!(
                &live_rgba[mid_row..mid_row + gx0 * 4],
                &preview_rgba[mid_row..mid_row + gx0 * 4],
                "3DS swapped={swapped}: Options › Picture left pillarbox must match live"
            );
            assert_eq!(
                &live_rgba[mid_row + gx1 * 4..mid_row + (pw as usize) * 4],
                &preview_rgba[mid_row + gx1 * 4..mid_row + (pw as usize) * 4],
                "3DS swapped={swapped}: Options › Picture right pillarbox must match live"
            );

            // Sample across the entire active screen including near left/right edges to confirm 4:3 crop strips black margins.
            for y in (space.game.y + 4..space.game.y + space.game.h - 4).step_by(9) {
                let row = y as usize * pw as usize * 4;
                for x in (gx0 + 4..gx1 - 4).step_by(9) {
                    assert_eq!(ds_colour(&live_rgba[row + x * 4..row + x * 4 + 4]), want_colour, "3DS swapped={swapped} live ({x},{y})");
                    assert_eq!(ds_colour(&preview_rgba[row + x * 4..row + x * 4 + 4]), want_colour, "3DS swapped={swapped} preview ({x},{y})");
                }
            }
        }
    }
}

#[test]
fn android_split_controls_cards_are_honest_for_nds_3ds_and_gba_ds() {
    use pocket_ui::controls::Mapping;
    let nds_mapped = Mapping::defaults_on("nds", false);
    let nds_unmapped = Mapping::defaults_on("nds", true);
    let n3ds = Mapping::defaults("3ds");
    let gba = Mapping::defaults("gba");

    for (sys, m, must_contain) in [
        ("nds", &nds_mapped, "Swap screens"),
        ("nds", &nds_unmapped, "Swap screens"),
        ("3ds", &n3ds, "Swap screens"),
        ("gba", &gba, "Swap screens"),
    ] {
        let state = play_cards::ControlsState {
            system: sys, game: "Game", mapping: m, core_names: &[], touch: false, split: true,
            pause_key: "BACK", ff_speed: Default::default(), hotkeys: Default::default(), rewind_on: false, hardcore: false, no_states: None,
        };
        let lines = play_cards::control_lines_for(&state);
        let joined = lines.join(" | ");
        assert!(joined.contains(must_contain), "{sys}: missing {must_contain} in {joined}");
        assert!(!joined.to_lowercase().contains("hold"), "{sys}: false hold promise in {joined}");
        assert!(!joined.contains("R3"), "{sys}: false R3 promise in {joined}");
        assert!(!joined.contains("next layout"), "{sys}: false next layout promise in {joined}");

        let mut px = vec![0u32; 1280 * 720];
        let mut c = Canvas::new(&mut px, 1280, 720);
        let mut text = Text::builtin().following_font();
        let (back, _) = play_cards::paint_controls_for(&mut c, &mut text, &state, 0);
        assert!(back.w > 0 && back.h > 0, "{sys}: Back button rendered");
        let lit = px.iter().filter(|&&p| p != 0).count();
        assert!(lit > 5000, "{sys}: painted controls card must render visible pixels ({lit})");
    }

    // Regular GBA (split=false) never mentions Swap screens.
    let regular_gba = play_cards::control_lines("gba", "Game", &[], false).join(" | ");
    assert!(!regular_gba.contains("Swap screens"), "regular GBA must not show split swap help: {regular_gba}");
}

#[test]
fn android_hotkeys_persist_per_console_and_per_game_and_restore_defaults() {
    use pocket_ui::android_hotkeys::{FfMode, FfTrigger, HotkeyConfig, RwTrigger};
    let dir = pocket_ui::testutil::TestDir::new("android-hotkeys-persist");
    let hg = std::path::Path::new("HeartGold.nds");
    let ss = std::path::Path::new("SoulSilver.nds");

    // 1. Fresh game starts with 100% backwards-compatible defaults.
    let mut s_hg = picture::Settings::load(&dir, "nds", hg, Default::default());
    assert_eq!(s_hg.hotkeys, HotkeyConfig::default());
    assert!(s_hg.for_game());

    // 2. Switch "Keep for" to console scope and save console-wide NDS hotkeys (R2 Hold + L3 Rewind).
    s_hg.change(picture::SHEET.len(), 1).unwrap();
    assert!(!s_hg.for_game(), "Keep for switched to This console");
    s_hg.set_ff_trigger(FfTrigger::R2).unwrap();
    s_hg.set_ff_mode(FfMode::Hold).unwrap();
    s_hg.set_rw_trigger(RwTrigger::L3).unwrap();
    assert_eq!(
        s_hg.hotkeys,
        HotkeyConfig { ff_trigger: FfTrigger::R2, ff_mode: FfMode::Hold, rw_trigger: RwTrigger::L3 }
    );

    // A second game on the same console inherits the console-wide hotkeys.
    let s_ss = picture::Settings::load(&dir, "nds", ss, Default::default());
    assert_eq!(s_ss.hotkeys, s_hg.hotkeys, "console-wide hotkeys inherit across games");

    // 3. Switch HeartGold back to per-game scope and customize independently (R3 Toggle + Select + L2).
    s_hg.change(picture::SHEET.len(), 1).unwrap();
    assert!(s_hg.for_game(), "Keep for switched to This game");
    s_hg.set_ff_trigger(FfTrigger::R3).unwrap();
    s_hg.set_ff_mode(FfMode::Toggle).unwrap();
    s_hg.set_rw_trigger(RwTrigger::SelectL2).unwrap();

    let reloaded_hg = picture::Settings::load(&dir, "nds", hg, Default::default());
    let reloaded_ss = picture::Settings::load(&dir, "nds", ss, Default::default());
    assert_eq!(
        reloaded_hg.hotkeys,
        HotkeyConfig { ff_trigger: FfTrigger::R3, ff_mode: FfMode::Toggle, rw_trigger: RwTrigger::SelectL2 }
    );
    assert_eq!(
        reloaded_ss.hotkeys,
        HotkeyConfig { ff_trigger: FfTrigger::R2, ff_mode: FfMode::Hold, rw_trigger: RwTrigger::L3 },
        "per-game override must not overwrite console settings"
    );

    // Linux GameSettings reads the exact same files with zero conflict.
    let linux = pocket_ui::options::GameSettings::load(&dir, "nds", hg);
    assert_eq!(linux.own(pocket_ui::android_hotkeys::FF_TRIGGER_KEY), Some("r3"));
    assert_eq!(linux.own(pocket_ui::android_hotkeys::FF_MODE_KEY), Some("toggle"));
    assert_eq!(linux.own(pocket_ui::android_hotkeys::RW_TRIGGER_KEY), Some("select_l2"));

    // 4. Restore defaults clears both scopes and restores Menu+R2 Toggle + Menu+L2.
    s_hg.restore_defaults().unwrap();
    assert_eq!(s_hg.hotkeys, HotkeyConfig::default());
    let after_reset = picture::Settings::load(&dir, "nds", hg, Default::default());
    assert_eq!(after_reset.hotkeys, HotkeyConfig::default());
}

#[test]
fn per_game_single_hotkey_override_does_not_freeze_console_hotkeys() {
    use pocket_ui::android_hotkeys::{FfMode, FfTrigger, HotkeyConfig, RwTrigger};
    let dir = pocket_ui::testutil::TestDir::new("android-hotkeys-per-key");
    let hg = std::path::Path::new("HeartGold.nds");
    let ss = std::path::Path::new("SoulSilver.nds");

    // 1. Set console-wide NDS hotkeys: R2 + Hold + L3.
    let mut s_console = picture::Settings::load(&dir, "nds", ss, Default::default());
    s_console.change(picture::SHEET.len(), 1).unwrap();
    assert!(!s_console.for_game());
    s_console.set_ff_trigger(FfTrigger::R2).unwrap();
    s_console.set_ff_mode(FfMode::Hold).unwrap();
    s_console.set_rw_trigger(RwTrigger::L3).unwrap();

    // 2. For HeartGold, switch to This game and override ONLY android_ff_key -> R3.
    let mut s_hg = picture::Settings::load(&dir, "nds", hg, Default::default());
    s_hg.change(picture::SHEET.len(), 1).unwrap();
    assert!(s_hg.for_game());
    s_hg.set_ff_trigger(FfTrigger::R3).unwrap();
    assert_eq!(
        s_hg.hotkeys,
        HotkeyConfig { ff_trigger: FfTrigger::R3, ff_mode: FfMode::Hold, rw_trigger: RwTrigger::L3 }
    );

    // HeartGold's game file must ONLY persist android_ff_key (not snapshot android_ff_mode or android_rw_key).
    let files = pocket_ui::game_settings::Files::new(&dir, "nds", hg);
    let game_map: std::collections::BTreeMap<String, String> =
        pocket_ui::fsutil::read_json_or_backup(&files.game_file()).unwrap();
    assert_eq!(game_map.get(pocket_ui::android_hotkeys::FF_TRIGGER_KEY).map(String::as_str), Some("r3"));
    assert!(!game_map.contains_key(pocket_ui::android_hotkeys::FF_MODE_KEY), "must not freeze console ff_mode: {game_map:?}");
    assert!(!game_map.contains_key(pocket_ui::android_hotkeys::RW_TRIGGER_KEY), "must not freeze console rw_key: {game_map:?}");

    // 3. Now change console-wide NDS android_ff_mode -> Toggle and android_rw_key -> Select + L2.
    let mut s_ss = picture::Settings::load(&dir, "nds", ss, Default::default());
    assert!(!s_ss.for_game());
    s_ss.set_ff_mode(FfMode::Toggle).unwrap();
    s_ss.set_rw_trigger(RwTrigger::SelectL2).unwrap();

    // 4. Reload HeartGold: keeps its own android_ff_key=R3 AND inherits updated console ff_mode & rw_key!
    let reloaded_hg = picture::Settings::load(&dir, "nds", hg, Default::default());
    assert_eq!(
        reloaded_hg.hotkeys,
        HotkeyConfig { ff_trigger: FfTrigger::R3, ff_mode: FfMode::Toggle, rw_trigger: RwTrigger::SelectL2 },
        "console changes to ff_mode and rw_key must still reach a game that only overrode ff_key"
    );
    let linux_hg = pocket_ui::options::GameSettings::load(&dir, "nds", hg);
    assert_eq!(linux_hg.own(pocket_ui::android_hotkeys::FF_TRIGGER_KEY), Some("r3"));
    assert_eq!(linux_hg.own(pocket_ui::android_hotkeys::FF_MODE_KEY), Some("toggle"));
    assert_eq!(linux_hg.own(pocket_ui::android_hotkeys::RW_TRIGGER_KEY), Some("select_l2"));
}

#[test]
fn android_controls_card_reflects_configured_hotkeys_mode_and_conflicts() {
    use pocket_ui::android_hotkeys::{FfMode, FfTrigger, HotkeyConfig, RwTrigger};
    let _lock = CARD_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    type_scale::set_system_scale(1.0);
    type_scale::set(TextSize::Normal);

    let nds = pocket_ui::controls::Mapping::defaults("nds");
    let paint_and_read = |state: &play_cards::ControlsState<'_>| -> (Vec<String>, Vec<String>) {
        let mut text = Text::builtin();
        let mut p = vec![0; 1280 * 720];
        let (_, drawn) = pocket_ui::text::boxes::capture_drawn(|| {
            play_cards::paint_controls_for(&mut Canvas::new(&mut p, 1280, 720), &mut text, state, 0)
        });
        (drawn.into_iter().map(|(_, _, s)| s).collect(), play_cards::control_lines_for(state))
    };

    for lang in [pocket_ui::i18n::Lang::En, pocket_ui::i18n::Lang::De] {
        let _lang = pocket_ui::i18n::for_this_thread(lang);
        let ff_word = if lang == pocket_ui::i18n::Lang::De { "Vorspulen" } else { "Fast-forward" };
        let rw_word = if lang == pocket_ui::i18n::Lang::De { "Zurückspulen" } else { "Rewind" };

        // 1. Single R2 (Toggle) + Single L3 Rewind: no stale BACK + R2 / BACK + L2 strings.
        let single_toggle = play_cards::ControlsState {
            split: false,
            system: "nds",
            game: "HeartGold",
            mapping: &nds,
            core_names: &[],
            touch: false,
            pause_key: "BACK",
            ff_speed: pocket_ui::play_speed::FastForward::Times(4),
            hotkeys: HotkeyConfig { ff_trigger: FfTrigger::R2, ff_mode: FfMode::Toggle, rw_trigger: RwTrigger::L3 },
            rewind_on: true,
            hardcore: false,
            no_states: None,
        };
        let (p, s) = paint_and_read(&single_toggle);
        let (pj, sj) = (p.join(" | "), s.join(" | "));
        let want_rw = if lang == pocket_ui::i18n::Lang::De { "L3 halten" } else { "Hold L3" };
        assert!(!pj.contains("BACK + R2") && !sj.contains("BACK + R2"), "{lang:?} stale BACK + R2: p={pj} s={sj}");
        assert!(!pj.contains("BACK + L2") && !sj.contains("BACK + L2"), "{lang:?} stale BACK + L2: p={pj} s={sj}");
        assert!(sj.contains(&format!("R2: {ff_word} (4x)")), "{lang:?} TalkBack missing R2 Toggle: {sj}");
        assert!(pj.contains("R2") && pj.contains(&format!("{ff_word} (4x)")), "{lang:?} graphic missing R2 Toggle: {pj}");
        assert!(sj.contains(&format!("{want_rw}: {rw_word}")), "{lang:?} TalkBack missing {want_rw}: {sj}");
        assert!(pj.contains(want_rw) && pj.contains(rw_word), "{lang:?} graphic missing {want_rw}: {pj}");

        // 2. Hold mode on R2 + Select + L2 Rewind: both show Hold wording cleanly in En and De.
        let hold_cfg = play_cards::ControlsState {
            hotkeys: HotkeyConfig { ff_trigger: FfTrigger::R2, ff_mode: FfMode::Hold, rw_trigger: RwTrigger::SelectL2 },
            ..single_toggle.clone()
        };
        let (p, s) = paint_and_read(&hold_cfg);
        let (pj, sj) = (p.join(" | "), s.join(" | "));
        let want_ff_key = if lang == pocket_ui::i18n::Lang::De { "R2 halten" } else { "Hold R2" };
        let want_rw_key = if lang == pocket_ui::i18n::Lang::De { "Select + L2 halten" } else { "Hold Select + L2" };
        assert!(sj.contains(&format!("{want_ff_key}: {ff_word} (4x)")), "{lang:?} TalkBack missing Hold R2: {sj}");
        assert!(pj.contains(want_ff_key), "{lang:?} graphic missing Hold R2: {pj}");
        assert!(sj.contains(&format!("{want_rw_key}: {rw_word}")), "{lang:?} TalkBack missing Hold Select + L2: {sj}");
        assert!(pj.contains(want_rw_key), "{lang:?} graphic missing Hold Select + L2: {pj}");

        // 3. Off hides both shortcuts completely.
        let off_cfg = play_cards::ControlsState {
            hotkeys: HotkeyConfig { ff_trigger: FfTrigger::Off, ff_mode: FfMode::Toggle, rw_trigger: RwTrigger::Off },
            ..single_toggle.clone()
        };
        let (p, s) = paint_and_read(&off_cfg);
        let (pj, sj) = (p.join(" | "), s.join(" | "));
        assert!(!pj.contains(ff_word) && !sj.contains(ff_word), "{lang:?} Off must hide FF: p={pj} s={sj}");
        assert!(!pj.contains(rw_word) && !sj.contains(rw_word), "{lang:?} Off must hide Rewind: p={pj} s={sj}");

        // 4. Conflict (FF = L3, Rewind = L3): shows only Fast-forward on L3, never contradictory Rewind on L3.
        let conflict_cfg = play_cards::ControlsState {
            hotkeys: HotkeyConfig { ff_trigger: FfTrigger::L3, ff_mode: FfMode::Hold, rw_trigger: RwTrigger::L3 },
            ..single_toggle.clone()
        };
        let (p, s) = paint_and_read(&conflict_cfg);
        let (pj, sj) = (p.join(" | "), s.join(" | "));
        let want_l3 = if lang == pocket_ui::i18n::Lang::De { "L3 halten" } else { "Hold L3" };
        assert!(sj.contains(&format!("{want_l3}: {ff_word} (4x)")), "{lang:?} conflict FF missing: {sj}");
        assert!(!sj.contains(rw_word) && !pj.contains(rw_word), "{lang:?} conflict must suppress shadowed Rewind: p={pj} s={sj}");
    }

    // 5. Widest configured shortcuts (Hold Select + R2 & Hold Select + L2) fit every target screen, style and text size.
    let widest = play_cards::ControlsState {
        split: false,
        system: "gba",
        game: "",
        mapping: &nds,
        core_names: &[],
        touch: false,
        pause_key: "BACK",
        ff_speed: pocket_ui::play_speed::FastForward::Times(4),
        hotkeys: HotkeyConfig { ff_trigger: FfTrigger::SelectR2, ff_mode: FfMode::Hold, rw_trigger: RwTrigger::SelectL2 },
        rewind_on: true,
        hardcore: false,
        no_states: None,
    };
    let sizes = [(640u32, 480u32), (720, 720), (960, 720), (1024, 768), (1280, 720), (1920, 1080), (2560, 1600)];
    let styles = [
        ("barlow", pocket_ui::font_style::FontStyle::Barlow, pocket_ui::font_style::RetroLetters::Departure),
        ("retro-departure", pocket_ui::font_style::FontStyle::Retro, pocket_ui::font_style::RetroLetters::Departure),
        ("retro-pixelify", pocket_ui::font_style::FontStyle::Retro, pocket_ui::font_style::RetroLetters::Pixelify),
    ];
    let mut faults = Vec::new();
    for (style_name, style, letters) in styles {
        let _style = pocket_ui::font_style::for_this_thread(style, letters);
        for text_size in [TextSize::Normal, TextSize::Large] {
            type_scale::set(text_size);
            let mut text = Text::builtin().following_font();
            for (w, h) in sizes {
                let mut p = vec![0; (w * h) as usize];
                let (_, drawn) = pocket_ui::text::boxes::capture_drawn(|| {
                    play_cards::paint_controls_for(&mut Canvas::new(&mut p, w, h), &mut text, &widest, 0)
                });
                for (r, _, s) in &drawn {
                    if r.0 < 0 || r.1 < 0 || r.2 > w as i32 || r.3 > h as i32 {
                        faults.push(format!("{style_name} {text_size:?} {w}x{h}: {s:?} clipped at ({},{})..({},{})", r.0, r.1, r.2, r.3));
                    }
                }
            }
        }
    }
    type_scale::set(TextSize::Normal);
    assert!(faults.is_empty(), "widest hotkeys clipped:\n{}", faults.join("\n"));
}

/// A tap is a press and a release on the same row: a finger set down elsewhere and slid onto a row does nothing there
/// (Restart game and Restore defaults would take it as their second A).
#[test]
fn a_tap_counts_only_when_it_ends_on_the_row_it_began_on() {
    use pocket_ui::touch::Area;
    let rows = [(Area::new(0, 0, 100, 20), 0), (Area::new(0, 20, 100, 20), 1)];
    assert_eq!(painted_touch::tapped(&rows, (10.0, 30.0), (60.0, 35.0)), Some(1), "moved within the row");
    assert_eq!(painted_touch::tapped(&rows, (10.0, 10.0), (10.0, 30.0)), None, "set down on another row");
    assert_eq!(painted_touch::tapped(&rows, (10.0, 50.0), (10.0, 30.0)), None, "set down beside the rows");
}
