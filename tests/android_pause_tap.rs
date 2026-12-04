//! The touch Pause pill opens the pause menu on the finger's press (`android/src/player.rs`, `Player::touch`). The same
//! finger's lift then arrives over the open menu. 0.8.1 let it through: in landscape the pill sits where the Handheld
//! view's list menu draws Continue and Save, so one tap on Pause saved the game and went straight back to it (Galaxy A06,
//! Discord 02.12.2026; reproduced in the emulator at 720x1600 landscape, `player state saved` then `paused=false`). Every
//! press that opens a menu over the finger swallows that finger's lift, whatever the menu draws under it.

fn touch_body() -> String {
    let player = include_str!("../android/src/player.rs");
    let at = player.find("    fn touch(&mut self, id: i32, x: f32, y: f32, phase: i32) -> bool {").expect("Player::touch");
    let body = &player[at..];
    body[..body.find("\n    }\n").expect("its end")].to_string()
}

#[test]
fn the_finger_that_opens_the_pause_menu_does_not_tap_it_when_it_lifts() {
    let body = touch_body();
    let player = include_str!("../android/src/player.rs");
    // Every press in `touch` that opens the menu.
    let mut opens = 0;
    for (at, _) in body.match_indices("self.pause(true);") {
        opens += 1;
        let after = &body[at..];
        let branch_end = after.find("return").expect("the branch returns");
        assert!(after[..branch_end].contains("self.swallow = Some(id);"), "the press that pauses swallows its lift:\n{}", &after[..branch_end]);
    }
    assert!(opens >= 1, "the Pause pill opens the menu in touch()");
    // The swallow is read before any menu sees the lift (the list menu, the grid, Zoom).
    let swallow = body.find("if self.swallow == Some(id)").expect("swallowed fingers are dropped");
    let list = body.find("if self.paused && self.list_menu").expect("the list menu's taps");
    assert!(swallow < list, "a swallowed lift never reaches the list menu");
    // The swallow guard ends the call: the lift goes nowhere else (Sol).
    let guard = &body[swallow..];
    assert!(guard[..guard.find("\n        }\n").unwrap()].contains("return false;"), "a swallowed lift returns at once");
    // A finger that was down before the menu opened (a second finger on the touch pad) can't tap the list menu either:
    // its lift counts only after a press on the open menu (Sol, 02.12.2026).
    let list_branch = &body[list..];
    let lift = list_branch.find("if phase == 2").expect("the list menu acts on a lift");
    assert!(list_branch[..lift].contains("if phase == 0 {\n                self.menu_drag = Some((id, x, y));"), "the press is noted");
    assert!(list_branch[lift..lift + 40].contains("pressed_here"), "a lift without a press on the menu does nothing");
    let pause_fn = &player[player.find("    fn pause(&mut self, on: bool) {").unwrap()..];
    assert!(pause_fn[..pause_fn.find("\n    }\n").unwrap()].contains("self.menu_drag = None"), "pause() forgets earlier presses");
    // `pause` clears the swallow, so it must not come after the swallow is set.
    let pause = &player[player.find("    fn pause(&mut self, on: bool) {").unwrap()..];
    assert!(pause[..pause.find("\n    }\n").unwrap()].contains("self.swallow = None"), "pause() still clears it: keep the order");
}
