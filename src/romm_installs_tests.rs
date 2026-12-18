//! `romm_installs`' tests: a made-up RomM that keeps its install requests as RomM does (pending, taken by a claim, ended
//! by a report), answers its device record and serves files, so each way an install can go is a plain test. The same
//! flow against a real RomM: tests/romm_server.rs.

use super::*;
use crate::romm::{Answer, Fetched};
use crate::testutil::TestDir;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;

const S: &str = "http://romm.test:8080";
const TOKEN: &str = "example_token_0123456789abcdef";
const DEVICE: &str = "d-1";

/// A RomM with installs (or an older one without: `installs: false`).
struct Server {
    installs: bool,
    /// The device record's flags.
    caps: Mutex<HashMap<String, bool>>,
    /// Requests: (id, rom id, taken).
    requests: Mutex<Vec<(String, u64, bool)>>,
    /// Ended requests: (id, the report's body).
    reports: Mutex<Vec<(String, serde_json::Value)>>,
    /// `GET /api/roms/{id}` answers.
    roms: HashMap<u64, String>,
    files: HashMap<String, Vec<u8>>,
    /// `fetch` stops after this many bytes (Wi-Fi gone part way).
    break_after: Option<u64>,
    /// `fetch` sees this set part way (a game started): it stops there.
    game_starts_at: Option<(u64, Arc<Progress>)>,
    /// The size RomM claims for a file differs from what it serves.
    calls: Mutex<Vec<(String, String)>>,
}

impl Server {
    fn new() -> Server {
        let gba = r#"{"id":20,"fs_name":"Attack on Voxelburg.gba","name":"Attack on Voxelburg","fs_size_bytes":6,"has_multiple_files":false,
            "missing_from_fs":false,"platform_slug":"gba","platform_fs_slug":"gba","platform_display_name":"Game Boy Advance",
            "files":[{"id":7,"file_name":"Attack on Voxelburg.gba","file_path":"roms/gba","file_size_bytes":6,"md5_hash":"0123456789abcdef0123456789abcdef"}]}"#;
        let ps5 = r#"{"id":50,"fs_name":"Big Game.pkg","name":"Big Game","fs_size_bytes":9,"has_multiple_files":false,
            "platform_slug":"ps5","platform_fs_slug":"ps5","platform_display_name":"PlayStation 5","files":[]}"#;
        Server {
            installs: true,
            caps: Mutex::new([("other_flag".to_string(), true)].into_iter().collect()),
            requests: Mutex::new(Vec::new()),
            reports: Mutex::new(Vec::new()),
            roms: [(20, gba.to_string()), (50, ps5.to_string())].into_iter().collect(),
            files: [(format!("{S}/api/roms/20/content/Attack%20on%20Voxelburg.gba"), b"VOXELS".to_vec())].into_iter().collect(),
            break_after: None,
            game_starts_at: None,
            calls: Mutex::new(Vec::new()),
        }
    }

    fn old() -> Server {
        Server { installs: false, ..Server::new() }
    }

    fn queue(self, id: &str, rom: u64) -> Server {
        self.requests.lock().unwrap().push((id.into(), rom, false));
        self
    }

    fn asked(&self, method: &str, tail: &str) -> usize {
        self.calls.lock().unwrap().iter().filter(|(m, u)| m == method && u.contains(tail)).count()
    }

    fn report_of(&self, id: &str) -> Option<serde_json::Value> {
        self.reports.lock().unwrap().iter().find(|(i, _)| i == id).map(|(_, v)| v.clone())
    }
}

fn json(status: u16, v: serde_json::Value) -> Answer {
    Answer { status, body: v.to_string().into_bytes() }
}

