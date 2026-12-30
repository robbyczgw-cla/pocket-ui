//! RomM against a real server (docs/ROMM.md "Tests"): pairing by RomM's device flow, the list, downloads through both ways
//! the Pocket talks (curl, and the plain-HTTP client Android uses at home), a resumed download, a game in a folder, the
//! cover, and the failures a player meets: a token RomM no longer accepts, a wrong pairing code, a server that is gone.
//! And save sync (`romm_saves`): two Pockets paired with the same RomM, a save going round, two played apart, offline.
//! And Continue sync (`romm_states`): a Continue going to a Pocket with the same core, left alone by one with another.
//! And installs sent from RomM's page (`romm_installs`): offered, claimed, downloaded, reported.
//! And BIOS files (`romm_bios`): a made-up firmware file put on RomM, downloaded both ways, never over a file on the card.
//!
//! Needs a RomM with only homebrew and dummy files (never real games), so it is `#[ignore]` and runs by hand:
//! `POCKETUI_ROMM_URL=http://<host>:18080 POCKETUI_ROMM_LOGIN=<user>:<password> cargo test --test romm_server -- --ignored`.
//! The login approves the pairing, as the player does on the phone; it is read from the environment and never printed.

use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::atomic::AtomicBool;
use std::time::{Duration, Instant};

use pocket_ui::romm::{self, Failure, Net, Poll, Progress};
use pocket_ui::romm_net::{Curl, Plain};

fn server() -> Option<(String, String)> {
    Some((std::env::var("POCKETUI_ROMM_URL").ok()?, std::env::var("POCKETUI_ROMM_LOGIN").ok()?))
}

