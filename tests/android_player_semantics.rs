//! Android's player tells accessibility services what is on screen (`Player::semantic_nodes`, published through
//! `PlayerActivity.publishSemantics` to `SemanticView`). Up to 0.8.2 it gathered that tree and turned it into JSON at every
//! frame of every game, 60 times a second, on the emulation's GL thread, also when nothing listened (an Android analysis
//! 02.12.2026). Now only while Android has a service listening (TalkBack, Switch Access, a UI test's UiAutomation).

fn frame_body() -> &'static str {
    let player = include_str!("../android/player/src/player.rs");
    let at = player.find("pub extern \"system\" fn Java_xyz_pocketui_app_PlayerActivity_nativeFrame(").expect("nativeFrame");
    let body = &player[at..];
    &body[..body.find("\n}\n").expect("its end")]
}

#[test]
fn the_player_gathers_the_accessibility_tree_only_while_a_service_listens() {
    let frame = frame_body();
    let gathered = frame.find("p.semantic_nodes()").expect("the tree is still gathered for a service");
    let listening = frame.find("let listening = ACCESSIBILITY.load(").expect("the frame asks whether a service listens");
    assert!(listening < gathered, "asked before the tree is gathered");
    let guard = &frame[..gathered];
    let guard = &guard[guard.rfind("if let Some(p)").unwrap()..];
    assert!(guard.contains(".filter(|_| listening)"), "gathered only while listening:\n{guard}");
    // Unchanged trees are still not sent again, and a service that comes back gets the screen as it is then.
    assert!(frame[gathered..].contains("if nodes != p.semantics {"));
    assert!(frame.contains(".filter(|_| !listening)") && frame.contains("p.semantics.clear();"));

    // The flag follows Android's AccessibilityManager from the Activity's start to its end, from any thread.
    let player = include_str!("../android/player/src/player.rs");
    let native = &player[player.find("fn Java_xyz_pocketui_app_PlayerActivity_nativeAccessibility(").expect("nativeAccessibility")..];
    let native = &native[..native.find("\n}\n").unwrap()];
    assert!(native.contains("ACCESSIBILITY.store(") && !native.contains("PLAYER.with"), "only an atomic, no GL-thread state:\n{native}");
    let java = include_str!("../android/java/xyz/pocketui/app/PlayerActivity.java");
    assert!(java.contains("private native void nativeAccessibility(boolean on);"));
    assert!(java.contains("accessibility.addAccessibilityStateChangeListener(accessibilityListener);nativeAccessibility(accessibility.isEnabled());"));
    assert!(java.contains("accessibility.removeAccessibilityStateChangeListener(accessibilityListener)"), "the listener ends with the Activity");
}
