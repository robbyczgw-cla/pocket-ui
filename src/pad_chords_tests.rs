//! A hotkey from pocket-ui's end of the link to the button events on seat 1.

use super::*;
use std::sync::mpsc;
use std::time::Instant;

const SAVE: [Button; 2] = [Button::R3, Button::Select];

/// Plays `port` on a clock of its own from `start` until the seat is the player's again; the steps with their times.
fn steps(port: &mut Port, start: u64) -> Vec<(u64, u32)> {
    let mut out: Vec<(u64, u32)> = Vec::new();
    for now in (start..start + 60_000).step_by(10) {
        match port.tick(now) {
            Some(held) if out.last().is_none_or(|l| l.1 != held) => out.push((now - start, held)),
            Some(_) => {}
            None => return out,
        }
    }
    panic!("the chord never ends: {out:?}");
}

/// A request as `Link::press` writes it, without anybody waiting.
fn request(link: &Link, number: u32, over_by: u64, buttons: &[Button]) {
    let mut r = number.to_le_bytes().to_vec();
    r.extend_from_slice(&over_by.to_le_bytes());
    r.extend((0..KEYS).map(|i| buttons.get(i).map_or(NO_KEY, |b| Button::ALL.iter().position(|a| a == b).unwrap() as u8)));
    link.state.lock().unwrap().sock.write_all(&r).unwrap();
}

fn answers(link: &Link) -> Vec<(u32, bool)> {
    let mut s = link.state.lock().unwrap();
    s.sock.set_nonblocking(true).unwrap();
    let mut b = Vec::new();
    let _ = s.sock.read_to_end(&mut b);
    s.sock.set_nonblocking(false).unwrap();
    b.chunks(ANSWER).map(|a| (u32_at(a, 0), a[4] == 1)).collect()
}

#[test]
fn a_chord_is_pressed_in_order_and_let_go_in_reverse() {
    let (link, mut port) = test_pair();
    let (l3, r3, select, up) = (Button::L3.bit(), Button::R3.bit(), Button::Select.bit(), Button::Up.bit());
    request(&link, 1, 1_000_000, &[Button::L3, Button::R3, Button::Select, Button::Up]);
    let got = steps(&mut port, 5000);
    let held = [l3, l3 | r3, l3 | r3 | select, l3 | r3 | select | up, l3 | r3 | select, l3 | r3, l3, 0];
    let want: Vec<(u64, u32)> = held.iter().enumerate().map(|(i, h)| (i as u64 * STEP_MS, *h)).collect();
    assert_eq!(got, want);
    assert_eq!(answers(&link), [(1, true)]);
    assert_eq!(port.tick(99_999), None);
}

/// The bridge stops with its game (the pause menu) in the middle of a chord and wakes long after: the hotkey's last button
/// is never pressed any more, what was held is let go in order, and pocket-ui hears that it failed.
#[test]
fn a_chord_a_pause_cut_short_only_lets_go() {
    let (link, mut port) = test_pair();
    request(&link, 7, 3000, &[Button::L3, Button::R3, Button::Select]);
    let (l3, r3) = (Button::L3.bit(), Button::R3.bit());
    assert_eq!(port.tick(1000), Some(l3));
    assert_eq!(port.tick(1080), Some(l3 | r3));
    assert_eq!(steps(&mut port, 60_000), [(0, l3), (STEP_MS, 0)]);
    assert_eq!(answers(&link), [(7, false)]);
    // Fully pressed before the pause: it did reach the emulator, and is let go as always.
    request(&link, 8, 3000, &SAVE);
    assert_eq!((port.tick(1000), port.tick(1080)), (Some(r3), Some(r3 | Button::Select.bit())));
    assert_eq!(steps(&mut port, 60_000), [(0, r3), (STEP_MS, 0)]);
    assert_eq!(answers(&link), [(8, true)]);
}

#[test]
fn an_old_request_is_refused_and_a_closed_link_lets_go() {
    let (link, mut port) = test_pair();
    // Read long after it was sent (the bridge was stopped meanwhile), with a good one behind it.
    request(&link, 1, 3000, &SAVE);
    request(&link, 2, 20_000, &SAVE);
    assert_eq!(port.tick(10_000), Some(Button::R3.bit()), "the good one");
    assert_eq!(answers(&link), [(1, false)]);
    // pocket-ui is gone: nothing more is pressed.
    drop(link);
    assert_eq!(steps(&mut port, 10_010), [(0, 0)]);
    assert_eq!(port.tick(30_000), None);
}

/// Both ends as they run: the sender waits for the whole chord, an answer nobody waited for doesn't pass for a later
/// one's, and a bridge without seats leaves the hotkey to the handheld's own pad.
#[test]
fn the_sender_hears_how_its_own_chord_went() {
    let (link, mut port) = test_pair();
    port.ready();
    port.answer(0, true);
    let (stop, stopped) = mpsc::channel::<()>();
    let bridge = std::thread::spawn(move || {
        let mut seen = Vec::new();
        while stopped.recv_timeout(Duration::from_millis(5)) == Err(mpsc::RecvTimeoutError::Timeout) {
            let held = port.tick(monotonic_ms());
            if seen.last() != Some(&held) {
                seen.push(held);
            }
        }
        seen
    });
    let began = Instant::now();
    assert_eq!(link.press(&SAVE), Some(true));
    assert!(began.elapsed() >= Duration::from_millis(length_ms(2)), "back only once the emulator has seen the release");
    assert_eq!(link.press(&[]), Some(false));
    stop.send(()).unwrap();
    let (r3, both) = (Button::R3.bit(), Button::R3.bit() | Button::Select.bit());
    let seen: Vec<Option<u32>> = bridge.join().unwrap().into_iter().skip_while(Option::is_none).collect();
    assert_eq!(seen, [Some(r3), Some(both), Some(r3), Some(0), None]);
    // The bridge had its seats and is gone: the game is ending, no other pad would reach it.
    assert_eq!(link.press(&SAVE), Some(false));

    let (link, port) = test_pair();
    drop(port);
    assert_eq!(link.press(&SAVE), None, "never had seats");
}

/// The end survives the start of another program under the number it is told, and only there.
#[test]
fn the_bridge_process_gets_its_end_of_the_link() {
    let mut cmd = Command::new("sh");
    cmd.args(["-c", &format!("test -S /proc/self/fd/${ENV}")]);
    let link = Link::attach(&mut cmd).unwrap();
    assert!(cmd.status().unwrap().success(), "an open socket under that number");
    drop(cmd);
    // It ended without a word of seats, and nobody else holds its end open.
    assert_eq!(link.press(&SAVE), None);

    let mut cmd = Command::new("sh");
    let _link = Link::attach(&mut cmd).unwrap();
    Port::keep_from(&mut cmd);
    assert!(cmd.args(["-c", &format!("test -z \"${ENV}\"")]).status().unwrap().success(), "the emulator is not told");
}
