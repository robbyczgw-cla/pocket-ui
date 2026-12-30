//! A bridge that closes the connection before it answers, answers something else or is quiet for a moment has said nothing about
//! the GPU: the shaders and the settings are asked for again, but not on every picture. One test: `SWAYSOCK` is the process's.
#![cfg(feature = "brick")]

use pocket_ui::brick_picture::{send, shaders_answer, Answer, Patience, Request, ASK_AGAIN};
use pocket_ui::control::ipc::MAGIC;
use std::io::{Read, Write};
use std::os::unix::net::UnixListener;
use std::time::{Duration, Instant};

const YES: Option<&str> = Some(r#"[{"success":true}]"#);
/// What `pocket-fb` says while the screen is off for a suspend.
const QUIET: Option<&str> = Some(r#"[{"success":false,"error":"Not now."}]"#);

#[test]
fn a_connection_closed_before_the_answer_is_asked_again_later() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("i");
    let listener = UnixListener::bind(&path).unwrap();
    let (tx, asked) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        // None: closed without an answer. After these it says yes, however often a busy machine has to ask.
        let (mut shaders, mut picture) = ([None, QUIET].into_iter(), [None, Some("{"), QUIET].into_iter());
        while let Ok((mut s, _)) = listener.accept() {
            let mut head = [0u8; 14];
            s.read_exact(&mut head).unwrap();
            let mut words = vec![0u8; u32::from_ne_bytes(head[6..10].try_into().unwrap()) as usize];
            s.read_exact(&mut words).unwrap();
            let words = String::from_utf8(words).unwrap();
            let next = if words == "pocket_shaders" { shaders.next() } else { picture.next() };
            tx.send((Instant::now(), words)).unwrap();
            let said = next.unwrap_or(YES);
            let Some(said) = said else { continue };
            let mut answer = MAGIC.to_vec();
            answer.extend_from_slice(&(said.len() as u32).to_ne_bytes());
            answer.extend_from_slice(&0u32.to_ne_bytes());
            answer.extend_from_slice(said.as_bytes());
            let _ = s.write_all(&answer);
        }
    });
    std::env::set_var("SWAYSOCK", &path);
    let spaced = |asks: &[(Instant, String)]| {
        // The wait starts when the answer is in, a moment after the bridge read the question.
        assert!(asks.windows(2).all(|w| w[1].0 - w[0].0 >= ASK_AGAIN), "asked again too soon: {asks:?}");
    };

    // As a page does it: on every picture.
    let start = Instant::now();
    let on = loop {
        if let Some(on) = shaders_answer() {
            break on;
        }
        assert!(start.elapsed() < Duration::from_secs(60), "never answered");
        std::thread::sleep(Duration::from_millis(16));
    };
    assert!(on, "a closed connection is no no");
    let asks: Vec<_> = asked.try_iter().collect();
    assert!(asks.len() >= 3 && asks.iter().all(|a| a.1 == "pocket_shaders"), "{asks:?}");
    spaced(&asks);

    let data = dir.path().join("data");
    let request = Request {
        system: "gb".into(),
        aspect: 1.1,
        turns: 0,
        frames_dirs: pocket_ui::bezel::frame_dirs(&data, &dir.path().join("Games/bios")),
        values: [("effect".to_string(), "phosphor".to_string())].into(),
    };
    let mut patience = Patience::default();
    let mut heard = Vec::new();
    let start = Instant::now();
    while heard.last() != Some(&Answer::Yes) {
        assert!(start.elapsed() < Duration::from_secs(60), "never taken: {heard:?}");
        if let Some(timeout) = patience.next(Instant::now()) {
            let answer = send(&request, timeout);
            patience.heard(answer, Instant::now());
            heard.push(answer);
            assert_ne!(answer, Answer::No, "nobody said no");
        }
        std::thread::sleep(Duration::from_millis(16));
    }
    let asks: Vec<_> = asked.try_iter().collect();
    assert!(asks.len() >= 4 && asks.len() == heard.len(), "{asks:?} {heard:?}");
    assert!(asks.iter().all(|a| Request::read(a.1.strip_prefix("pocket_picture ").unwrap()).as_ref() == Some(&request)), "{asks:?}");
    spaced(&asks);
}