/// What the player does on the phone: RomM's approval, with their login (through curl's stdin, never its arguments).
fn as_player(server: &str, login: &str, method: &str, path: &str, json: &str) -> (u16, String) {
    let mut child = Command::new("curl")
        .args(["-sS", "-w", "\n%{http_code}", "-K", "-"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let cfg = format!(
        "url = \"{server}{path}\"\nrequest = \"{method}\"\nuser = \"{}\"\nheader = \"Content-Type: application/json\"\n{}",
        login.replace('\\', "\\\\").replace('"', "\\\""),
        if json.is_empty() { String::new() } else { format!("data-binary = \"{}\"\n", json.replace('\\', "\\\\").replace('"', "\\\"")) }
    );
    child.stdin.take().unwrap().write_all(cfg.as_bytes()).unwrap();
    let out = String::from_utf8_lossy(&child.wait_with_output().unwrap().stdout).into_owned();
    let (body, code) = out.rsplit_once('\n').unwrap_or(("", &out));
    (code.trim().parse().unwrap_or(0), body.to_string())
}

fn es_systems(dir: &Path) -> std::path::PathBuf {
    let cfg = dir.join("es_systems.cfg");
    let entry = |id: &str, ext: &str| format!("<system><name>{id}</name><fullname>{id}</fullname><path>{}</path><extension>{ext}</extension></system>", dir.join("roms").join(id).display());
    std::fs::write(&cfg, format!("<systemList>{}{}{}{}</systemList>", entry("gb", ".gb .zip"), entry("gba", ".gba .zip"), entry("nes", ".nes .zip"), entry("psx", ".cue .bin .chd .m3u"))).unwrap();
    cfg
}

/// Pairs a fresh identity by the device flow and approves it as the player (everything the Pocket asks for); the token
/// and RomM's device id.
fn pair(net: &dyn Net, server: &str, login: &str, ident: &str) -> (String, Option<String>) {
    let p = romm::device_init(net, server, ident, "pocket-ui test").expect("device flow starts");
    assert_eq!(p.user_code.len(), 8, "{}", p.user_code);
    assert!(p.url.starts_with(server) && p.url.contains(&p.user_code), "the QR code opens RomM's approval page with the code in it");
    assert_eq!(romm::device_poll(net, server, &p.device_code), Poll::Waiting, "not approved yet");
    let (status, _) = as_player(server, login, "POST", "/api/auth/device/approve", &format!(r#"{{"user_code":"{}","approved_scopes":{}}}"#, p.user_code, serde_json::to_string(romm::SCOPES).unwrap()));
    assert_eq!(status, 200, "approved on the phone");
    let until = Instant::now() + Duration::from_secs(30);
    loop {
        match romm::device_poll(net, server, &p.device_code) {
            Poll::Approved { token, device_id, saves } => {
                assert!(saves, "RomM allowed what save sync needs");
                return (token, device_id);
            }
            Poll::Waiting | Poll::SlowDown if Instant::now() < until => std::thread::sleep(Duration::from_secs(1)),
            other => panic!("no token: {other:?}"),
        }
    }
}

#[test]
#[ignore = "needs a RomM test server (POCKETUI_ROMM_URL, POCKETUI_ROMM_LOGIN)"]
fn a_real_romm_pairs_lists_and_downloads() {
    let Some((server, login)) = server() else {
        eprintln!("no POCKETUI_ROMM_URL: skipped");
        return;
    };
    let server = romm::normalize_server(&server).unwrap();
    let dir = tempfile::tempdir().unwrap();
    let curl = Curl::new();
    let plain = Plain::new();
    assert!(romm::heartbeat(&curl, &server).unwrap().starts_with(|c: char| c.is_ascii_digit()));
    assert_eq!(romm::heartbeat(&plain, &server), romm::heartbeat(&curl, &server), "both ways see the same server");

    let ident = format!("test-{}", std::process::id());
    let (token, device_id) = pair(&curl, &server, &login, &ident);
    assert!(device_id.is_some(), "RomM registered this Pocket");
    assert!(!romm::whoami(&plain, &server, &token).unwrap().is_empty());

    let cfg = es_systems(dir.path());
    let systems = pocket_ui::library::all_systems(&cfg).unwrap();
    let cat = romm::fetch_catalog(&plain, &server, &token, &systems, &AtomicBool::new(false)).unwrap();
    assert_eq!(romm::fetch_catalog(&curl, &server, &token, &systems, &AtomicBool::new(false)).unwrap().games, cat.games, "the same list both ways");
    assert!(cat.games.len() >= 3, "{:?}", cat.games);
    let gba = cat.games.iter().find(|e| e.system == "gba").expect("a GBA game");

    // Each game, by curl into one card and by the plain client into another: the same bytes, the size RomM said.
    for (net, card) in [(&curl as &dyn Net, "card-a"), (&plain as &dyn Net, "card-b")] {
        for e in &cat.games {
            let dest = e.path_in(&dir.path().join(card).join(&e.system));
            let p = Progress::default();
            romm::download(net, &server, &token, e, &dest, &p).unwrap_or_else(|f| panic!("{}: {f:?}", e.file));
            let size: u64 = if e.parts.is_empty() { std::fs::metadata(&dest).unwrap().len() } else { e.parts.iter().map(|p| std::fs::metadata(dest.with_file_name(&p.name)).unwrap().len()).sum() };
            assert_eq!(size, e.size, "{}", e.file);
            assert_eq!(p.done.load(std::sync::atomic::Ordering::Relaxed), e.size);
        }
    }
    for e in &cat.games {
        let a = std::fs::read(e.path_in(&dir.path().join("card-a").join(&e.system))).unwrap();
        let b = std::fs::read(e.path_in(&dir.path().join("card-b").join(&e.system))).unwrap();
        assert!(a == b, "{}: curl and the plain client differ", e.file);
    }

    // A download that broke off half way goes on from there, with both.
    let whole = std::fs::read(gba.path_in(&dir.path().join("card-a/gba"))).unwrap();
    for (net, card) in [(&curl as &dyn Net, "card-c"), (&plain as &dyn Net, "card-d")] {
        let sys_dir = dir.path().join(card).join("gba");
        let part = sys_dir.join(romm::PARTS_DIR).join(gba.id.to_string()).join(format!("{}.part", gba.file));
        std::fs::create_dir_all(part.parent().unwrap()).unwrap();
        std::fs::write(&part, &whole[..whole.len() / 2]).unwrap();
        let dest = gba.path_in(&sys_dir);
        romm::download(net, &server, &token, gba, &dest, &Progress::default()).unwrap();
        assert!(std::fs::read(&dest).unwrap() == whole, "resumed into the same bytes ({card})");
    }

    // The cover, when RomM has one: into the cover cache as a PNG.
    let data = dir.path().join("data");
    for e in cat.games.iter().filter(|e| e.cover.is_some()) {
        let shelf = e.path_in(&dir.path().join("card-a").join(&e.system));
        if romm::fetch_cover(&plain, &server, &token, &data, e, &shelf) {
            let png = std::fs::read(pocket_ui::covers::cover_path(&data, &e.system, &shelf)).unwrap();
            assert!(png.starts_with(b"\x89PNG"));
        }
    }

    // The failures, as the player meets them.
    let gone = "http://127.0.0.1:9";
    assert_eq!(romm::heartbeat(&curl, gone), Err(Failure::Unreachable));
    assert_eq!(romm::heartbeat(&plain, gone), Err(Failure::Unreachable));
    assert_eq!(romm::device_init(&plain, gone, &ident, "x"), Err(Failure::Unreachable));
    assert_eq!(romm::download(&curl, gone, &token, gba, &dir.path().join("card-e/gba").join(&gba.file), &Progress::default()), Err(Failure::Unreachable));
    assert_eq!(romm::download(&plain, gone, &token, gba, &dir.path().join("card-f/gba").join(&gba.file), &Progress::default()), Err(Failure::Unreachable));
    assert_eq!(romm::whoami(&curl, &server, "rmm_0000000000000000000000000000000000000000000000000000000000000000"), Err(Failure::SignedOut), "a wrong token");
    assert_eq!(romm::exchange_code(&plain, &server, "00000000"), Err(Failure::BadCode), "a wrong pairing code");
    assert!(matches!(romm::heartbeat(&plain, &format!("{server}/nothing-here")), Err(Failure::NotRomm)), "an address that isn't RomM's API");

    // Unpaired in RomM (the token revoked in its Client API Tokens page): the Pocket is told to pair again. Removing the
    // device alone keeps its token working (RomM 5.4).
    let (status, list) = as_player(&server, &login, "GET", "/api/client-tokens", "");
    assert_eq!(status, 200);
    let tokens: serde_json::Value = serde_json::from_str(&list).unwrap();
    let id = tokens.as_array().unwrap().iter().find(|t| t["device_id"].as_str() == device_id.as_deref()).and_then(|t| t["id"].as_u64()).expect("the pairing's token");
    let (status, _) = as_player(&server, &login, "DELETE", &format!("/api/client-tokens/{id}"), "");
    assert!(matches!(status, 200 | 204), "token revoked: {status}");
    assert_eq!(romm::fetch_catalog(&curl, &server, &token, &systems, &AtomicBool::new(false)), Err(Failure::SignedOut));
    assert_eq!(romm::download(&plain, &server, &token, gba, &dir.path().join("card-g/gba").join(&gba.file), &Progress::default()), Err(Failure::SignedOut));
    let (status, _) = as_player(&server, &login, "DELETE", &format!("/api/devices/{}", device_id.unwrap()), "");
    assert!(matches!(status, 200 | 204), "device removed: {status}");
}

/// One Pocket's save of a game, in a folder of its own (`romm_saves::BackupPlace`: what was there is copied aside first).
struct Pocket {
    data: std::path::PathBuf,
    place: pocket_ui::romm_saves::BackupPlace,
    token: String,
    device: String,
}

impl Pocket {
    fn new(dir: &Path, name: &str, token: String, device: String) -> Pocket {
        let place = pocket_ui::romm_saves::BackupPlace { sram_path: dir.join(name).join("roms/gba/Game.srm"), backups: dir.join(name).join("backups"), states: None };
        Pocket { data: dir.join(name).join("data"), place, token, device }
    }

    fn sync(&self, net: &dyn Net, server: &str, rom: u64) -> pocket_ui::romm_saves::Outcome {
        let gate = pocket_ui::romm_saves::Gate::default();
        let ctx = pocket_ui::romm_saves::Ctx { net, server, token: &self.token, device_id: Some(&self.device), data_dir: &self.data, emulator: "pocket-ui", wanted: &|| true, gate: &gate };
        pocket_ui::romm_saves::sync_game(&ctx, rom, &self.place)
    }

    /// Plays: the save is `bytes`, written `ago` seconds before now (negative: a clock ahead).
    fn play(&self, bytes: &[u8], ago: i64) {
        std::fs::create_dir_all(self.place.sram_path.parent().unwrap()).unwrap();
        std::fs::write(&self.place.sram_path, bytes).unwrap();
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs() as i64;
        let f = std::fs::File::options().write(true).open(&self.place.sram_path).unwrap();
        f.set_modified(std::time::UNIX_EPOCH + Duration::from_secs((now - ago) as u64)).unwrap();
    }

    fn save(&self) -> Vec<u8> {
        std::fs::read(&self.place.sram_path).unwrap()
    }

    fn kept(&self) -> Vec<Vec<u8>> {
        let mut out = Vec::new();
        for day in std::fs::read_dir(self.place.backups.join("romm")).into_iter().flatten().flatten() {
            for f in std::fs::read_dir(day.path()).unwrap().flatten() {
                out.push(std::fs::read(f.path()).unwrap());
            }
        }
        out
    }
}

fn save_bytes(tag: &str) -> Vec<u8> {
    // A GBA-sized save with a mark in it: different runs differ.
    let mut b = vec![0u8; 32 * 1024];
    b[..tag.len()].copy_from_slice(tag.as_bytes());
    b
}

#[test]
#[ignore = "needs a RomM test server (POCKETUI_ROMM_URL, POCKETUI_ROMM_LOGIN)"]
fn saves_go_round_two_pockets_through_a_real_romm() {
    use pocket_ui::romm_saves::Outcome;
    let Some((server, login)) = server() else {
        eprintln!("no POCKETUI_ROMM_URL: skipped");
        return;
    };
    let server = romm::normalize_server(&server).unwrap();
    let dir = tempfile::tempdir().unwrap();
    let (curl, plain) = (Curl::new(), Plain::new());
    // Two Pockets, one talking through curl (Linux), the other through the plain client (Android at home).
    let (ta, da) = pair(&curl, &server, &login, &format!("save-a-{}", std::process::id()));
    let (tb, db) = pair(&plain, &server, &login, &format!("save-b-{}", std::process::id()));
    let (a, b) = (Pocket::new(dir.path(), "a", ta, da.clone().unwrap()), Pocket::new(dir.path(), "b", tb, db.clone().unwrap()));
    let systems = pocket_ui::library::all_systems(&es_systems(dir.path())).unwrap();
    let cat = romm::fetch_catalog(&curl, &server, &a.token, &systems, &AtomicBool::new(false)).unwrap();
    let rom = cat.games.iter().find(|e| e.system == "gba").expect("a GBA game").id;
    let ours_before: Vec<u64> = list(&server, &login, rom).iter().map(|s| s.0).collect();

    // A plays and quits: the save goes up. B starts the game: it comes down, as RomM has it.
    a.play(&save_bytes("A1"), 600);
    // A save RomM had already (an earlier run's) is older: A's wins and RomM keeps the other.
    let first = a.sync(&curl, &server, rom);
    assert!(matches!(first, Outcome::Sent | Outcome::KeptOurs), "{first:?}");
    assert!(matches!(b.sync(&plain, &server, rom), Outcome::Fetched { .. }));
    assert_eq!(b.save(), save_bytes("A1"));
    assert_eq!((a.sync(&curl, &server, rom), b.sync(&plain, &server, rom)), (Outcome::Same, Outcome::Same), "nothing more to do");
    // The upload says when it was played (a label RomM keeps), for the next Pocket that finds two played apart.
    let (_, body) = as_player(&server, &login, "GET", &format!("/api/saves?rom_id={rom}&slot=autosave"), "");
    assert!(body.contains(pocket_ui::romm_saves::PLAYED), "the play time label is on RomM: {}", &body[..body.len().min(300)]);

    // B plays on; A gets it, A's own kept aside.
    b.play(&save_bytes("B2"), 500);
    assert_eq!(b.sync(&plain, &server, rom), Outcome::Sent);
    assert!(matches!(a.sync(&curl, &server, rom), Outcome::Fetched { .. }));
    assert_eq!(a.save(), save_bytes("B2"));
    assert_eq!(a.kept(), vec![save_bytes("A1")]);

    // Played apart, both after B2: A 400 s ago, B 300 s ago. A goes first; B's is newer and wins; A's run stays on RomM
    // as an older version (and on B); A then takes B's and keeps its own aside. Nothing is lost.
    a.play(&save_bytes("A3"), 400);
    b.play(&save_bytes("B3"), 300);
    assert_eq!(a.sync(&curl, &server, rom), Outcome::Sent);
    assert_eq!(b.sync(&plain, &server, rom), Outcome::KeptOurs);
    assert!(matches!(a.sync(&curl, &server, rom), Outcome::Fetched { .. }));
    assert_eq!(a.save(), save_bytes("B3"));
    assert!(a.kept().contains(&save_bytes("A3")));
    let hashes: Vec<String> = list(&server, &login, rom).into_iter().map(|s| s.1).collect();
    for kept in ["A1", "B2", "A3", "B3"] {
        assert!(hashes.contains(&pocket_ui::md5::hex(&save_bytes(kept))), "RomM keeps {kept}: {hashes:?}");
    }

    // RomM is gone: the save waits; back, it goes up.
    a.play(&save_bytes("A4"), 10);
    assert_eq!(a.sync(&curl, "http://127.0.0.1:9", rom), Outcome::Waiting(Failure::Unreachable));
    assert_eq!(pocket_ui::romm_saves::Book::load(&a.data).waiting(), vec![rom]);
    assert_eq!(a.sync(&curl, &server, rom), Outcome::Sent);
    assert!(matches!(b.sync(&plain, &server, rom), Outcome::Fetched { .. }));
    assert_eq!(b.save(), save_bytes("A4"));

    // Both offline after A4 (their clocks say 2 h and 3 h from now): A comes back first and uploads now. B played last:
    // B's stays (RomM's own time would call A's newer, the label says when A played).
    a.play(&save_bytes("A6"), -2 * 3600);
    b.play(&save_bytes("B6"), -3 * 3600);
    assert_eq!(a.sync(&curl, &server, rom), Outcome::Sent);
    assert_eq!(b.sync(&plain, &server, rom), Outcome::KeptOurs);
    assert_eq!(b.save(), save_bytes("B6"));
    assert!(matches!(a.sync(&curl, &server, rom), Outcome::Fetched { .. }));
    assert_eq!(a.save(), save_bytes("B6"));

    // A Pocket paired before save sync (read only) is refused by RomM, and says so (never a silent loss).
    let (ro_token, ro_device) = {
        let p = romm::device_init(&curl, &server, &format!("save-ro-{}", std::process::id()), "pocket-ui test").unwrap();
        let (status, _) = as_player(&server, &login, "POST", "/api/auth/device/approve", &format!(r#"{{"user_code":"{}","approved_scopes":["me.read","roms.read","platforms.read","assets.read"]}}"#, p.user_code));
        assert_eq!(status, 200);
        loop {
            match romm::device_poll(&curl, &server, &p.device_code) {
                Poll::Approved { token, device_id, saves } => {
                    assert!(!saves, "approved to read only");
                    break (token, device_id);
                }
                _ => std::thread::sleep(Duration::from_secs(1)),
            }
        }
    };
    // A game RomM has no save of yet: the read-only Pocket's upload is refused.
    let gb = cat.games.iter().find(|e| e.system == "gb").expect("a Game Boy game").id;
    let ro = Pocket::new(dir.path(), "ro", ro_token, "none".into());
    ro.play(&save_bytes("RO"), 5);
    assert!(matches!(ro.sync(&curl, &server, gb), Outcome::Waiting(Failure::NoAccess | Failure::SignedOut | Failure::Server(_))));
    assert_eq!(ro.save(), save_bytes("RO"));
    assert!(list(&server, &login, gb).is_empty(), "nothing reached RomM");

    // Tidy the server: this run's saves go, the test pairings' tokens and devices too.
    let ids: Vec<u64> = list(&server, &login, rom).into_iter().map(|s| s.0).filter(|id| !ours_before.contains(id)).collect();
    let (status, _) = as_player(&server, &login, "POST", "/api/saves/delete", &format!(r#"{{"saves":{ids:?}}}"#));
    assert!(matches!(status, 200 | 204), "saves removed: {status}");
    let devices: Vec<String> = [da, db, ro_device].into_iter().flatten().collect();
    let (_, tokens) = as_player(&server, &login, "GET", "/api/client-tokens", "");
    let tokens: serde_json::Value = serde_json::from_str(&tokens).unwrap_or_default();
    for t in tokens.as_array().into_iter().flatten().filter(|t| t["device_id"].as_str().is_some_and(|d| devices.iter().any(|x| x == d))) {
        as_player(&server, &login, "DELETE", &format!("/api/client-tokens/{}", t["id"]), "");
    }
    for d in devices {
        as_player(&server, &login, "DELETE", &format!("/api/devices/{d}"), "");
    }
}

/// Where a Pocket's core keeps the test game's Continue (a Game Boy Advance game: its maker noted beside it).
fn moments(dir: &Path, name: &str, core: &str) -> pocket_ui::romm_states::Moments {
    let rom = dir.join(name).join("roms/gba/Game.gba");
    std::fs::create_dir_all(rom.parent().unwrap()).unwrap();
    std::fs::write(&rom, b"the same homebrew cartridge everywhere").unwrap();
    let base = pocket_ui::frozen_phone::namespace(&dir.join(name).join("states/gba/Game"), core);
    pocket_ui::romm_states::Moments { base, rom, mark_beside: true }
}

/// Quit with `core`: the Continue is the moment `raw`, written `ago` seconds before now, its maker beside it.
fn quit(m: &pocket_ui::romm_states::Moments, core: &str, raw: &[u8], ago: u64) {
    let auto = m.auto();
    std::fs::create_dir_all(auto.parent().unwrap()).unwrap();
    pocket_ui::frozen_phone::write_mark(&m.base, &pocket_ui::frozen::Mark::new("pocket-core", core, &m.rom, None).unwrap());
    pocket_ui::state_file::lay_out(&auto, raw).unwrap();
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs();
    std::fs::File::options().write(true).open(&auto).unwrap().set_modified(std::time::UNIX_EPOCH + Duration::from_secs(now - ago)).unwrap();
}

fn moment(tag: &str) -> Vec<u8> {
    let mut raw = format!("gpSP moment {tag} ").into_bytes();
    raw.extend((0..400 * 1024u32).map(|i| (i % 253) as u8));
    raw
}

/// Every state of `rom` on RomM, seen as the player: (id, file name, emulator, labels).
fn states(server: &str, login: &str, rom: u64) -> Vec<(u64, String, String, Vec<String>)> {
    let (status, body) = as_player(server, login, "GET", &format!("/api/states?rom_id={rom}"), "");
    assert_eq!(status, 200);
    let v: serde_json::Value = serde_json::from_str(&body).unwrap();
    v.as_array()
        .unwrap()
        .iter()
        .map(|s| {
            let labels = s["labels"].as_array().into_iter().flatten().filter_map(|l| l.as_str().map(str::to_string)).collect();
            (s["id"].as_u64().unwrap(), s["file_name"].as_str().unwrap_or_default().to_string(), s["emulator"].as_str().unwrap_or_default().to_string(), labels)
        })
        .collect()
}

#[test]
#[ignore = "needs a RomM test server (POCKETUI_ROMM_URL, POCKETUI_ROMM_LOGIN)"]
fn a_continue_goes_round_with_its_core_through_a_real_romm() {
    use pocket_ui::romm_saves::Outcome;
    use pocket_ui::romm_states::{self as st, Down, Skip, Up};
    let Some((server, login)) = server() else {
        eprintln!("no POCKETUI_ROMM_URL: skipped");
        return;
    };
    let server = romm::normalize_server(&server).unwrap();
    let dir = tempfile::tempdir().unwrap();
    let (curl, plain) = (Curl::new(), Plain::new());
    // A and C talk through curl (Linux), B through the plain client (Android at home).
    let pid = std::process::id();
    let (ta, da) = pair(&curl, &server, &login, &format!("state-a-{pid}"));
    let (tb, db) = pair(&plain, &server, &login, &format!("state-b-{pid}"));
    let (tc, dc) = pair(&curl, &server, &login, &format!("state-c-{pid}"));
    let a = Pocket::new(dir.path(), "a", ta, da.clone().unwrap());
    let b = Pocket::new(dir.path(), "b", tb, db.clone().unwrap());
    let c = Pocket::new(dir.path(), "c", tc, dc.clone().unwrap());
    let systems = pocket_ui::library::all_systems(&es_systems(dir.path())).unwrap();
    let cat = romm::fetch_catalog(&curl, &server, &a.token, &systems, &AtomicBool::new(false)).unwrap();
    let rom = cat.games.iter().find(|e| e.system == "gba").expect("a GBA game").id;
    let saves_before: Vec<u64> = list(&server, &login, rom).iter().map(|s| s.0).collect();
    let states_before: Vec<u64> = states(&server, &login, rom).iter().map(|s| s.0).collect();
    let gate = pocket_ui::romm_saves::Gate::default();
    let ctx = |p: &Pocket, net: &dyn Net, f: &mut dyn FnMut(&pocket_ui::romm_saves::Ctx)| {
        let ctx = pocket_ui::romm_saves::Ctx { net, server: &server, token: &p.token, device_id: Some(&p.device), data_dir: &p.data, emulator: "pocket-ui", wanted: &|| true, gate: &gate };
        f(&ctx)
    };
    let save_of = |p: &Pocket| st::save_word(Some(&p.save()));
    let now = || std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs();

    // A plays on gpSP and quits: its in-game save goes up, then its Continue.
    a.play(&save_bytes(&format!("S1-{pid}")), 600);
    let first = a.sync(&curl, &server, rom);
    assert!(matches!(first, Outcome::Sent | Outcome::KeptOurs | Outcome::KeptTheirs { .. }), "{first:?}");
    let am = moments(dir.path(), "a", "gpsp");
    quit(&am, "gpsp", &moment("A1"), 500);
    assert!(st::note_session(&a.data, rom, "gpsp", &am, now() - 600), "the session kept a Continue");
    let mut up = Up::Nothing;
    ctx(&a, &curl, &mut |x| up = st::send_pending(x, rom, &|k| Some(moments(dir.path(), "a", k)), &save_of(&a), true));
    assert_eq!(up, Up::Sent);
    let on_romm = states(&server, &login, rom);
    let ours = on_romm.iter().find(|s| s.1 == st::file_name("gpsp")).expect("the Continue is on RomM");
    assert_eq!(ours.2, "gpsp", "RomM keeps its core as the emulator");
    let a_bytes = std::fs::read(am.auto()).unwrap();
    assert!(ours.3.contains(&format!("{}{}", st::STATE_MD5, pocket_ui::md5::hex(&a_bytes))), "{:?}", ours.3);

    // B plays the game on gpSP too: its save comes, then the Continue, byte for byte, and B starts in A's moment.
    assert!(matches!(b.sync(&plain, &server, rom), Outcome::Fetched { .. }));
    let bm = moments(dir.path(), "b", "gpsp");
    let mut down = Down::Same;
    ctx(&b, &plain, &mut |x| down = st::before_start(x, rom, "gpsp", &bm, None, &save_of(&b), &AtomicBool::new(false)));
    assert_eq!(down, Down::Came);
    assert_eq!(std::fs::read(bm.auto()).unwrap(), a_bytes, "byte for byte A's Continue");
    assert_eq!(pocket_ui::state_file::read(&bm.auto()).unwrap(), moment("A1"));
    assert_eq!(pocket_ui::frozen_phone::read_mark(&bm.base).map(|m| m.core), Some("gpsp".into()), "B's start knows gpSP made it");

    // C plays it on armGBA and has a moment of its own there: gpSP's is left on RomM, C's stays as it is.
    assert!(matches!(c.sync(&curl, &server, rom), Outcome::Fetched { .. }));
    let cm = moments(dir.path(), "c", "armgba");
    quit(&cm, "armgba", &moment("C on armGBA"), 100);
    let c_before = std::fs::read(cm.auto()).unwrap();
    ctx(&c, &curl, &mut |x| down = st::before_start(x, rom, "armgba", &cm, None, &save_of(&c), &AtomicBool::new(false)));
    assert!(matches!(&down, Down::Skipped(Skip::NoneForCore { others }) if others.contains(&"gpsp".to_string())), "{down:?}");
    assert_eq!(std::fs::read(cm.auto()).unwrap(), c_before, "C's own Continue untouched");

    // B plays on and quits: its save and Continue go up (RomM keeps one Continue per core); A takes both, and A's own
    // Continue is its Previous quit.
    b.play(&save_bytes(&format!("S2-{pid}")), 300);
    assert_eq!(b.sync(&plain, &server, rom), Outcome::Sent);
    quit(&bm, "gpsp", &moment("B2"), 200);
    assert!(st::note_session(&b.data, rom, "gpsp", &bm, now() - 300));
    ctx(&b, &plain, &mut |x| up = st::send_pending(x, rom, &|k| Some(moments(dir.path(), "b", k)), &save_of(&b), true));
    assert_eq!(up, Up::Sent);
    assert_eq!(states(&server, &login, rom).iter().filter(|s| s.1 == st::file_name("gpsp")).count(), 1, "one Continue per core");
    assert!(matches!(a.sync(&curl, &server, rom), Outcome::Fetched { .. }));
    ctx(&a, &curl, &mut |x| down = st::before_start(x, rom, "gpsp", &am, None, &save_of(&a), &AtomicBool::new(false)));
    assert_eq!(down, Down::Came);
    assert_eq!(pocket_ui::state_file::read(&am.auto()).unwrap(), moment("B2"));
    assert_eq!(pocket_ui::state_file::read(&pocket_ui::slots::prev_path(&am.auto())).unwrap(), moment("A1"), "A's own moment under Load");
    // And again: nothing new, nothing comes.
    ctx(&a, &curl, &mut |x| down = st::before_start(x, rom, "gpsp", &am, None, &save_of(&a), &AtomicBool::new(false)));
    assert_eq!(down, Down::Same);

    // Tidy the server: this run's states and saves go, the test pairings' tokens and devices too.
    let ids: Vec<u64> = states(&server, &login, rom).into_iter().map(|s| s.0).filter(|id| !states_before.contains(id)).collect();
    let (status, _) = as_player(&server, &login, "POST", "/api/states/delete", &format!(r#"{{"states":{ids:?}}}"#));
    assert!(matches!(status, 200 | 204), "states removed: {status}");
    let ids: Vec<u64> = list(&server, &login, rom).into_iter().map(|s| s.0).filter(|id| !saves_before.contains(id)).collect();
    let (status, _) = as_player(&server, &login, "POST", "/api/saves/delete", &format!(r#"{{"saves":{ids:?}}}"#));
    assert!(matches!(status, 200 | 204), "saves removed: {status}");
    let devices: Vec<String> = [da, db, dc].into_iter().flatten().collect();
    let (_, tokens) = as_player(&server, &login, "GET", "/api/client-tokens", "");
    let tokens: serde_json::Value = serde_json::from_str(&tokens).unwrap_or_default();
    for t in tokens.as_array().into_iter().flatten().filter(|t| t["device_id"].as_str().is_some_and(|d| devices.iter().any(|x| x == d))) {
        as_player(&server, &login, "DELETE", &format!("/api/client-tokens/{}", t["id"]), "");
    }
    for d in devices {
        as_player(&server, &login, "DELETE", &format!("/api/devices/{d}"), "");
    }
}

/// RomM's page sends a game to the Pocket (`romm_installs`): the Pocket offers itself, RomM queues the install, a pass
/// claims it, downloads it into its system folder and reports it done, through curl and through the plain client. A game
/// already there is reported as such, and a request RomM can't queue for a device without the flag is refused.
#[test]
#[ignore = "needs a RomM test server (POCKETUI_ROMM_URL, POCKETUI_ROMM_LOGIN)"]
fn a_game_sent_from_a_real_romms_page_lands_and_romm_hears_how_it_went() {
    use pocket_ui::romm_installs::{self, After, Asker, Now, Step};
    let Some((server, login)) = server() else {
        eprintln!("no POCKETUI_ROMM_URL: skipped");
        return;
    };
    let server = romm::normalize_server(&server).unwrap();
    let dir = tempfile::tempdir().unwrap();
    let curl = Curl::new();
    let plain = Plain::new();
    let (token, device_id) = pair(&curl, &server, &login, &format!("install-{}", std::process::id()));
    let device_id = device_id.expect("RomM registered this Pocket");
    let systems = pocket_ui::library::all_systems(&es_systems(dir.path())).unwrap();
    let cat = romm::fetch_catalog(&curl, &server, &token, &systems, &AtomicBool::new(false)).unwrap();
    let gba = cat.games.iter().find(|e| e.system == "gba").expect("a GBA game").clone();
    let queue = || as_player(&server, &login, "POST", &format!("/api/devices/{device_id}/installs"), &format!(r#"{{"rom_id":{}}}"#, gba.id));
    let device = || serde_json::from_str::<serde_json::Value>(&as_player(&server, &login, "GET", &format!("/api/devices/{device_id}"), "").1).unwrap();

    // A fresh pairing isn't offered yet: RomM refuses to queue.
    assert_eq!(queue().0, 400, "a device without the flag");
    let quiet = Now { paired: true, online: true, ..Now::default() };
    let tick = |asker: &mut Asker, net: &dyn Net, card: &Path| -> After {
        let (mut job, progress) = asker.begin(&quiet, &server, &token, &device_id, None).expect("a quiet moment");
        job.systems = pocket_ui::library::all_systems(&es_systems(card)).unwrap();
        let pass = romm_installs::pass(net, &job, &progress);
        assert!(!matches!(pass.step, Step::Off(_) | Step::Wait(_)), "{:?}", pass.step);
        asker.ended(pass)
    };

    // The first pass offers the Pocket (the flag kept by RomM) and claims nothing; RomM shows it online.
    let mut asker = Asker::default();
    let card_a = dir.path().join("card-a");
    std::fs::create_dir_all(&card_a).unwrap();
    assert_eq!(tick(&mut asker, &curl, &card_a), After::default());
    assert_eq!(device()["capabilities"][romm_installs::CAPABILITY], true);
    let (_, online) = as_player(&server, &login, "GET", "/api/devices/online", "");
    assert!(online.contains(&device_id), "a claim shows the Pocket online: {online}");

    // Sent from RomM's page: the next pass installs it and RomM hears it is done. Through curl, then the plain client.
    let card_b = dir.path().join("card-b");
    std::fs::create_dir_all(&card_b).unwrap();
    let mut whole = Vec::new();
    for (net, card) in [(&curl as &dyn Net, &card_a), (&plain as &dyn Net, &card_b)] {
        let (status, body) = queue();
        assert_eq!(status, 201, "{body}");
        let request = serde_json::from_str::<serde_json::Value>(&body).unwrap()["id"].as_str().unwrap().to_string();
        let after = tick(&mut asker, net, card);
        let landed = after.landed.expect("the game landed");
        assert_eq!(landed.path, gba.path_in(&card.join("roms/gba")));
        let bytes = std::fs::read(&landed.path).unwrap();
        assert_eq!(bytes.len() as u64, gba.size);
        assert!(!card.join("roms/gba").join(romm::PARTS_DIR).exists(), "nothing left behind");
        assert_eq!(after.line.as_deref(), Some(format!("Installed from RomM · {}", gba.name).as_str()));
        let (_, left) = as_player(&server, &login, "GET", &format!("/api/devices/{device_id}/installs"), "");
        assert!(!left.contains(&request), "the request ended on RomM: {left}");
        if whole.is_empty() {
            whole = bytes;
        } else {
            assert!(bytes == whole, "curl and the plain client got the same bytes");
        }
    }

    // Sent again: the game is there, RomM hears so, the file stays.
    assert_eq!(queue().0, 201);
    let after = tick(&mut asker, &curl, &card_a);
    assert!(after.landed.is_none() && after.line.is_none(), "{after:?}");
    assert_eq!(std::fs::read(gba.path_in(&card_a.join("roms/gba"))).unwrap(), whole);
    let (_, left) = as_player(&server, &login, "GET", &format!("/api/devices/{device_id}/installs"), "");
    assert_eq!(left.trim(), "[]", "every request ended");

    // Tidy the server: the test pairing's token and device.
    let (_, tokens) = as_player(&server, &login, "GET", "/api/client-tokens", "");
    let tokens: serde_json::Value = serde_json::from_str(&tokens).unwrap_or_default();
    for t in tokens.as_array().into_iter().flatten().filter(|t| t["device_id"].as_str() == Some(device_id.as_str())) {
        as_player(&server, &login, "DELETE", &format!("/api/client-tokens/{}", t["id"]), "");
    }
    let (status, _) = as_player(&server, &login, "DELETE", &format!("/api/devices/{device_id}"), "");
    assert!(matches!(status, 200 | 204), "device removed: {status}");
}

/// Every save of `rom` in the slot, as (id, MD5), seen as the player.
fn list(server: &str, login: &str, rom: u64) -> Vec<(u64, String)> {
    let (status, body) = as_player(server, login, "GET", &format!("/api/saves?rom_id={rom}&slot=autosave"), "");
    assert_eq!(status, 200);
    let v: serde_json::Value = serde_json::from_str(&body).unwrap();
    v.as_array().unwrap().iter().map(|s| (s["id"].as_u64().unwrap(), s["content_hash"].as_str().unwrap_or_default().to_string())).collect()
}

/// RomM's firmware upload as the server's owner does it (`POST /api/firmware?platform_id=`, multipart `files`), the login
/// through curl's stdin.
fn upload_firmware(server: &str, login: &str, platform: u64, file: &Path) -> (u16, String) {
    let mut child = Command::new("curl")
        .args(["-sS", "-w", "\n%{http_code}", "-K", "-"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let cfg = format!(
        "url = \"{server}/api/firmware?platform_id={platform}\"\nuser = \"{}\"\nform = \"files=@{}\"\n",
        login.replace('\\', "\\\\").replace('"', "\\\""),
        file.display()
    );
    child.stdin.take().unwrap().write_all(cfg.as_bytes()).unwrap();
    let out = String::from_utf8_lossy(&child.wait_with_output().unwrap().stdout).into_owned();
    let (body, code) = out.rsplit_once('\n').unwrap_or(("", &out));
    (code.trim().parse().unwrap_or(0), body.to_string())
}

/// Takes the test's firmware, tokens and devices off the server again, also when an assertion failed.
struct Tidy<'a> {
    server: &'a str,
    login: &'a str,
    firmware: Vec<u64>,
    devices: Vec<String>,
}

impl Drop for Tidy<'_> {
    fn drop(&mut self) {
        if !self.firmware.is_empty() {
            let ids = format!("{:?}", self.firmware);
            as_player(self.server, self.login, "POST", "/api/firmware/delete", &format!(r#"{{"firmware":{ids},"delete_from_fs":{ids}}}"#));
        }
        let (_, tokens) = as_player(self.server, self.login, "GET", "/api/client-tokens", "");
        let tokens: serde_json::Value = serde_json::from_str(&tokens).unwrap_or_default();
        for t in tokens.as_array().into_iter().flatten().filter(|t| t["device_id"].as_str().is_some_and(|d| self.devices.iter().any(|x| x == d))) {
            as_player(self.server, self.login, "DELETE", &format!("/api/client-tokens/{}", t["id"]), "");
        }
        for d in &self.devices {
            as_player(self.server, self.login, "DELETE", &format!("/api/devices/{d}"), "");
        }
    }
}

/// BIOS files from a real RomM: a made-up file (never a real BIOS) put on RomM for the Game Boy Advance comes to a Pocket
/// paired by QR code, through curl and through the plain-HTTP client, with the same bytes; a file of that name on the card
/// stays as it is; a game's first download asks once per system; a pairing RomM didn't allow `firmware.read` is refused and
/// told to pair again.
#[test]
#[ignore = "needs a RomM test server (POCKETUI_ROMM_URL, POCKETUI_ROMM_LOGIN)"]
fn bios_files_come_from_a_real_romm() {
    let Some((server, login)) = server() else {
        eprintln!("no POCKETUI_ROMM_URL: skipped");
        return;
    };
    use pocket_ui::romm_bios;
    let dir = tempfile::tempdir().unwrap();
    let systems = pocket_ui::library::all_systems(&es_systems(dir.path())).unwrap();
    let (status, body) = as_player(&server, &login, "GET", "/api/platforms", "");
    assert_eq!(status, 200);
    let platforms: serde_json::Value = serde_json::from_str(&body).unwrap();
    let gba = platforms.as_array().unwrap().iter().find(|p| p["slug"] == "gba").and_then(|p| p["id"].as_u64()).expect("a Game Boy Advance platform");
    let name = format!("pocket-ui-test-{}.bin", std::process::id());
    let bytes: Vec<u8> = (0..16_384u32).map(|i| (i * 31 % 251) as u8).collect();
    let file = dir.path().join(&name);
    std::fs::write(&file, &bytes).unwrap();
    let mut tidy = Tidy { server: &server, login: &login, firmware: Vec::new(), devices: Vec::new() };
    let (status, body) = upload_firmware(&server, &login, gba, &file);
    assert_eq!(status, 200, "{body}");
    let added: serde_json::Value = serde_json::from_str(&body).unwrap();
    tidy.firmware.extend(added["firmware"].as_array().into_iter().flatten().filter(|f| f["file_name"] == name.as_str()).filter_map(|f| f["id"].as_u64()));
    assert_eq!(tidy.firmware.len(), 1, "RomM keeps the file: {body}");

    let (curl, plain) = (Curl::new(), Plain::new());
    let (token, device_id) = pair(&curl, &server, &login, &format!("bios-{}", std::process::id()));
    tidy.devices.extend(device_id);
    for (label, net) in [("curl", &curl as &dyn Net), ("plain", &plain as &dyn Net)] {
        let (data, bios) = (dir.path().join(format!("data-{label}")), dir.path().join(format!("bios-{label}")));
        let r = romm_bios::fetch_missing(net, &server, &token, &data, &systems, None, &[bios.clone()], &AtomicBool::new(false), &|_, _| {}).expect("RomM's BIOS files");
        assert!(r.downloaded.iter().any(|p| p.as_os_str() == name.as_str()), "{label}: {r:?}");
        assert_eq!(std::fs::read(bios.join(&name)).unwrap(), bytes, "{label}: RomM's bytes");
        assert!(!bios.join(romm::PARTS_DIR).exists(), "{label}: no part left");
        // The player's own file of that name stays.
        std::fs::write(bios.join(&name), b"the player's own").unwrap();
        let again = romm_bios::fetch_missing(net, &server, &token, &data, &systems, None, &[bios.clone()], &AtomicBool::new(false), &|_, _| {}).unwrap();
        assert!(again.downloaded.is_empty() && again.already >= 1, "{label}: {again:?}");
        assert_eq!(std::fs::read(bios.join(&name)).unwrap(), b"the player's own", "{label}: never replaced");
    }
    // A game's first download of the Game Boy Advance brings it, once.
    let (data, bios) = (dir.path().join("data-first"), dir.path().join("bios-first"));
    let first = romm_bios::after_first_download(&plain, &server, &token, &data, &systems, "gba", &[bios.clone()], &AtomicBool::new(false));
    assert!(matches!(&first, Some(Ok(r)) if r.downloaded.iter().any(|p| p.as_os_str() == name.as_str())), "{first:?}");
    assert!(romm_bios::after_first_download(&plain, &server, &token, &data, &systems, "gba", &[bios.clone()], &AtomicBool::new(false)).is_none(), "once per system");

    // A pairing approved without `firmware.read` (as one made before it was asked for): refused, "Pair again".
    let read_only: Vec<&str> = romm::SCOPES.iter().copied().filter(|s| *s != romm_bios::SCOPE).collect();
    let p = romm::device_init(&curl, &server, &format!("bios-ro-{}", std::process::id()), "pocket-ui test").unwrap();
    let (status, _) = as_player(&server, &login, "POST", "/api/auth/device/approve", &format!(r#"{{"user_code":"{}","approved_scopes":{}}}"#, p.user_code, serde_json::to_string(&read_only).unwrap()));
    assert_eq!(status, 200);
    let ro_token = loop {
        match romm::device_poll(&curl, &server, &p.device_code) {
            Poll::Approved { token, device_id, .. } => {
                tidy.devices.extend(device_id);
                break token;
            }
            _ => std::thread::sleep(Duration::from_secs(1)),
        }
    };
    let (data, bios) = (dir.path().join("data-ro"), dir.path().join("bios-ro"));
    let refused = romm_bios::fetch_missing(&plain, &server, &ro_token, &data, &systems, None, &[bios.clone()], &AtomicBool::new(false), &|_, _| {});
    assert_eq!(refused, Err(Failure::NoAccess));
    assert_eq!(romm_bios::words(&refused), [romm_bios::REFUSED]);
    assert!(romm_bios::state(&data).refused && !bios.exists());
    drop(tidy);
    let (_, left) = as_player(&server, &login, "GET", "/api/firmware", "");
    assert!(!left.contains(&name), "the test's firmware is gone again");
}
