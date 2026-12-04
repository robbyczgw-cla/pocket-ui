//! The Mobile view (android/src/lib.rs) draws through the same window path as the Handheld view (`native_surface`):
//! a canvas kept between frames, one vector pass into the window. Until 0.8.2 it went through softbuffer (a zeroed
//! whole-frame Vec and a byte-wise colour swap per frame) and ran its 1:1 page through the scaler's two-pass filter: about
//! 18-24 ms of CPU per frame in the Air emulator at 720x1600, ~30 pictures a second while scrolling, against 4.5-7 ms in
//! the Handheld view, and a Galaxy A06 user found its menus choppy (Discord 02.12.2026).

const MOBILE: &str = include_str!("../android/src/lib.rs");

fn code(src: &str) -> String {
    src.lines().filter(|l| !l.trim_start().starts_with("//")).collect::<Vec<_>>().join("\n")
}

#[test]
fn the_mobile_view_draws_through_the_native_surface_not_softbuffer() {
    let code = code(MOBILE);
    assert!(!code.contains("softbuffer::"), "the Mobile view uses no softbuffer surface");
    assert!(!code.contains("buffer_mut()"), "no zeroed frame per paint");
    assert!(code.contains("pocket_ui::native_surface::NativeSurface::new("), "its window is a NativeSurface");
    assert!(code.contains("pocket_ui::rgbx::place("), "frames go in through one placement pass");
}

#[test]
fn a_page_at_the_screen_s_own_pixels_skips_the_scaler() {
    let code = code(MOBILE);
    let at = code.find("self.scaler.downscale(").expect("the scaler is still there for the zoomed game card");
    let before = &code[..at];
    assert!(before[before.len().saturating_sub(200)..].contains("if (lw, lh) != (w, h) {"), "the scaler runs only when the sizes differ");
    assert!(code.contains("let rows = if (lw, self.viewport.lh) == (w, h) { &self.pixels } else { &self.scaled };"), "the 1:1 page is placed as it is");
}

/// The touch pad's overlay is a texture the size of the window (800x1872 on a 720x1600 phone). A press or a new D-pad
/// direction repainted it and uploaded all of it, on every change: in the emulator 5-13 ms more at p99 while walking with
/// the D-pad, on a weak phone a missed refresh and a frame of sound. Now only the rows of the controls that changed go up.
#[test]
fn a_touch_press_uploads_only_the_rows_of_the_controls_it_changed() {
    let player = code(include_str!("../android/src/player.rs"));
    let graphics = code(include_str!("../android/src/player_graphics.rs"));
    // Presses and releases mark a band instead of throwing the whole overlay away.
    let touch = &player[player.find("fn touch(&mut self").unwrap()..];
    let touch = &touch[..touch.find("\n    fn ").unwrap()];
    assert!(touch.contains("self.pad_changed(bits ^ before);") && touch.contains("self.pad_changed(bits);"), "press and release mark a band");
    assert!(!touch.contains("self.overlay_size = None;\n            }\n        }\n        !self.paused"), "a press no longer drops the whole overlay");
    // The band covers the changed buttons and the D-pad's circle, with their glow.
    let changed = &player[player.find("fn pad_changed(").unwrap()..];
    assert!(changed.contains("pocket_ui::damage::band(") && changed.contains("r * 1.5") && changed.contains("PAD_GLOW"));
    // Paint uploads just those rows; anything else (a note, the FPS line, a resize) still uploads it all.
    assert!(player.contains("player_graphics::Upload::Rows(y0, y1)"));
    assert!(graphics.contains("gl.tex_sub_image_2d(glow::TEXTURE_2D, 0, 0, y0, size.0, y1 - y0"));
    assert!(graphics.contains("_ => Self::upload(gl, pixels, size, &mut self.size),"));
    // A repaint that moved the pad (the game changed its picture's size) uploads it all (Sol).
    assert!(player.contains("Some((y0, y1)) if !self.paused && same_layout => player_graphics::Upload::Rows(y0, y1),"));
}

/// At 1:1 the page lives in the canvas itself: the start's and the way back's scenes take that, never the scaled copy
/// left over from another page (Sol 02.12.2026: an empty or stale backdrop made the start panic or show the wrong page).
#[test]
fn the_start_and_the_way_back_take_the_page_as_shown() {
    let code = code(MOBILE);
    assert!(code.contains("let backdrop = self.take_page();"));
    assert!(code.contains("pixels: self.page().to_vec(),"));
    assert!(!code.contains("std::mem::take(&mut self.scaled);\n        let mut launch"), "no raw scaled copy as backdrop");
}
