use super::*;
use crate::testutil::{write_executable, TestDir};
use std::time::{Duration, Instant};

const URL: &str = "https://github.com/a/b?sig=secret";

/// A stand-in that writes down how it was called and then runs `script`.
fn stand_in(dir: &TestDir, script: &str) -> Curl {
    let curl = dir.join("curl");
    let d = dir.display();
    write_executable(&curl, format!("#!/bin/sh\necho \"$@\" >'{d}/args'\ncat >'{d}/stdin'\n{script}\n"));
    Curl { curl }
}

fn ask(curl: &Curl, from: u64) -> Result<(Head, Vec<u8>), Failure> {
    let stop = AtomicBool::new(false);
    let (head, mut body) = curl.ask(&Address::check(URL).unwrap(), from, &stop)?;
    let (mut out, mut buf) = (Vec::new(), [0u8; 7]);
    loop {
        match body.read(&mut buf)? {
            0 => return Ok((head, out)),
            n => out.extend_from_slice(&buf[..n]),
        }
    }
}

#[test]
fn an_answer_is_read_past_its_interim_headers() {
    let dir = TestDir::new("addon-curl");
    let curl = stand_in(&dir, "printf 'HTTP/1.1 103 Early Hints\\r\\nLink: x\\r\\n\\r\\nHTTP/2 206 \\r\\ncontent-length: 11\\r\\nContent-Range: bytes 5-15/16\\r\\n\\r\\nthe\\r\\n\\r\\nfile'");
    let (head, body) = ask(&curl, 5).unwrap();
    assert_eq!(head, Head { status: 206, location: None, length: Some(11), range: Some("bytes 5-15/16".into()) });
    assert_eq!(body, b"the\r\n\r\nfile");
    let args = std::fs::read_to_string(dir.join("args")).unwrap();
    assert!(args.starts_with("-q "), "the home folder's settings have to stay out: {args}");
    assert!(args.contains("--range 5-"), "{args}");
    assert!(!args.contains("secret"), "the process list shows the address: {args}");
    assert_eq!(std::fs::read_to_string(dir.join("stdin")).unwrap(), format!("url = \"{URL}\"\n"));
}

#[test]
fn a_connection_that_breaks_is_never_the_end_of_the_file() {
    let dir = TestDir::new("addon-curl-broke");
    let after_head = |code: i32| stand_in(&dir, &format!("printf 'HTTP/1.1 200 OK\\r\\n\\r\\nhalf'\nexit {code}"));
    assert_eq!(ask(&after_head(18), 0), Err(Failure::Broke));
    assert_eq!(ask(&after_head(28), 0), Err(Failure::Broke));
    assert_eq!(ask(&after_head(0), 0).unwrap().1, b"half");
    for (code, why) in [(6, Failure::Unreachable), (7, Failure::Unreachable), (60, Failure::Certificate), (28, Failure::Broke)] {
        assert_eq!(ask(&stand_in(&dir, &format!("exit {code}")), 0), Err(why), "curl's {code}");
    }
}

#[test]
fn a_stop_ends_a_server_that_says_nothing() {
    let dir = TestDir::new("addon-curl-stop");
    let curl = stand_in(&dir, "exec sleep 30");
    let stop = AtomicBool::new(false);
    let started = Instant::now();
    std::thread::scope(|s| {
        s.spawn(|| { std::thread::sleep(Duration::from_millis(200)); stop.store(true, Ordering::Relaxed); });
        assert!(matches!(curl.ask(&Address::check(URL).unwrap(), 0, &stop), Err(Failure::Stopped)));
    });
    assert!(started.elapsed() < Duration::from_secs(10), "it waited for curl");
}

/// The installed curl knows every option: with an unknown one it ends before it looks for a proxy (code 2).
#[test]
fn the_real_curl_takes_these_options() {
    let dir = TestDir::new("addon-curl-real");
    let curl = dir.join("curl");
    write_executable(&curl, "#!/bin/sh\nexport https_proxy=http://127.0.0.1:1\nexec curl \"$@\"\n");
    assert_eq!(ask(&Curl { curl }, 5), Err(Failure::Unreachable));
}
