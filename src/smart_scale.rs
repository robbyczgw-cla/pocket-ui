//! The Screen scaling a 2D console starts with on this screen, when neither the game, the console nor Settings has a
//! choice: Integer where whole-number steps already give a big picture, Aspect where they would leave much of the screen
//! black (a GBA game at 2x is 480x320 on a 640x480 screen; as large as fits it is 640x427).
//!
//! The test compares Integer with Aspect, not with the screen: a GBA game at 3x on a 720x720 screen covers two thirds of it,
//! but nothing in the game's shape could be bigger, so it stays Integer. Where Integer is less than [`ENOUGH`] of the Aspect
//! picture's height, the console starts at Aspect with Crisp sharpness (flat pixels, one blended pixel where uneven columns
//! and rows meet, so nothing shimmers when the picture scrolls; the Look still reads Clean).
//!
//! A Screen frame in use keeps Integer: a frame needs the border Integer leaves (`options::GameSettings::index`).
//! The frame sizes and shapes are what our cores give at their default options (`frame`): measured (docs/HOST.md "How it
//! works") or read from the core's own geometry code. A game that draws another size, or turns upright (some WonderSwan
//! games), is still placed by `dest_rect` each frame; only the starting choice comes from here. Consoles whose core's
//! shape isn't known for sure (PC Engine, the Ataris, 32X, Neo Geo, arcade boards) keep Integer.

use crate::video_basics::{dest_rect, Scaling};

/// The share of the Aspect picture's height Integer has to reach to be the start value. The one threshold for "big
/// enough at whole-number steps": frames that place the picture in their own window use it too.
pub const ENOUGH: f32 = 0.85;

/// Screen frame values that place the picture in their own window (sized by [`ENOUGH`] there), so Screen scaling's
/// start value is not held at Integer for them.
pub const WINDOW_FRAMES: &[&str] = &["console", "picture-first"];

/// A Screen frame value that keeps Screen scaling at Integer: every frame but none and the window frames, since those
/// frames are drawn in the border Integer leaves.
pub fn frame_keeps_integer(frame: &str) -> bool {
    frame != "none" && !WINDOW_FRAMES.contains(&frame)
}

/// A console's usual frame (width, height) and the shape its core reports (width / height of the picture on screen).
pub fn frame(system: &str) -> Option<(u32, u32, f32)> {
    Some(match system {
        "gb" | "gbc" | "gbh" | "gbch" | "gamegear" | "ggh" => (160, 144, 160.0 / 144.0),
        "gba" | "gbah" | "gbav" => (240, 160, 1.5),
        "ngp" | "ngpc" => (160, 152, 160.0 / 152.0),
        "wonderswan" | "wonderswancolor" => (224, 144, 224.0 / 144.0),
        "atarilynx" => (160, 102, 160.0 / 102.0),
        "pokemini" => (96, 64, 1.5),
        "virtualboy" => (384, 224, 384.0 / 224.0),
        // Nestopia: the overscan cropped to 224 lines, 8:7 pixels (1170x896 at 4x on the Mini V2, docs/HOST.md).
        "nes" | "famicom" | "nesh" | "fds" => (256, 224, 256.0 * 8.0 / 7.0 / 224.0),
        // Snes9x: 4:3 (1195x896 at 4x on the Mini V2).
        "snes" | "sfc" | "snesh" => (256, 224, 4.0 / 3.0),
        // Genesis Plus GX at its Auto aspect: NTSC pixels, 320 wide (H40) at 224 lines, about 1.306.
        "megadrive" | "megadrive-japan" | "genesis" | "genh" | "megadriveh" => (320, 224, 1.306),
        // Gearsystem at its 1:1 pixels.
        "mastersystem" | "sg-1000" => (256, 192, 256.0 / 192.0),
        "pico-8" => (128, 128, 1.0),
        "tic-80" => (240, 136, 240.0 / 136.0),
        _ => return None,
    })
}

