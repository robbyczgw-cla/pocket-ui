//! The home-made labels' font read ahead of the first shelf (`tape_label::prewarm`): parsed once however many labels ask
//! for it at the same time, let go when no label needed it, and its thread over before anything else begins.
//!
//! It happens once in a process's life, so every case here runs in a process of its own: this test binary again, asked
//! for the one ignored test below with the case's name (`CASE`).

use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, RecvTimeoutError};
use std::sync::Barrier;
use std::time::Duration;

use pocket_ui::cabinet_art::Look;
use pocket_ui::media::{self, Medium};
use pocket_ui::tape_label as tape;
use pocket_ui::text::Text;

const CASE: &str = "POCKETUI_TEST_TAPE_CASE";

/// A home-made case's spine: it needs the font and the tape.
fn label(title: &str) {
    label_with(&mut Text::new(), title);
}

fn label_with(text: &mut Text, title: &str) {
    let look = Look { color: 0x8a8578, band: 0, plastic: 0x9c99a2, tape: true };
    assert!(!media::spine_with(text, Medium::Snes, 1.0, look, title, 37.0).px.is_empty());
}

/// Four labels at the same moment, everything else they need made before it; `then` in that moment too.
fn labels_together(then: impl FnOnce()) {
    let all = Barrier::new(5);
    std::thread::scope(|s| {
        for title in ["Micro Mages", "Tobu Tobu Girl", "Anguna", "Blade Buster"] {
            let all = &all;
            s.spawn(move || {
                let mut text = Text::new();
                all.wait();
                label_with(&mut text, title);
            });
        }
        all.wait();
        then();
    });
}

/// This process's threads by name.
#[cfg(target_os = "linux")]
fn threads() -> Vec<String> {
    std::fs::read_dir("/proc/self/task").unwrap().flatten().filter_map(|t| std::fs::read_to_string(t.path().join("comm")).ok()).map(|n| n.trim().to_string()).collect()
}

/// The thread is over. The kernel lists one for a moment after it was waited for: that it had nothing left to do shows in
/// `held` right after, which every case looks at.
fn no_thread_left() {
    #[cfg(target_os = "linux")]
    {
        let until = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while threads().iter().any(|t| t == "tape-font") {
            assert!(std::time::Instant::now() < until, "the thread is still there: {:?}", threads());
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
    }
}

/// The font's thread has done all its work: set by a value of the thread's own, which goes when the thread ends.
static ENDED: AtomicBool = AtomicBool::new(false);

struct AtItsEnd;

impl Drop for AtItsEnd {
    fn drop(&mut self) {
        ENDED.store(true, Ordering::SeqCst);
    }
}

thread_local! {
    static AT_ITS_END: AtItsEnd = const { AtItsEnd };
}

/// A game starts while the thread has yet to look at the stop for the first time: it is held there, with no cache
/// locked, until the stop is given and was seen to wait.
fn a_stop_waits_for_a_held_thread() {
    const LONG: Duration = Duration::from_secs(30);
    let (stopping, stop_given) = channel();
    let (let_go, held) = channel::<()>();
    assert!(tape::prewarm_after(move |stop| {
        AT_ITS_END.with(|_| {});
        while !stop.load(Ordering::Relaxed) {
            std::thread::sleep(Duration::from_millis(1));
        }
        stopping.send(()).unwrap();
        let _ = held.recv();
    }));
    let (back, returned) = channel();
    std::thread::spawn(move || {
        tape::prewarm_stop();
        // Looked at in the same breath: a game would start now.
        let _ = back.send(ENDED.load(Ordering::SeqCst));
    });
    stop_given.recv_timeout(LONG).expect("the thread is told to stop");
    assert_eq!(returned.recv_timeout(Duration::from_secs(1)), Err(RecvTimeoutError::Timeout), "the stop returned while the thread was still there");
    assert_eq!(tape::held(), (0, false, false), "nothing is read, and no cache is locked");
    let_go.send(()).unwrap();
    assert_eq!(returned.recv_timeout(LONG), Ok(true), "the stop returns once the thread's work is over");
    assert_eq!(tape::held(), (0, false, false), "a thread told to stop reads nothing");
}

#[test]
#[ignore = "one case in a process of its own, run by the test below"]
fn one_case() {
    let Ok(case) = std::env::var(CASE) else { return };
    assert_eq!(tape::held(), (0, false, false), "nothing is read before");
    match case.as_str() {
        // The shelf had no home-made label.
        "unused" => {
            assert!(tape::prewarm());
            tape::prewarm_done();
            assert_eq!(tape::held(), (1, false, false), "read ahead, not needed, let go");
            no_thread_left();
            assert!(!tape::prewarm(), "never a second time");
            label("Later");
            assert_eq!(tape::held(), (2, true, true), "a later label reads it itself");
            tape::prewarm_done();
            tape::prewarm_stop();
            assert_eq!(tape::held(), (2, true, true), "nothing left to end");
        }
        // Labels ask while the thread is at it.
        "used" => {
            labels_together(|| assert!(tape::prewarm()));
            tape::prewarm_done();
            assert_eq!(tape::held(), (1, true, true), "parsed once for everybody, and kept");
            no_thread_left();
        }
        // The same with nothing read ahead: every one of them finds no font.
        "together" => {
            labels_together(|| {});
            assert_eq!(tape::held(), (1, true, true), "parsed once for everybody");
        }
        // A label read it first: it is not the thread's to let go.
        "before" => {
            label("Early");
            assert!(tape::prewarm());
            tape::prewarm_done();
            assert_eq!(tape::held(), (1, true, true));
        }
        // A game starts.
        "stop" => {
            assert!(tape::prewarm());
            tape::prewarm_stop();
            let (parsed, font, sprite) = tape::held();
            assert!(parsed <= 1 && !font && !sprite, "{:?}", tape::held());
            no_thread_left();
            std::thread::sleep(std::time::Duration::from_millis(300));
            assert_eq!(tape::held(), (parsed, false, false), "nothing is read behind the game");
        }
        "stop held" => {
            a_stop_waits_for_a_held_thread();
            no_thread_left();
        }
        // The first picture without anything read ahead.
        "never" => {
            tape::prewarm_done();
            tape::prewarm_stop();
            assert_eq!(tape::held(), (0, false, false));
        }
        other => panic!("no case {other}"),
    }
    println!("case {case} passed");
}

fn run(case: &str) {
    let out = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "one_case", "--ignored", "--nocapture", "--test-threads=1"])
        .env(CASE, case)
        .output()
        .unwrap();
    let said = String::from_utf8_lossy(&out.stdout);
    assert!(out.status.success() && said.contains(&format!("case {case} passed")), "{case}:\n{said}\n{}", String::from_utf8_lossy(&out.stderr));
}

/// Every case, each in its own process: not needed and let go, shared by labels that ask together, read before by a label,
/// a game that waits for the thread and finds nothing read after it, and an end of what never began.
#[test]
fn the_font_read_ahead_is_shared_let_go_and_over_before_a_game() {
    for case in ["unused", "used", "together", "before", "stop", "stop held", "never"] {
        run(case);
    }
}
