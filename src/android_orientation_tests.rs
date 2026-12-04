//! Which way up the Android app asks for: one rule, `android/java/xyz/pocketui/app/Orientation.java`. With a controller
//! the picture stays the long way round; a square panel (the Anbernic RG Rotate's 720x720) has no long way round, and
//! Android's landscape on it was a quarter turn against the pad (24.11.2026), so there the app follows the system's turn.
//! The rule's own cases are a JVM test (`scripts/android/test/OrientationTest.java`); this test keeps every caller on it.

use std::path::Path;

fn java(name: &str) -> String {
    std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("android/java/xyz/pocketui/app").join(name)).unwrap_or_else(|e| panic!("{name}: {e}"))
}

#[test]
fn android_square_panels_follow_the_system_turn_through_one_rule() {
    let rule = java("Orientation.java");
    assert!(rule.contains("if (square) return UNSPECIFIED;"), "a square panel asks for nothing of its own");
    assert!(rule.contains("hi * 100L <= lo * 105L"), "square = within 5 %");
    assert!(rule.contains("getRealSize"), "square is the panel's own size, not the window's");
    for name in ["PocketActivity.java", "PlayerActivity.java"] {
        let text = java(name);
        assert!(text.contains("Orientation.wanted(") && text.contains("Orientation.squareDisplay(this)"), "{name} asks Orientation");
        // Nobody picks landscape by itself any more: the only SCREEN_ORIENTATION left is the starting value.
        let picks = text.matches("SCREEN_ORIENTATION_SENSOR_LANDSCAPE").count() + text.matches("SCREEN_ORIENTATION_SENSOR_PORTRAIT").count();
        assert_eq!(picks, 0, "{name} decides the orientation itself instead of Orientation");
    }
    for name in ["AppDrawer.java", "HandheldActivity.java", "Views.java"] {
        assert!(!java(name).contains("setRequestedOrientation"), "{name} turns the screen beside the rule");
    }
}

/// The landscape hold for another emulator app (02.12.2026: NetherSX2 came up turned on the RG556) asks through the same
/// rule as the shelf, and only while a game we started is in front: PadWatch updates it on every window change, drops it
/// when our own activity comes back and when the service is unbound.
#[test]
fn the_emulator_landscape_hold_follows_the_one_rule_and_only_our_game() {
    let hold = java("OrientationHold.java");
    assert!(hold.contains("Orientation.wanted(controller, false, false, square)"), "the hold asks Orientation");
    assert!(hold.contains("if (!armed) return Orientation.UNSPECIFIED;"), "nothing held outside our game");
    assert!(hold.contains("FLAG_NOT_TOUCHABLE") && hold.contains("FLAG_NOT_FOCUSABLE"), "the window never takes a touch or a key");
    let watch = java("PadWatch.java");
    assert!(watch.contains("app.equals(Extras.playing(this)) && EmulatorKeys.watched(app) && OrientationHold.holds(app)"), "PadWatch holds while our game's app is in front, for the held apps");
    // RG556, 03.12.2026: the Control Center's overlay window came "in front" right after NetherSX2 started and the hold went.
    assert!(watch.contains("if (activity) activityFront = pkg;") && watch.contains("boolean activity = isActivity(pkg, cls);") && watch.contains("getActivityInfo("), "only an activity's window moves the hold's app");
    // The same for the pause menu (03.12.2026): the overlay left it unarmed. FrontApp's rule runs in ExtrasKeysTest.
    assert!(watch.contains("frontApp.window(pkg, activity, gate)") && watch.contains("return frontApp.armed("), "only an activity's window moves the pause menu's app");
    assert!(watch.contains("if (hold != null) hold.update(false);"), "our shelf in front drops the hold");
    assert!(watch.contains("public boolean onUnbind") && watch.contains("hold.close();"), "the service ending drops the hold");
    assert!(hold.contains("isKeyguardLocked()") && hold.contains("ACTION_SCREEN_OFF"), "never over the lock screen");
}