/// How tall the Integer picture of `system` is on a `screen`, as a share of the Aspect picture (1.0: Integer is as large
/// as anything in the game's shape). None for a console without a known frame.
pub fn integer_share(system: &str, (w, h): (u32, u32)) -> Option<f32> {
    let (fw, fh, aspect) = frame(system)?;
    let integer = dest_rect(Scaling::Native, w, h, fw, fh, aspect);
    let fit = dest_rect(Scaling::Aspect, w, h, fw, fh, aspect);
    Some(integer.h as f32 / fit.h.max(1) as f32)
}

/// Aspect gives `system` a clearly bigger picture than Integer on `screen`.
pub fn prefers_aspect(system: &str, screen: (u32, u32)) -> bool {
    integer_share(system, screen).is_some_and(|s| s < ENOUGH)
}

/// The start value of `key` ("scaling", "sharpness") for `system` on `screen`; None where the row's own default holds.
/// `framed`: a Screen frame is in use.
pub fn starting_on(system: &str, key: &str, screen: (u32, u32), framed: bool) -> Option<&'static str> {
    if framed || !prefers_aspect(system, screen) {
        return None;
    }
    match key {
        "scaling" => Some("aspect"),
        "sharpness" => Some("crisp"),
        _ => None,
    }
}

/// [`starting_on`] for this handheld's screen. Android's player keeps its own start values (its Picture store and
/// placement), so there nothing changes. Built with the handheld modules (`options` is one of them); Android's player
/// alone has no `device::current`.
#[cfg(any(target_os = "linux", target_os = "emscripten", all(target_os = "android", feature = "handheld")))]
pub fn starting(system: &str, key: &str, framed: bool) -> Option<&'static str> {
    if !matches!(key, "scaling" | "sharpness") || crate::device::android_profile() {
        return None;
    }
    starting_on(system, key, crate::device::current().screen(), framed)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The screens of the handhelds and outputs we know: RG35XX/RG40XX family, RG34XX, RG Rotate and CubeXX, the Brick and
    /// RG DS, 720p, the Mini V2, the Mini V1, 1080p (Pocket 5, Flip 2, RG556, a TV).
    const SCREENS: [(u32, u32); 8] = [(640, 480), (720, 480), (720, 720), (1024, 768), (1280, 720), (1240, 1080), (1280, 960), (1920, 1080)];
    const SYSTEMS: [&str; 14] = ["gb", "gba", "gamegear", "ngp", "wonderswan", "atarilynx", "pokemini", "virtualboy", "nes", "snes", "megadrive", "mastersystem", "pico-8", "tic-80"];

    fn start(system: &str, screen: (u32, u32)) -> Scaling {
        Scaling::parse(starting_on(system, "scaling", screen, false).unwrap_or("native"))
    }

    /// What a player notices: on every known screen, every console starts with a picture at least [`ENOUGH`] of the largest
    /// that fits in its shape, never smaller than Integer would give, and never cut or stretched.
    #[test]
    fn every_console_starts_with_a_big_unstretched_picture_on_every_screen() {
        for system in SYSTEMS {
            let (fw, fh, aspect) = frame(system).unwrap();
            for (w, h) in SCREENS {
                let r = dest_rect(start(system, (w, h)), w, h, fw, fh, aspect);
                let fit = dest_rect(Scaling::Aspect, w, h, fw, fh, aspect);
                let integer = dest_rect(Scaling::Native, w, h, fw, fh, aspect);
                assert!(r.h as f32 >= ENOUGH * fit.h as f32, "{system} on {w}x{h}: {}x{} of {}x{}", r.w, r.h, fit.w, fit.h);
                assert!(r.h >= integer.h && r.w <= w && r.h <= h, "{system} on {w}x{h}");
                let shape = r.w as f32 / r.h as f32;
                assert!((shape - aspect).abs() / aspect < 0.01, "{system} on {w}x{h}: shape {shape} for {aspect}");
            }
        }
    }

    /// kubrick89's RG40XX V (640x480): GBA used half the screen at 2x (480x320). It starts as large as fits, crisp.
    #[test]
    fn gba_on_a_640x480_screen_starts_at_aspect_and_crisp() {
        assert_eq!(start("gba", (640, 480)), Scaling::Aspect);
        assert_eq!(dest_rect(Scaling::Aspect, 640, 480, 240, 160, 1.5), crate::video_basics::Rect { x: 0, y: 26, w: 640, h: 427 });
        assert_eq!(starting_on("gba", "sharpness", (640, 480), false), Some("crisp"));
        for sys in ["gb", "gbc", "nes", "snes", "megadrive", "atarilynx", "ngp"] {
            assert_eq!(start(sys, (640, 480)), Scaling::Native, "{sys} fills 640x480 well at Integer");
            assert_eq!(starting_on(sys, "sharpness", (640, 480), false), None, "{sys}");
        }
    }

    /// Where Integer is already the largest picture (GBA 3x on 720x720 and 720x480, NES 4x on 1280x960), it stays.
    #[test]
    fn integer_stays_where_it_is_already_the_largest_picture() {
        for (sys, screen) in [("gba", (720, 720)), ("gba", (720, 480)), ("nes", (1280, 960)), ("gb", (1280, 720)), ("gba", (1240, 1080)), ("gba", (1024, 768))] {
            assert_eq!(start(sys, screen), Scaling::Native, "{sys} on {screen:?}");
        }
    }

    /// The Mini V2 (1240x1080): the Master System at 4x is 768 of the 930 lines that fit (83 %); NES, SNES and Mega Drive
    /// are 4x at 896 lines (94-96 %) and stay, as the Game Boys do.
    #[test]
    fn on_the_mini_v2_only_the_master_system_starts_at_aspect() {
        let mini = crate::device::from_override("miniv2").screen();
        assert_eq!(mini, (1240, 1080));
        for sys in ["mastersystem", "sg-1000"] {
            assert_eq!(start(sys, mini), Scaling::Aspect, "{sys}");
        }
        for sys in ["gb", "gba", "nes", "famicom", "snes", "megadrive", "wonderswan", "gamegear"] {
            assert_eq!(start(sys, mini), Scaling::Native, "{sys}");
        }
        // The NES as measured: 4x, 1170x896.
        let (w, h, a) = frame("nes").unwrap();
        let r = dest_rect(Scaling::Native, 1240, 1080, w, h, a);
        assert_eq!((r.w, r.h), (1170, 896));
    }

    /// The square 720x720 screen (RG Rotate, CubeXX): the TV consoles at 2x leave a fifth of the height (81-83 %).
    #[test]
    fn on_a_square_screen_the_tv_consoles_start_at_aspect_and_the_gba_stays() {
        for sys in ["nes", "snes", "megadrive", "mastersystem", "virtualboy"] {
            assert_eq!(start(sys, (720, 720)), Scaling::Aspect, "{sys}");
        }
        for sys in ["gba", "gb", "gamegear", "wonderswan", "pico-8"] {
            assert_eq!(start(sys, (720, 720)), Scaling::Native, "{sys}");
        }
    }

    /// A Screen frame keeps Integer and its sharpness: the frame needs the border. The frames that place the picture
    /// in their own window don't.
    #[test]
    fn a_frame_in_use_keeps_integer() {
        assert!(frame_keeps_integer("auto") && frame_keeps_integer("crt") && frame_keeps_integer("brick"));
        assert!(!frame_keeps_integer("none") && !frame_keeps_integer("console") && !frame_keeps_integer("picture-first"));
        assert_eq!(starting_on("gba", "scaling", (640, 480), true), None);
        assert_eq!(starting_on("gba", "sharpness", (640, 480), true), None);
    }

    /// Consoles without a known frame (arcade, 3D, computers) are left to `console_default` and the row's default.
    #[test]
    fn unknown_frames_are_left_alone() {
        for sys in ["arcade", "fbn", "cps2", "neogeo", "pcengine", "atari2600", "sega32x", "psx", "n64", "nds", "pc", "scummvm", ""] {
            assert_eq!(starting_on(sys, "scaling", (640, 480), false), None, "{sys}");
        }
        assert_eq!(starting_on("gba", "effect", (640, 480), false), None, "only scaling and sharpness");
    }
}
