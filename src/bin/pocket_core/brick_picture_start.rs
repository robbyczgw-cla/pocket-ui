//! The first start of a game with a Look on it: the bridge compiles the shaders for longer than a short question waits, and the pause
//! menu's choices may come before the first picture has read the settings.

use super::BrickPicture;
use pocket_ui::brick_picture::{Answer, ASK_AGAIN};
use std::collections::BTreeMap;
use std::time::{Duration, Instant};

const SHOWN: (u32, u32) = (0x3f80_0000, 0);

fn saved() -> BTreeMap<String, String> {
    [("effect", "none"), ("sharpness", "crisp")].map(|(k, v)| (k.to_string(), v.to_string())).into()
}

#[test]
fn a_late_answer_keeps_the_shaders_and_the_settings_go_out_again() {
    let mut bp = BrickPicture { gpu: Some(true), ..Default::default() };
    let t = Instant::now();
    let first = bp.due(SHOWN, t).expect("the first picture tells the bridge");
    assert!(first >= Duration::from_secs(4), "{first:?}: a cold compile takes longer");
    bp.answered(SHOWN, Answer::Late, t);
    assert!(!bp.on, "the CPU copy draws meanwhile");
    assert_eq!(bp.gpu, Some(true), "late is not no");
    assert_eq!(bp.drawn(), None, "a 3D game keeps its way through GPU memory open");
    assert_eq!(bp.due(SHOWN, t + ASK_AGAIN / 2), None, "not on every frame");
    let again = bp.due(SHOWN, t + ASK_AGAIN).expect("asked again");
    assert!(again < Duration::from_secs(1), "{again:?}: the game stands still for the long wait only once");
    bp.answered(SHOWN, Answer::Yes, t + ASK_AGAIN);
    assert!(bp.on);
    assert_eq!(bp.drawn(), Some(true));
    assert_eq!(bp.due(SHOWN, t + ASK_AGAIN * 9), None, "the bridge has them");
    // Late once more after a change in the menu: the bridge goes on drawing, and the change goes out again.
    bp.settings(saved);
    bp.changed("effect", "phosphor");
    assert!(bp.due(SHOWN, t).is_some());
    bp.answered(SHOWN, Answer::Late, t);
    assert!(bp.on);
    assert!(bp.due(SHOWN, t + ASK_AGAIN).is_some());
}

/// The game's pictures at 60 a second against a bridge that closes the first connection without a word: the CPU copy draws until the
/// wait is over, then the bridge has the settings. (The one test of this program that sets `SWAYSOCK`.)
#[test]
fn a_connection_that_closes_before_the_answer_costs_one_wait_not_the_shaders() {
    use std::io::{Read, Write};
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("i");
    let listener = std::os::unix::net::UnixListener::bind(&path).unwrap();
    let bridge = std::thread::spawn(move || {
        for answers in [false, true] {
            let (mut s, _) = listener.accept().unwrap();
            let mut head = [0u8; 14];
            s.read_exact(&mut head).unwrap();
            let mut words = vec![0u8; u32::from_ne_bytes(head[6..10].try_into().unwrap()) as usize];
            s.read_exact(&mut words).unwrap();
            if answers {
                let said = br#"[{"success":true}]"#;
                s.write_all(pocket_ui::control::ipc::MAGIC).unwrap();
                s.write_all(&(said.len() as u32).to_ne_bytes()).unwrap();
                s.write_all(&0u32.to_ne_bytes()).unwrap();
                s.write_all(said).unwrap();
            }
        }
    });
    std::env::set_var("SWAYSOCK", &path);
    let mut bp = BrickPicture { gpu: Some(true), ..Default::default() };
    let request = pocket_ui::brick_picture::Request {
        system: "gb".into(),
        aspect: 1.0,
        turns: 0,
        frames_dirs: pocket_ui::bezel::frame_dirs(dir.path(), &dir.path().join("Games/bios")),
        values: saved(),
    };
    let start = Instant::now();
    let mut asked = Vec::new();
    for frame in 0..180 {
        let now = start + Duration::from_millis(frame * 1000 / 60);
        if let Some(timeout) = bp.due(SHOWN, now) {
            asked.push(now - start);
            bp.answered(SHOWN, pocket_ui::brick_picture::send(&request, timeout), now);
        }
        assert_eq!(bp.gpu, Some(true), "picture {frame}: a closed connection is no word about the GPU");
        assert_eq!(bp.on, asked.len() == 2, "picture {frame}");
    }
    assert_eq!(asked.len(), 2, "{asked:?}");
    assert!(asked[1] >= ASK_AGAIN, "{asked:?}");
    bridge.join().unwrap();
}

#[test]
fn a_bridge_that_says_no_leaves_the_cpu_copy() {
    let mut bp = BrickPicture { gpu: Some(true), on: true, ..Default::default() };
    bp.answered(SHOWN, Answer::No, Instant::now());
    assert_eq!((bp.on, bp.gpu), (false, Some(false)));
    assert_eq!(bp.drawn(), Some(false));
}

#[test]
fn a_choice_made_before_the_settings_are_read_is_kept() {
    let mut bp = BrickPicture::default();
    bp.changed("effect", "phosphor");
    bp.changed("volume", "3");
    let v = bp.settings(saved);
    assert_eq!((v["effect"].as_str(), v["sharpness"].as_str(), v.len()), ("phosphor", "crisp", 2), "only Picture settings: {v:?}");
    bp.changed("sharpness", "sharp");
    assert_eq!(bp.settings(|| panic!("read twice"))["sharpness"], "sharp");
    // The menu saved or restored them: what is on the card counts, and a choice after that again before the next picture.
    bp.changed("effect", "crt");
    bp.reload();
    assert_eq!(bp.settings(saved)["effect"], "none");
    bp.reload();
    bp.changed("effect", "grid");
    assert_eq!(bp.settings(saved)["effect"], "grid");
}
