//! The player's touch pad over a game (`android/player/src/player.rs`, `player_graphics.rs`): a press uploads only the rows
//! of the controls it changed, never the whole overlay.

fn code(src: &str) -> String {
    src.lines().filter(|l| !l.trim_start().starts_with("//")).collect::<Vec<_>>().join("\n")
}

/// The touch pad's overlay is a texture the size of the window (800x1872 on a 720x1600 phone). A press or a new D-pad
/// direction repainted it and uploaded all of it, on every change: in the emulator 5-13 ms more at p99 while walking with
/// the D-pad, on a weak phone a missed refresh and a frame of sound. Now only the rows of the controls that changed go up.
#[test]
fn a_touch_press_uploads_only_the_rows_of_the_controls_it_changed() {
    let player = code(include_str!("../android/player/src/player.rs"));
    let graphics = code(include_str!("../android/player/src/player_graphics.rs"));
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
    // A repaint that moved the pad (the game changed its picture's size) uploads it all.
    assert!(player.contains("Some((y0, y1)) if !self.paused && same_layout => player_graphics::Upload::Rows(y0, y1),"));
}