impl Net for Server {
    fn call(&self, method: &str, url: &str, token: Option<&str>, body: Option<&str>) -> Answer {
        self.calls.lock().unwrap().push((method.into(), url.into()));
        assert_eq!(token, Some(TOKEN));
        let not_found = Answer { status: 404, body: br#"{"detail":"Not Found"}"#.to_vec() };
        let device = format!("{S}/api/devices/{DEVICE}");
        if url == device {
            return match method {
                "GET" => json(200, serde_json::json!({ "id": DEVICE, "capabilities": *self.caps.lock().unwrap() })),
                "PUT" => {
                    let v: serde_json::Value = serde_json::from_str(body.unwrap()).unwrap();
                    // An older RomM ignores a field it doesn't know.
                    if self.installs {
                        *self.caps.lock().unwrap() = serde_json::from_value(v["capabilities"].clone()).unwrap();
                    }
                    json(200, serde_json::json!({ "id": DEVICE }))
                }
                _ => not_found,
            };
        }
        if let Some(tail) = url.strip_prefix(&format!("{device}/installs")) {
            if !self.installs {
                return if method == "POST" { Answer { status: 405, body: br#"{"detail":"Method Not Allowed"}"#.to_vec() } } else { not_found };
            }
            let mut reqs = self.requests.lock().unwrap();
            let schema = |(id, rom, taken): &(String, u64, bool)| serde_json::json!({ "id": id, "user_id": 1, "device_id": DEVICE, "rom_id": rom, "file_ids": [7], "status": if *taken { "taken" } else { "pending" }, "reason": null, "created_at": "2026-12-08T10:00:00Z", "updated_at": "2026-12-08T10:00:00Z" });
            if tail == "/claim" && method == "POST" {
                reqs.iter_mut().for_each(|r| r.2 = true);
                return json(200, serde_json::Value::Array(reqs.iter().map(schema).collect()));
            }
            if let (Some(id), "PUT") = (tail.strip_prefix('/'), method) {
                let Some(i) = reqs.iter().position(|r| r.0 == id) else { return not_found };
                if !reqs[i].2 {
                    return json(409, serde_json::json!({ "detail": "Cannot move a pending request" }));
                }
                let v: serde_json::Value = serde_json::from_str(body.unwrap()).unwrap();
                let ended = reqs.remove(i);
                self.reports.lock().unwrap().push((ended.0.clone(), v));
                return json(200, schema(&ended));
            }
            return not_found;
        }
        if let Some(id) = url.strip_prefix(&format!("{S}/api/roms/")).and_then(|t| t.parse::<u64>().ok()) {
            return self.roms.get(&id).map_or(not_found, |r| Answer { status: 200, body: r.as_bytes().to_vec() });
        }
        not_found
    }

    fn fetch(&self, url: &str, token: &str, part: &Path, _size: u64, stop: &AtomicBool, progress: &(dyn Fn(u64) + Sync)) -> Fetched {
        assert_eq!(token, TOKEN);
        let Some(bytes) = self.files.get(url) else { return Fetched::Status(404) };
        let have = std::fs::metadata(part).map_or(0, |m| m.len());
        let mut end = self.break_after.map_or(bytes.len() as u64, |b| (have + b).min(bytes.len() as u64));
        if let Some((at, p)) = &self.game_starts_at {
            end = end.min(have.max(*at));
            p.stop.store(true, Ordering::Relaxed);
        }
        let mut f = std::fs::OpenOptions::new().create(true).append(true).open(part).unwrap();
        std::io::Write::write_all(&mut f, &bytes[have as usize..end as usize]).unwrap();
        progress(end);
        if stop.load(Ordering::Relaxed) && end < bytes.len() as u64 {
            return Fetched::Stopped;
        }
        if end < bytes.len() as u64 { Fetched::Broke } else { Fetched::Done }
    }
}

/// The card's systems as the library reads them (`es_systems.cfg`): Game Boy and Game Boy Advance in `<root>/roms/`.
fn systems(root: &Path) -> Vec<SysInfo> {
    let cfg = root.join("es_systems.cfg");
    if !cfg.exists() {
        let roms = root.join("roms");
        let entry = |id: &str, ext: &str| format!("<system><name>{id}</name><fullname>{id}</fullname><path>{}</path><extension>{ext}</extension></system>", roms.join(id).display());
        std::fs::write(&cfg, format!("<systemList>{}{}</systemList>", entry("gba", ".gba .zip"), entry("gb", ".gb"))).unwrap();
    }
    crate::library::all_systems(&cfg).unwrap()
}

/// The shelf's games of a system, as the library's scan finds them.
fn shelf(root: &Path, system: &str) -> Vec<crate::library::Game> {
    let shown = crate::library::load_shown(&root.join("es_systems.cfg"), &root.join("data")).unwrap();
    shown.into_iter().filter(|s| s.name == system).flat_map(|s| s.games).collect()
}

/// The moment a pass may run: paired, online, nothing else going on.
fn quiet() -> Now {
    Now { paired: true, online: true, ..Now::default() }
}

/// One tick of the App: a pass when the moment allows, run to its end. None: nothing was asked.
fn tick(asker: &mut Asker, now: Now, net: &Server, root: &Path, catalog: Option<Arc<Catalog>>) -> Option<After> {
    let (mut job, progress) = asker.begin(&now, S, TOKEN, DEVICE, catalog)?;
    job.systems = systems(root);
    Some(asker.ended(pass(net, &job, &progress)))
}

/// Everything under `dir`, as paths relative to it (what the card holds).
fn files_under(dir: &Path) -> Vec<String> {
    let mut out = Vec::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        for e in std::fs::read_dir(&d).into_iter().flatten().flatten() {
            let p = e.path();
            if p.is_dir() {
                stack.push(p.clone());
            }
            out.push(p.strip_prefix(dir).unwrap().to_string_lossy().into_owned());
        }
    }
    out.sort();
    out
}

#[test]
fn the_pocket_offers_itself_for_installs_and_keeps_romms_other_flags() {
    let dir = TestDir::new("romm-installs-offer");
    let server = Server::new();
    let mut asker = Asker::default();
    tick(&mut asker, quiet(), &server, &dir, None).unwrap();
    let caps = server.caps.lock().unwrap().clone();
    assert_eq!(caps.get(CAPABILITY), Some(&true), "RomM's page offers only a device with this flag");
    assert_eq!(caps.get("other_flag"), Some(&true), "another flag of the record stays");
    assert_eq!(server.asked("PUT", &format!("/api/devices/{DEVICE}")), 1);
    // The next ticks only claim: the record is written once.
    tick(&mut asker, quiet(), &server, &dir, None).unwrap();
    tick(&mut asker, quiet(), &server, &dir, None).unwrap();
    assert_eq!(server.asked("PUT", &format!("/api/devices/{DEVICE}")), 1);
    assert_eq!(server.asked("GET", &format!("/api/devices/{DEVICE}")), 1);
    assert_eq!(server.asked("POST", "/installs/claim"), 3);
    // An existing pairing that already has the flag (another start) writes nothing.
    let mut later = Asker::default();
    tick(&mut later, quiet(), &server, &dir, None).unwrap();
    assert_eq!(server.asked("PUT", &format!("/api/devices/{DEVICE}")), 1);
}

#[test]
fn a_game_sent_from_romms_page_lands_in_its_system_folder_and_romm_hears_it_is_done() {
    let dir = TestDir::new("romm-installs-land");
    let server = Server::new().queue("r-1", 20);
    let mut asker = Asker::default();
    let after = tick(&mut asker, quiet(), &server, &dir, None).unwrap();
    let game = dir.join("roms/gba/Attack on Voxelburg.gba");
    assert_eq!(std::fs::read(&game).unwrap(), b"VOXELS");
    assert_eq!(files_under(&dir.join("roms/gba")), ["Attack on Voxelburg.gba"], "nothing else is left in the folder");
    assert_eq!(server.report_of("r-1").unwrap()["status"], "done");
    assert!(server.requests.lock().unwrap().is_empty(), "the request ended on RomM");
    assert_eq!(after.line.as_deref(), Some("Installed from RomM · Attack on Voxelburg"));
    let landed = after.landed.unwrap();
    assert_eq!(landed.path, game, "the shelf reads the game where it is");
    assert!(!landed.listed, "a game the list didn't have yet: the list is read again");
    assert_eq!(landed.md5s, [("Attack on Voxelburg.gba".to_string(), "0123456789abcdef0123456789abcdef".to_string())]);
    // The library's own read of the card finds it: on the shelf with the next read.
    let gba = shelf(&dir, "gba");
    assert!(gba.iter().any(|g| g.path == game), "{gba:?}");
    // Nothing more waits: the next tick claims and does nothing.
    let after = tick(&mut asker, quiet(), &server, &dir, None).unwrap();
    assert_eq!(after, After::default());
}

#[test]
fn a_game_already_in_the_list_keeps_its_romm_name_and_one_on_the_card_is_never_replaced() {
    let dir = TestDir::new("romm-installs-listed");
    let entry = Entry { id: 20, system: "gba".into(), file: "Attack on Voxelburg.gba".into(), name: "Voxelburg (list)".into(), size: 6, parts: vec![], launch: None, cover: None, cover_url: None, summary: None };
    let cat = Arc::new(Catalog { server: S.into(), games: vec![entry], ..Catalog::default() });
    let server = Server::new().queue("r-1", 20);
    let after = tick(&mut Asker::default(), quiet(), &server, &dir, Some(cat.clone())).unwrap();
    assert_eq!(after.line.as_deref(), Some("Installed from RomM · Voxelburg (list)"));
    assert!(after.landed.unwrap().listed);
    assert_eq!(server.asked("GET", "/api/roms/20"), 0, "the list had it");
    // Sent again: the file on the card (another copy, other letters' case) stays as it is.
    std::fs::remove_file(dir.join("roms/gba/Attack on Voxelburg.gba")).unwrap();
    std::fs::write(dir.join("roms/gba/ATTACK ON VOXELBURG.GBA"), b"MINE").unwrap();
    let server = Server::new().queue("r-2", 20);
    let after = tick(&mut Asker::default(), quiet(), &server, &dir, Some(cat)).unwrap();
    assert_eq!(server.report_of("r-2").unwrap()["status"], "already_installed");
    assert_eq!(std::fs::read(dir.join("roms/gba/ATTACK ON VOXELBURG.GBA")).unwrap(), b"MINE");
    assert_eq!(files_under(&dir.join("roms/gba")), ["ATTACK ON VOXELBURG.GBA"]);
    assert_eq!(after.line, None, "nothing new on the shelf, nothing to say");
}

#[test]
fn an_older_romm_without_installs_is_asked_once_and_then_left_alone_quietly() {
    let dir = TestDir::new("romm-installs-old");
    let server = Server::old();
    let mut asker = Asker::default();
    let after = tick(&mut asker, quiet(), &server, &dir, None).unwrap();
    assert_eq!(after, After::default(), "no line on the shelf");
    assert_eq!(server.asked("POST", "/installs/claim"), 1, "the claim answered 405");
    for _ in 0..5 {
        assert!(tick(&mut asker, quiet(), &server, &dir, None).is_none(), "nothing is asked again this session");
    }
    assert_eq!(server.calls.lock().unwrap().len(), 3, "GET and PUT of the record, one claim");
    assert!(!dir.join("roms").exists(), "nothing written to the card");
    // A new pairing asks again (the server may have been updated meanwhile).
    asker.paired();
    assert!(tick(&mut asker, quiet(), &server, &dir, None).is_some());
}

#[test]
fn a_romm_with_installs_turned_off_or_a_pairing_that_may_not_claim_stops_the_questions() {
    // RomM with installs turned off answers 404 to the claim; a token not bound to this device 403.
    for status in [404u16, 403, 401] {
        struct Refusing(u16);
        impl Net for Refusing {
            fn call(&self, method: &str, url: &str, _t: Option<&str>, _b: Option<&str>) -> Answer {
                if method == "GET" && url.ends_with(DEVICE) {
                    return json(200, serde_json::json!({ "capabilities": { "remote_install": true } }));
                }
                Answer { status: self.0, body: b"{}".to_vec() }
            }
            fn fetch(&self, _u: &str, _t: &str, _p: &Path, _s: u64, _st: &AtomicBool, _pr: &(dyn Fn(u64) + Sync)) -> Fetched {
                unreachable!()
            }
        }
        let mut asker = Asker::default();
        let (mut job, progress) = asker.begin(&quiet(), S, TOKEN, DEVICE, None).unwrap();
        job.systems = Vec::new();
        let p = pass(&Refusing(status), &job, &progress);
        assert_eq!(p.step, Step::Off(status));
        assert_eq!(asker.ended(p), After::default());
        assert!(!asker.may_ask(&quiet()), "{status}");
    }
}

#[test]
fn a_failed_download_leaves_no_half_game_and_romm_hears_why() {
    let dir = TestDir::new("romm-installs-fail");
    // RomM says 6 bytes but serves 4: the wrong size.
    let mut server = Server::new().queue("r-1", 20);
    server.files.insert(format!("{S}/api/roms/20/content/Attack%20on%20Voxelburg.gba"), b"VOXE".to_vec());
    let after = tick(&mut Asker::default(), quiet(), &server, &dir, None).unwrap();
    assert_eq!(files_under(&dir.join("roms")), ["gba"], "no game, no part");
    let report = server.report_of("r-1").unwrap();
    assert_eq!(report["status"], "failed");
    assert_eq!(report["reason"], "The download came out the wrong size.");
    assert_eq!(after.line.as_deref(), Some("Couldn't install from RomM · Attack on Voxelburg"));
    assert!(after.landed.is_none());
    // RomM lost the file (404 for its content).
    let mut server = Server::new().queue("r-2", 20);
    server.files.clear();
    tick(&mut Asker::default(), quiet(), &server, &dir, None).unwrap();
    assert_eq!(server.report_of("r-2").unwrap()["reason"], "RomM no longer has this game's file.");
    assert_eq!(files_under(&dir.join("roms")), ["gba"]);
    // A platform this handheld has no system for.
    let server = Server::new().queue("r-3", 50);
    let after = tick(&mut Asker::default(), quiet(), &server, &dir, None).unwrap();
    assert_eq!(server.report_of("r-3").unwrap()["reason"], "This handheld has no system for PlayStation 5.");
    assert_eq!(after.line.as_deref(), Some("Couldn't install from RomM · Big Game"));
}

#[test]
fn wi_fi_gone_part_way_keeps_the_part_hidden_goes_on_later_and_gives_up_after_three_tries() {
    let dir = TestDir::new("romm-installs-broke");
    let mut server = Server::new().queue("r-1", 20);
    server.break_after = Some(1);
    let mut asker = Asker::default();
    let after = tick(&mut asker, quiet(), &server, &dir, None).unwrap();
    assert_eq!(after, After::default(), "a broken-off try says nothing yet");
    assert!(!dir.join("roms/gba/Attack on Voxelburg.gba").exists(), "never a half game where the shelf looks");
    assert_eq!(std::fs::read(dir.join("roms/gba/.pocket-ui-romm/20/Attack on Voxelburg.gba.part")).unwrap(), b"V");
    assert!(server.report_of("r-1").is_none(), "the request stays taken for the next try");
    tick(&mut asker, quiet(), &server, &dir, None).unwrap();
    assert_eq!(std::fs::read(dir.join("roms/gba/.pocket-ui-romm/20/Attack on Voxelburg.gba.part")).unwrap(), b"VO", "it went on from the part");
    // The third try breaks off too: it ends as failed and the part goes.
    let after = tick(&mut asker, quiet(), &server, &dir, None).unwrap();
    assert_eq!(server.report_of("r-1").unwrap()["status"], "failed");
    assert_eq!(server.report_of("r-1").unwrap()["reason"], "The download kept breaking off.");
    assert_eq!(files_under(&dir.join("roms")), ["gba"]);
    assert!(after.line.is_some());

    // Wi-Fi back in time: the second try finishes the game.
    let dir = TestDir::new("romm-installs-resume");
    let mut server = Server::new().queue("r-1", 20);
    server.break_after = Some(3);
    let mut asker = Asker::default();
    tick(&mut asker, quiet(), &server, &dir, None).unwrap();
    let after = tick(&mut asker, quiet(), &server, &dir, None).unwrap();
    assert_eq!(std::fs::read(dir.join("roms/gba/Attack on Voxelburg.gba")).unwrap(), b"VOXELS");
    assert_eq!(server.report_of("r-1").unwrap()["status"], "done");
    assert!(after.landed.is_some());
}

#[test]
fn nothing_is_asked_while_a_game_plays_and_a_game_that_starts_stops_the_download() {
    let dir = TestDir::new("romm-installs-game");
    let server = Server::new().queue("r-1", 20);
    let mut asker = Asker::default();
    for busy in [Now { game: true, ..quiet() }, Now { update: true, ..quiet() }, Now { kids: true, ..quiet() }, Now { online: false, ..quiet() }, Now { paired: false, ..quiet() }, Now { read_only: true, ..quiet() }] {
        assert!(tick(&mut asker, busy, &server, &dir, None).is_none(), "{busy:?}");
    }
    assert!(server.calls.lock().unwrap().is_empty(), "RomM heard nothing");
    assert!(!dir.join("roms").exists());

    // A pass under way when a game starts: the download stops at once, the game and RomM's request wait.
    let (mut job, progress) = asker.begin(&quiet(), S, TOKEN, DEVICE, None).unwrap();
    job.systems = systems(&dir);
    assert!(asker.begin(&quiet(), S, TOKEN, DEVICE, None).is_none(), "one pass at a time");
    let mut server = server;
    server.game_starts_at = Some((2, progress.clone()));
    let after = asker.ended(pass(&server, &job, &progress));
    assert_eq!(after, After::default());
    assert!(!dir.join("roms/gba/Attack on Voxelburg.gba").exists());
    assert!(server.report_of("r-1").is_none());
    // The game ended: the next tick finishes it. A stop by a game never counts as a failed try.
    server.game_starts_at = None;
    for _ in 0..MAX_TRIES {
        let (mut job, progress) = asker.begin(&quiet(), S, TOKEN, DEVICE, None).unwrap();
        job.systems = systems(&dir);
        let mut stopping = Server::new().queue("r-1", 20);
        stopping.game_starts_at = Some((0, progress.clone()));
        let _ = asker.ended(pass(&stopping, &job, &progress));
        assert!(stopping.report_of("r-1").is_none());
    }
    let after = tick(&mut asker, quiet(), &server, &dir, None).unwrap();
    assert_eq!(server.report_of("r-1").unwrap()["status"], "done");
    assert_eq!(after.line.as_deref(), Some("Installed from RomM · Attack on Voxelburg"));
}

#[test]
fn an_outcome_romm_didnt_hear_is_told_with_the_next_pass() {
    let dir = TestDir::new("romm-installs-unreported");
    let server = Server::new().queue("r-1", 20).queue("r-2", 20);
    let mut asker = Asker::default();
    // Two requests for the same game: the first installs it, more wait.
    let after = tick(&mut asker, quiet(), &server, &dir, None).unwrap();
    assert!(after.soon, "more requests: the next pass comes soon");
    let after = tick(&mut asker, quiet(), &server, &dir, None).unwrap();
    assert_eq!(server.report_of("r-2").unwrap()["status"], "already_installed");
    assert!(!after.soon);
    // An outcome whose report got no answer is remembered and told before anything else.
    let mut asker = Asker::default();
    let _ = asker.ended(Pass {
        advertised: true,
        step: Step::Ended(Ended { request: "r-9".into(), name: "Attack on Voxelburg".into(), report: Report::Done, reason: None, reported: false, more: false, landed: None }),
    });
    let server = Server::new().queue("r-9", 20);
    tick(&mut asker, quiet(), &server, &dir, None).unwrap();
    assert_eq!(server.report_of("r-9").unwrap()["status"], "done");
    assert_eq!(server.asked("GET", "/api/roms/"), 0, "nothing downloaded again");
}
