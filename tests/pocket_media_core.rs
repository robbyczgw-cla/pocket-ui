//! Pocket Media's saved places with two real processes at once: both play, take over, clear and restore as they like, and
//! one of them is killed a thousand times, wherever it happens to be. No session number is given out twice, no place that
//! was confirmed gets lost, and nobody waits for the other for good. (Power cuts and card errors: `pocket_media::progress`'s
//! own tests, with a simulated card.)
//!
//! One test per file, on purpose: it forks, and nothing else may run in this process then.
#![cfg(target_os = "linux")]

use pocket_ui::pocket_media::identity::{Kind, Media};
use pocket_ui::pocket_media::journal::{Note, Why};
use pocket_ui::pocket_media::progress::{FromBackup, Store, Trouble};
use std::collections::{BTreeMap, BTreeSet};
use std::io::Write;
use std::path::Path;
use std::time::{Duration, Instant};

const KILLS: u64 = 1000;
/// Kills per folder; every folder is looked through at its end.
const ROUND: u64 = 100;

struct Dice(u64);

impl Dice {
    fn below(&mut self, n: u64) -> u64 {
        self.0 = self.0.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        (self.0 >> 33) % n
    }
}

fn film(no: u64) -> Media {
    Media { kind: Kind::Video, root: "vfat-1A2B3C4D".into(), rel: format!("Show/{no}.mkv"), size: 700 << 20, mtime: 0, mark: "9f2c41d07be35a18".into() }
}

