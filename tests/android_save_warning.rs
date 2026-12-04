//! Both hosts must check asynchronous writes and report autosave failures after returning to the shelf.
#[test]
fn android_connects_each_save_warning_surface() {
    let player = include_str!("../android/src/player.rs");
    let shell = include_str!("../android/src/lib.rs");
    let handheld = include_str!("../android/handheld/app_android.rs");
    assert!(player.contains("self.note_save_trouble(self.core.save_trouble())"), "background flush result must be checked");
    assert!(player.contains("save_trouble::report_moment("), "autosave failures must be published");
    assert!(player.contains("trouble.line()"), "the warning must be painted over the game");
    assert!(shell.contains("save_trouble::take_moment("), "the mobile shelf must consume the failure");
    assert!(handheld.contains("save_trouble::take_moment("), "the handheld shelf must consume the failure");
}

/// Every host-side battery flush must consume its result, including future exit/sleep paths.
#[test]
fn every_player_flush_checks_whether_the_save_reached_storage() {
    for (host, source) in [
        ("Linux", include_str!("../src/bin/pocket_core.rs")),
        ("Android", include_str!("../android/src/player.rs")),
    ] {
        for (at, _) in source.match_indices("self.core.write_sram") {
            let after = &source[at.saturating_sub(300)..source.len().min(at + 900)];
            assert!(after.contains("note_save_trouble("), "{} flush silently ignores failures: {}", host, after.lines().next().unwrap());
        }
    }
}

/// Neon review 03.12.2026, 2c: Android may end a process in the background without another call. Every way into the
/// background or out of a game first waits for the card writer (`fsutil::write_json_soon` → `settle`), so core options,
/// recents and play time are not lost with a process killed after `onPause`.
#[test]
fn every_android_way_into_the_background_settles_the_card_writer() {
    let player = include_str!("../android/src/player.rs");
    let shell = include_str!("../android/src/lib.rs");
    let handheld = include_str!("../android/handheld/app_android.rs");
    let body = |source: &str, start: &str| -> String {
        let at = source.find(start).unwrap_or_else(|| panic!("{start} is gone"));
        let rest = &source[at..];
        // Up to the next top-level item or method.
        let end = rest[1..].find("\n    pub(crate) fn ").into_iter().chain(rest[1..].find("\n    fn ")).chain(rest[1..].find("\n#[no_mangle]")).min().unwrap_or(rest.len() - 1);
        rest[..end + 1].to_string()
    };
    for (what, source, start) in [
        ("player suspend", player, "fn Java_xyz_pocketui_app_PlayerActivity_nativeSuspend"),
        ("Handheld view into the background", handheld, "pub(crate) fn android_suspended"),
        ("Mobile view into the background", shell, "fn suspended(&mut self"),
    ] {
        assert!(body(source, start).contains("fsutil::settle()"), "{what} must wait for the card writer");
    }
    // A game's end: the player drops and settles before the launcher's note.
    let end = player.find("if let Some(player) = slot.take()").expect("the game's end");
    assert!(player[end..end + 400].contains("fsutil::settle()"), "the game's end must wait for the card writer");
}
