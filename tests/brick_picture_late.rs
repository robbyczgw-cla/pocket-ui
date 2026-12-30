//! A bridge that compiles its shaders before it answers (the first game after an update, with an empty shader cache) still gives the
//! game its shaders. One test: `SWAYSOCK` is the process's.
#![cfg(feature = "brick")]

use pocket_ui::brick_picture::{send, shaders_available, values, Answer, Patience, Request};
use pocket_ui::control::ipc::MAGIC;
use std::io::{Read, Write};
use std::os::unix::net::UnixListener;
use std::time::{Duration, Instant};

#[test]
fn shaders_stay_on_when_the_bridge_answers_after_a_cold_compile() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("i");
    let listener = UnixListener::bind(&path).unwrap();
    let bridge = std::thread::spawn(move || {
        let mut asked = Vec::new();
        for _ in 0..2 {
            let (mut s, _) = listener.accept().unwrap();
            let mut head = [0u8; 14];
            s.read_exact(&mut head).unwrap();
            let mut words = vec![0u8; u32::from_ne_bytes(head[6..10].try_into().unwrap()) as usize];
            s.read_exact(&mut words).unwrap();
            std::thread::sleep(Duration::from_millis(900));
            let words = String::from_utf8(words).unwrap();
            // As pocket-fb: yes only to settings it can read.
            let ok = words.strip_prefix("pocket_picture ").is_none_or(|w| Request::read(w).is_some());
            let said = format!(r#"[{{"success":{ok}}}]"#);
            let mut answer = MAGIC.to_vec();
            answer.extend_from_slice(&(said.len() as u32).to_ne_bytes());
            answer.extend_from_slice(&0u32.to_ne_bytes());
            answer.extend_from_slice(said.as_bytes());
            // A caller that gave up has closed its end.
            let _ = s.write_all(&answer);
            asked.push(words);
        }
        asked
    });
    std::env::set_var("SWAYSOCK", &path);
    assert!(shaders_available(), "a slow yes is a yes");

    // The game's own Picture settings from the card, and the frame folders as pocket-core names them.
    let data = dir.path().join("data");
    std::fs::create_dir_all(data.join("game-settings")).unwrap();
    std::fs::write(data.join("game-settings/gb.json"), r#"{"scaling": "aspect", "sharpness": "sharp", "effect": "phosphor"}"#).unwrap();
    let request = Request {
        system: "gb".into(),
        aspect: 1.1,
        turns: 1,
        frames_dirs: pocket_ui::bezel::frame_dirs(&data, &dir.path().join("Games/bios")),
        values: values(&data, "gb", &dir.path().join("Games/gb/Quiet Harbor.gb"), false),
    };
    assert_eq!(request.frames_dirs, [data.join("frames"), dir.path().join("Games/frames")]);
    let timeout = Patience::default().next(Instant::now()).unwrap();
    assert_eq!(send(&request, timeout), Answer::Yes, "the settings after a slow compile");

    let asked = bridge.join().unwrap();
    assert_eq!(asked[0], "pocket_shaders");
    let got = Request::read(asked[1].strip_prefix("pocket_picture ").unwrap()).expect("the bridge reads the settings");
    assert_eq!(got, request);
    for (key, value) in [("scaling", "aspect"), ("sharpness", "sharp"), ("effect", "phosphor")] {
        assert_eq!(got.values[key], value, "{key}");
    }
    assert_eq!(got.settings(), request.settings());
    assert_ne!(got.settings(), Default::default(), "the renderer gets the look, not its defaults");
    assert!(shaders_available(), "kept, the bridge is gone");
}