/// Plays, takes over, clears and restores until it is killed. What the store confirmed goes into `log`, a line each.
fn live(data: &Path, log: &Path, seed: u64) -> Result<(), String> {
    let store = Store::new(data);
    let mut dice = Dice(seed);
    let mut log = std::fs::OpenOptions::new().append(true).create(true).open(log).map_err(|e| e.to_string())?;
    let mut say = |line: String| log.write_all(line.as_bytes()).map_err(|e| e.to_string());
    loop {
        let done = match dice.below(20) {
            0..12 => {
                let until = Instant::now() + Duration::from_secs(20);
                let mut session = store.begin(|| Instant::now() > until).map_err(|e| format!("begin: {e:?}"))?;
                say(format!("s {} {}\n", session.epoch(), session.number()))?;
                for _ in 0..dice.below(6) {
                    let (no, pos_ms) = (dice.below(5), dice.below(1_000_000));
                    let note = Note { item: film(no), pos_ms, dur_ms: 1_440_000, done: false, audio: String::new(), sub: String::new(), at: 0 };
                    let stored = session.store(note, Why::Tick, Instant::now()).map_err(|e| format!("{e:?}"))?;
                    if !stored.durable {
                        return Err("an entry was not confirmed".into());
                    }
                    say(format!("r {} {} {} {no} {pos_ms}\n", session.epoch(), session.number(), stored.n))?;
                }
                Ok(())
            }
            12..18 => store.adopt().map(|_| ()),
            18 => store.stopped(|| ()).and_then(|s| s.clear()),
            _ => store.stopped(|| ()).and_then(|mut s| {
                s.adopt()?;
                let backup = format!(r#"{{"schema":1,"epoch":999,"next_s":1,"items":[{},"pos_ms":7,"dur_ms":9,"done":true,"s":999999,"n":9,"at":0}}]}}"#, serde_json::to_string(&film(0)).unwrap().trim_end_matches('}'));
                s.restore(FromBackup::read(backup.into_bytes()).expect("a good backup"))
            }),
        };
        // The other one plays, or holds the store longer than a clear waits: said to the player, and nothing changed.
        match done {
            Ok(()) | Err(Trouble::Playing | Trouble::GaveUp) => {}
            Err(e) => return Err(format!("{e:?}")),
        }
    }
}

fn start(data: &Path, log: &Path, seed: u64) -> libc::pid_t {
    // SAFETY: the only test of this process; the child runs our own code and leaves with _exit or a signal.
    match unsafe { libc::fork() } {
        0 => {
            let ended = std::panic::catch_unwind(|| live(data, log, seed));
            let why = ended.unwrap_or_else(|_| Err("a panic".into())).unwrap_err();
            let _ = std::fs::write(log.with_extension("failed"), why);
            unsafe { libc::_exit(3) }
        }
        pid => {
            assert!(pid > 0, "fork failed");
            pid
        }
    }
}

fn kill(pid: libc::pid_t, log: &Path) {
    let mut status = 0;
    // SAFETY: our own child, not waited for yet.
    unsafe {
        libc::kill(pid, libc::SIGKILL);
        assert_eq!(libc::waitpid(pid, &mut status, 0), pid);
    }
    let why = std::fs::read_to_string(log.with_extension("failed")).unwrap_or_default();
    assert!(libc::WIFSIGNALED(status), "it stopped by itself: {why}");
}

#[test]
fn two_processes_and_a_thousand_kills_lose_no_place_and_repeat_no_number() {
    let (mut sessions, mut checked) = (0, 0);
    for round in 0..KILLS / ROUND {
        // In memory where there is such a folder: this is about the order of things, not about a disk's speed.
        let shm = Path::new("/dev/shm");
        let dir = tempfile::Builder::new().prefix("pocketui-media-kill-").tempdir_in(shm).or_else(|_| tempfile::tempdir()).unwrap();
        let data = dir.path().join("data");
        let logs = [dir.path().join("0.log"), dir.path().join("1.log")];
        let mut dice = Dice(round + 1);
        let mut seed = || dice.below(u64::from(u32::MAX));
        let mut running = [start(&data, &logs[0], seed()), start(&data, &logs[1], seed())];
        for _ in 0..ROUND {
            std::thread::sleep(Duration::from_micros(500 + seed() % 8000));
            let who = (seed() % 2) as usize;
            kill(running[who], &logs[who]);
            running[who] = start(&data, &logs[who], seed());
        }
        // Neither is stuck: both get on when they are left alone.
        let size = |log: &Path| std::fs::metadata(log).map_or(0, |m| m.len());
        let was = [size(&logs[0]), size(&logs[1])];
        let until = Instant::now() + Duration::from_secs(30);
        while size(&logs[0]) == was[0] || size(&logs[1]) == was[1] {
            assert!(Instant::now() < until, "round {round}: one of them doesn't get on");
            std::thread::sleep(Duration::from_millis(1));
        }
        kill(running[0], &logs[0]);
        kill(running[1], &logs[1]);

        let mut numbers = BTreeSet::new();
        let mut last: BTreeMap<(u64, u64), ((u64, u64), u64)> = BTreeMap::new();
        for log in &logs {
            for line in std::fs::read_to_string(log).unwrap().lines() {
                let fields: Vec<u64> = line[2..].split(' ').map(|f| f.parse().unwrap()).collect();
                if line.starts_with('s') {
                    assert!(numbers.insert(fields[1]), "round {round}: session number {} was given out twice", fields[1]);
                } else if let [e, s, n, no, pos] = fields[..] {
                    let entry = last.entry((e, no)).or_default();
                    *entry = (*entry).max(((s, n), pos));
                }
            }
        }
        sessions += numbers.len();
        let store = Store::new(&data);
        let shown = store.look().unwrap().items;
        let items = store.adopt().unwrap().items;
        assert_eq!(items, shown, "round {round}: taking over changed what is shown");
        let next = store.begin(|| false).unwrap();
        assert!(numbers.last().is_none_or(|n| *n < next.number()));
        for ((_, no), (number, pos)) in last.range((next.epoch(), 0)..) {
            // Killed after the store had it and before the log had: the place may be a later one.
            let have = items.iter().find(|i| i.media == film(*no)).unwrap_or_else(|| panic!("round {round}: film {no} is lost"));
            assert!(have.number() > *number || (have.number(), have.pos_ms) == (*number, *pos), "round {round}: film {no} went back to {have:?}, confirmed was {number:?} at {pos}");
            checked += 1;
        }
    }
    println!("{sessions} sessions, {checked} places checked");
    assert!(sessions > 500 && checked > 10, "{sessions} sessions, {checked} places: this proved nothing");
}
