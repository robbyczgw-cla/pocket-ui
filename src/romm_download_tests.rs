//! Unit and fake-RomM-server tests for single-game download without launch, shelf/Favourites batch download
//! (skipping existing, free-space check, BIOS auto-download, cancellation), and single-game manual save sync.

use super::*;
use crate::romm::{Answer, Entry, Failure, Fetched, Net, Part};
use crate::romm_saves::GameFile;
use crate::testutil::TestDir;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

struct FakeRomm {
    /// URL path (without origin) -> bytes.
    files: HashMap<String, Vec<u8>>,
    /// URL path -> JSON body for GET calls.
    calls: HashMap<String, (u16, String)>,
    /// Recorded download URLs in order.
    requested: Mutex<Vec<String>>,
    /// Optional hook triggered when fetching a matching URL substring.
    on_fetch: Mutex<Option<Box<dyn Fn(&str, &Path) -> Option<Fetched> + Send>>>,
    offline: AtomicBool,
    firmware_calls: AtomicUsize,
}

impl FakeRomm {
    fn new() -> Self {
        Self {
            files: HashMap::new(),
            calls: HashMap::new(),
            requested: Mutex::new(Vec::new()),
            on_fetch: Mutex::new(None),
            offline: AtomicBool::new(false),
            firmware_calls: AtomicUsize::new(0),
        }
    }

    fn with_file(mut self, path: &str, bytes: Vec<u8>) -> Self {
        self.files.insert(path.to_string(), bytes);
        self
    }

    fn with_call(mut self, path: &str, status: u16, body: &str) -> Self {
        self.calls.insert(path.to_string(), (status, body.to_string()));
        self
    }

    fn requested(&self) -> Vec<String> {
        self.requested.lock().unwrap().clone()
    }
}

impl Net for FakeRomm {
    fn call(&self, _method: &str, url: &str, token: Option<&str>, _json: Option<&str>) -> Answer {
        if self.offline.load(Ordering::Relaxed) {
            return Answer::none();
        }
        assert_eq!(token, Some("tok"));
        let path = url.trim_start_matches("http://romm");
        if path == "/api/firmware" {
            self.firmware_calls.fetch_add(1, Ordering::Relaxed);
        }
        match self.calls.get(path) {
            Some((s, b)) => Answer { status: *s, body: b.as_bytes().to_vec() },
            None => Answer { status: 404, body: b"{}".to_vec() },
        }
    }

    fn fetch(&self, url: &str, token: &str, part: &Path, _size: u64, stop: &AtomicBool, progress: &(dyn Fn(u64) + Sync)) -> Fetched {
        if self.offline.load(Ordering::Relaxed) {
            return Fetched::Unreachable;
        }
        assert_eq!(token, "tok");
        let path = url.trim_start_matches("http://romm");
        self.requested.lock().unwrap().push(path.to_string());
        if stop.load(Ordering::Relaxed) {
            return Fetched::Stopped;
        }
        if let Some(hook) = self.on_fetch.lock().unwrap().as_ref() {
            if let Some(outcome) = hook(path, part) {
                return outcome;
            }
        }
        let Some(bytes) = self.files.get(path) else {
            return Fetched::Status(404);
        };
        std::fs::write(part, bytes).unwrap();
        progress(bytes.len() as u64);
        Fetched::Done
    }

    fn upload(&self, _url: &str, _token: &str, _field: &str, _name: &str, _file: &Path) -> Answer {
        Answer { status: 404, body: Vec::new() }
    }
}

fn sys_info(id: &str, dir: &Path, ext: &str) -> crate::library::SysInfo {
    crate::library::SysInfo {
        id: id.into(),
        name: id.into(),
        folder: format!("roms/{id}"),
        path: dir.to_path_buf(),
        extensions: vec![ext.into()],
    }
}

fn rom_item(id: u64, system: &str, file: &str, name: &str, bytes: &[u8], dir: &Path) -> Item {
    let entry = Entry {
        id,
        system: system.into(),
        file: file.into(),
        name: name.into(),
        size: bytes.len() as u64,
        parts: Vec::new(),
        launch: None,
        cover: None,
        cover_url: None,
        summary: None,
    };
    let path = entry.path_in(dir);
    let md5 = crate::md5::hex(bytes);
    let files = vec![GameFile { path: path.clone(), size: Some(bytes.len() as u64), md5: Some(md5) }];
    Item { entry, path, files }
}

/// Single-game download from a game card lands in the normal console folder, triggers the console's BIOS
/// auto-download on its first game, notes the file for save sync, and does not launch anything.
#[test]
fn single_game_download_lands_in_console_folder_with_bios_and_notes_save_identity() {
    let root = TestDir::new("romm-dl-single");
    let roms = root.join("roms/gba");
    let bios = root.join("roms/bios");
    let data = root.join("data");
    std::fs::create_dir_all(&roms).unwrap();
    let rom_bytes = b"GOLDEN_SUN_GBA_ROM".to_vec();
    let bios_bytes = vec![0x42u8; 32];
    let item = rom_item(10, "gba", "Golden Sun.gba", "Golden Sun", &rom_bytes, &roms);
    let expected_path = item.path.clone();

    let server = FakeRomm::new()
        .with_file("/api/roms/10/content/Golden%20Sun.gba", rom_bytes.clone())
        .with_call("/api/platforms", 200, r#"[{"id":2,"slug":"gba","fs_slug":"gba","name":"Game Boy Advance"}]"#)
        .with_call("/api/firmware", 200, r#"[{"id":7,"platform_id":2,"file_name":"gba_bios.bin","file_size_bytes":32,"md5_hash":null,"missing_from_fs":false}]"#)
        .with_file("/api/firmware/7/content/gba_bios.bin", bios_bytes.clone());

    let plan = Plan::build("Golden Sun".into(), vec![item], Some(512 << 20), true);
    assert!(plan.has_room());
    assert_eq!(plan.items.len(), 1);
    let progress = BatchProgress::new(&plan);
    let systems = vec![sys_info("gba", &roms, "gba")];
    let refused = AtomicBool::new(false);
    let landed = Mutex::new(Vec::new());

    let report = run_batch(
        &server,
        "http://romm",
        "tok",
        &data,
        &systems,
        &[bios.clone()],
        &refused,
        &plan,
        &progress,
        &|it, fresh| landed.lock().unwrap().push((it.path.clone(), fresh)),
    );

    assert!(report.ok(), "{report:?}");
    assert_eq!(report.downloaded, 1);
    assert_eq!(report.summary_line(), "Downloaded from RomM · Golden Sun");
    assert_eq!(std::fs::read(&expected_path).unwrap(), rom_bytes);
    assert_eq!(std::fs::read(bios.join("gba_bios.bin")).unwrap(), bios_bytes, "BIOS auto-downloaded on first GBA game");
    assert_eq!(landed.lock().unwrap().as_slice(), &[(expected_path.clone(), true)]);
    assert!(crate::romm_saves::Book::load(&data).files.contains_key(&10), "downloaded game noted for RomM save sync");
}

/// Shelf and Favourites batch download skips already-downloaded games (and duplicates), downloads remaining games
/// sequentially across consoles, fetches BIOS once per console, and never overwrites existing files.
#[test]
fn shelf_and_favourites_batch_download_skips_existing_and_downloads_sequentially() {
    let root = TestDir::new("romm-dl-batch");
    let gba = root.join("roms/gba");
    let snes = root.join("roms/snes");
    let bios = root.join("roms/bios");
    let data = root.join("data");
    std::fs::create_dir_all(&gba).unwrap();
    std::fs::create_dir_all(&snes).unwrap();

    // Existing file must never be overwritten and must be counted as skipped.
    let existing_bytes = b"LOCAL_COPY_KEEP_ME".to_vec();
    std::fs::write(gba.join("Existing.gba"), &existing_bytes).unwrap();

    let a_bytes = b"GBA_GAME_A".to_vec();
    let b_bytes = b"GBA_GAME_B_LONGER".to_vec();
    let c_bytes = b"SNES_GAME_C".to_vec();

    let candidates = vec![
        rom_item(1, "gba", "Existing.gba", "Existing", b"SERVER_OTHER", &gba),
        rom_item(2, "gba", "GameA.gba", "Game A", &a_bytes, &gba),
        rom_item(2, "gba", "GameA.gba", "Game A", &a_bytes, &gba), // duplicate entry
        rom_item(3, "gba", "GameB.gba", "Game B", &b_bytes, &gba),
        rom_item(4, "snes", "GameC.sfc", "Game C", &c_bytes, &snes),
    ];

    let plan = Plan::build("Favourites".into(), candidates, Some(512 << 20), false);
    assert_eq!(plan.skipped_existing, 1);
    assert_eq!(plan.items.len(), 3);
    assert_eq!(plan.total_bytes, (a_bytes.len() + b_bytes.len() + c_bytes.len()) as u64);

    let server = FakeRomm::new()
        .with_file("/api/roms/2/content/GameA.gba", a_bytes.clone())
        .with_file("/api/roms/3/content/GameB.gba", b_bytes.clone())
        .with_file("/api/roms/4/content/GameC.sfc", c_bytes.clone())
        .with_call("/api/platforms", 200, r#"[{"id":2,"slug":"gba","fs_slug":"gba","name":"Game Boy Advance"},{"id":3,"slug":"snes","fs_slug":"snes","name":"SNES"}]"#)
        .with_call("/api/firmware", 200, r#"[{"id":7,"platform_id":2,"file_name":"gba_bios.bin","file_size_bytes":8,"md5_hash":null,"missing_from_fs":false}]"#)
        .with_file("/api/firmware/7/content/gba_bios.bin", vec![9u8; 8]);

    let progress = BatchProgress::new(&plan);
    let systems = vec![sys_info("gba", &gba, "gba"), sys_info("snes", &snes, "sfc")];
    let refused = AtomicBool::new(false);
    let report = run_batch(&server, "http://romm", "tok", &data, &systems, &[bios.clone()], &refused, &plan, &progress, &|_, _| {});

    assert!(report.ok(), "{report:?}");
    assert_eq!(report.downloaded, 3);
    assert_eq!(report.skipped, 0);
    assert_eq!(report.summary_line(), "Downloaded 3 games from RomM.");
    assert_eq!(std::fs::read(gba.join("Existing.gba")).unwrap(), existing_bytes, "existing file untouched");
    assert_eq!(std::fs::read(gba.join("GameA.gba")).unwrap(), a_bytes);
    assert_eq!(std::fs::read(gba.join("GameB.gba")).unwrap(), b_bytes);
    assert_eq!(std::fs::read(snes.join("GameC.sfc")).unwrap(), c_bytes);
    assert_eq!(std::fs::read(bios.join("gba_bios.bin")).unwrap(), vec![9u8; 8]);
    assert_eq!(progress.downloaded_games.load(Ordering::Relaxed), 3);
    assert_eq!(progress.overall_done(), plan.total_bytes);
    // Sequential ROM requests in shelf order (Existing never fetched).
    let rom_reqs: Vec<String> = server.requested().into_iter().filter(|u| u.starts_with("/api/roms/")).collect();
    assert_eq!(
        rom_reqs,
        vec![
            "/api/roms/2/content/GameA.gba",
            "/api/roms/3/content/GameB.gba",
            "/api/roms/4/content/GameC.sfc",
        ]
    );
}

/// Cancelling mid-batch stops cleanly: finished games stay, the interrupted game stays as a resumable `.part` (never
/// half-written into the console folder), and remaining games are never requested.
#[test]
fn batch_download_cancellation_keeps_finished_games_and_stops_remaining() {
    let root = TestDir::new("romm-dl-cancel");
    let gba = root.join("roms/gba");
    let bios = root.join("roms/bios");
    let data = root.join("data");
    std::fs::create_dir_all(&gba).unwrap();

    let a_bytes = b"FIRST_GAME_DONE".to_vec();
    let b_bytes = b"SECOND_GAME_STOPPED_HALFWAY".to_vec();
    let c_bytes = b"THIRD_GAME_NEVER_STARTED".to_vec();

    let candidates = vec![
        rom_item(1, "gba", "First.gba", "First", &a_bytes, &gba),
        rom_item(2, "gba", "Second.gba", "Second", &b_bytes, &gba),
        rom_item(3, "gba", "Third.gba", "Third", &c_bytes, &gba),
    ];
    let plan = Plan::build("Game Boy Advance".into(), candidates, Some(512 << 20), false);
    let progress = Arc::new(BatchProgress::new(&plan));
    let server = FakeRomm::new()
        .with_file("/api/roms/1/content/First.gba", a_bytes.clone())
        .with_file("/api/roms/2/content/Second.gba", b_bytes.clone())
        .with_file("/api/roms/3/content/Third.gba", c_bytes.clone())
        .with_call("/api/platforms", 200, "[]");

    let stop_ref = progress.clone();
    *server.on_fetch.lock().unwrap() = Some(Box::new(move |path, part| {
        if path.contains("Second.gba") {
            std::fs::write(part, b"SECOND_PART").unwrap();
            stop_ref.request_stop();
            return Some(Fetched::Stopped);
        }
        None
    }));

    let systems = vec![sys_info("gba", &gba, "gba")];
    let refused = AtomicBool::new(false);
    let report = run_batch(&server, "http://romm", "tok", &data, &systems, &[bios], &refused, &plan, &progress, &|_, _| {});

    assert!(report.stopped);
    assert_eq!(report.downloaded, 1);
    assert_eq!(report.summary_line(), "Download stopped. 1 game downloaded.");
    assert_eq!(std::fs::read(gba.join("First.gba")).unwrap(), a_bytes, "completed game stays");
    assert!(!gba.join("Second.gba").exists(), "interrupted game never lands incomplete");
    assert!(gba.join(romm::PARTS_DIR).join("2/Second.gba.part").exists(), "partial stays for resume");
    assert!(!gba.join("Third.gba").exists());
    assert!(!server.requested().iter().any(|u| u.contains("Third.gba")), "remaining games never requested");
}

/// Free space check blocks confirming a batch when free space is below total + RESERVE.
#[test]
fn free_space_check_blocks_start_and_sheet_controls_work() {
    let root = TestDir::new("romm-dl-space");
    let gba = root.join("roms/gba");
    std::fs::create_dir_all(&gba).unwrap();
    let item = rom_item(1, "gba", "Big.gba", "Big", &vec![0u8; 10_000_000], &gba);
    let free = 20_000_000; // less than 10 MB + 64 MiB reserve
    let plan = Plan::build("Game Boy Advance".into(), vec![item], Some(free), false);
    assert!(!plan.has_room());
    assert_eq!(plan.missing_bytes, 10_000_000 + romm::RESERVE - free);

    let (a, b) = (Button::East, Button::South);
    let mut sheet = BatchSheet::confirm(plan);
    assert!(matches!(sheet.press(a, a, b), SheetOut::None), "confirm is blocked without enough free space");
    assert!(matches!(sheet.press(b, a, b), SheetOut::Close));

    // With enough room: confirm starts, then Keep browsing hides, Stop requests stop, Done closes.
    let item2 = rom_item(2, "gba", "Small.gba", "Small", &vec![0u8; 1024], &gba);
    let ok_plan = Plan::build("Favourites".into(), vec![item2], Some(512 << 20), false);
    assert!(ok_plan.has_room());
    let mut sheet = BatchSheet::confirm(ok_plan);
    assert!(matches!(sheet.press(a, a, b), SheetOut::Start(_)));
    assert!(matches!(sheet.mode, SheetMode::Running { sel: 0, .. }));
    assert!(matches!(sheet.press(Button::Down, a, b), SheetOut::None));
    assert!(matches!(sheet.mode, SheetMode::Running { sel: 1, .. }));
    assert!(matches!(sheet.press(a, a, b), SheetOut::Stop));
    assert!(matches!(sheet.press(b, a, b), SheetOut::Close));

    sheet.finish(RunReport {
        title: "Favourites".into(),
        total: 1,
        downloaded: 1,
        skipped: 0,
        failed: 0,
        stopped: false,
        error: None,
        single_name: None,
        paused: false,
        left: Vec::new(),
    });
    assert!(matches!(sheet.mode, SheetMode::Done(_)));
    assert!(matches!(sheet.press(a, a, b), SheetOut::Close));
}

/// Multi-file disc games (folder with `.cue` + `.bin`) download every part into place in a batch.
#[test]
fn batch_download_handles_multi_file_folder_game() {
    let root = TestDir::new("romm-dl-folder");
    let psx = root.join("roms/psx");
    let bios = root.join("roms/bios");
    let data = root.join("data");
    std::fs::create_dir_all(&psx).unwrap();

    let cue = b"FILE \"Track.bin\" BINARY\n".to_vec();
    let bin = vec![7u8; 64];
    let entry = Entry {
        id: 99,
        system: "psx".into(),
        file: "Ridge Racer".into(),
        name: "Ridge Racer".into(),
        size: (cue.len() + bin.len()) as u64,
        parts: vec![
            Part { id: 501, name: "Ridge Racer.cue".into(), size: cue.len() as u64 },
            Part { id: 502, name: "Track.bin".into(), size: bin.len() as u64 },
        ],
        launch: Some("Ridge Racer.cue".into()),
        cover: None,
        cover_url: None,
        summary: None,
    };
    let path = entry.path_in(&psx);
    let item = Item { entry, path: path.clone(), files: Vec::new() };
    let server = FakeRomm::new()
        .with_file("/api/roms/99/content/Ridge%20Racer.cue?file_ids=501", cue.clone())
        .with_file("/api/roms/99/content/Track.bin?file_ids=502", bin.clone())
        .with_call("/api/platforms", 200, "[]");

    let plan = Plan::build("PlayStation".into(), vec![item], Some(512 << 20), false);
    let progress = BatchProgress::new(&plan);
    let systems = vec![sys_info("psx", &psx, "cue")];
    let report = run_batch(&server, "http://romm", "tok", &data, &systems, &[bios], &AtomicBool::new(false), &plan, &progress, &|_, _| {});

    assert!(report.ok(), "{report:?}");
    assert_eq!(std::fs::read(psx.join("Ridge Racer/Ridge Racer.cue")).unwrap(), cue);
    assert_eq!(std::fs::read(psx.join("Ridge Racer/Track.bin")).unwrap(), bin);
}

/// Manual single-game save sync wording covers up to date, sent, fetched, Continue, played apart, and offline error.
#[test]
fn manual_single_game_save_sync_lines_are_clear_and_calm() {
    use crate::romm_page::manual_sync_line;
    use crate::romm_saves::Outcome as O;
    use crate::romm_states::{Down, Up};

    assert_eq!(manual_sync_line(&O::Same, &Up::Nothing, None, true), ("Up to date".into(), false));
    assert_eq!(manual_sync_line(&O::Sent, &Up::Nothing, None, true), ("Synced: save sent to RomM".into(), false));
    assert_eq!(manual_sync_line(&O::Sent, &Up::Sent, None, true), ("Synced: save and Continue sent".into(), false));
    assert_eq!(manual_sync_line(&O::Fetched { from: Some("Brick".into()) }, &Up::Nothing, None, true), ("Synced: save from RomM".into(), false));
    assert_eq!(manual_sync_line(&O::Fetched { from: None }, &Up::Nothing, Some(&Down::Came), true), ("Synced: save and Continue from RomM".into(), false));
    assert_eq!(manual_sync_line(&O::Same, &Up::Nothing, Some(&Down::Came), true), ("Synced: Continue from RomM".into(), false));
    assert_eq!(manual_sync_line(&O::Same, &Up::Sent, None, true), ("Synced: Continue sent to RomM".into(), false));
    let (offline_line, is_err) = manual_sync_line(&O::Waiting(Failure::Unreachable), &Up::Nothing, None, true);
    assert!(is_err);
    assert_eq!(offline_line, Failure::Unreachable.words());
    let (auth_line, is_err) = manual_sync_line(&O::Waiting(Failure::SignedOut), &Up::Nothing, None, true);
    assert!(is_err);
    assert_eq!(auth_line, Failure::SignedOut.words());
}

/// A on a shelf game's card takes only that game out of the queue (the row used to say "Press A to stop" and
/// stopped the whole shelf). A waiting game is never asked for; the game downloading stops, keeps its `.part`, and
/// the run goes on with the next one.
#[test]
fn a_on_one_card_skips_only_that_game_and_the_shelf_goes_on() {
    let root = TestDir::new("romm-dl-skip");
    let gba = root.join("roms/gba");
    let data = root.join("data");
    std::fs::create_dir_all(&gba).unwrap();
    let bytes: Vec<Vec<u8>> = (1..=4).map(|i| format!("GAME_{i}_BYTES").into_bytes()).collect();
    let candidates = (1..=4u64).map(|i| rom_item(i, "gba", &format!("G{i}.gba"), &format!("Game {i}"), &bytes[i as usize - 1], &gba)).collect();
    let plan = Plan::build("Game Boy Advance".into(), candidates, Some(512 << 20), false);
    let progress = Arc::new(BatchProgress::new(&plan));
    let mut server = FakeRomm::new().with_call("/api/platforms", 200, "[]");
    for i in 1..=4 {
        server = server.with_file(&format!("/api/roms/{i}/content/G{i}.gba"), bytes[i - 1].clone());
    }
    let (g2, g3) = (gba.join("G2.gba"), gba.join("G3.gba"));
    // The card of game 3 waits in the queue: its line says A skips it, and A takes it out.
    assert_eq!(progress.card_line(&g3), "Waiting in download queue. Press A to skip this game");
    assert!(progress.remove(&g3) && !progress.includes(&g3) && progress.includes(&g2));
    assert!(!progress.remove(&gba.join("Other.gba")), "a game not in the run");
    // Game 2 is taken out while it downloads.
    let p = progress.clone();
    let g2_card = g2.clone();
    *server.on_fetch.lock().unwrap() = Some(Box::new(move |path, part| {
        if path.contains("G2.gba") {
            std::fs::write(part, b"G2_HALF").unwrap();
            assert!(p.card_line(&g2_card).ends_with("Press A to skip this game"), "{}", p.card_line(&g2_card));
            assert!(p.remove(&g2_card));
            return Some(Fetched::Stopped);
        }
        None
    }));
    let report = run_batch(&server, "http://romm", "tok", &data, &[sys_info("gba", &gba, "gba")], &[], &AtomicBool::new(false), &plan, &progress, &|_, _| {});
    assert!(!report.stopped && report.ok(), "{report:?}");
    assert_eq!((report.downloaded, report.total), (2, 2), "{report:?}");
    assert!(gba.join("G1.gba").exists() && gba.join("G4.gba").exists(), "the shelf went on after the skipped games");
    assert!(!g2.exists() && gba.join(romm::PARTS_DIR).join("2/G2.gba.part").exists(), "the skipped download keeps its piece");
    assert!(!g3.exists());
    assert!(!server.requested().iter().any(|u| u.contains("G3.gba")), "a skipped waiting game is never asked for");
    // One game's own download: A still stops it, and says so.
    let single = Plan::build("Game 1".into(), vec![rom_item(9, "gba", "S.gba", "S", b"S", &gba)], Some(512 << 20), true);
    let one = BatchProgress::new(&single);
    assert!(one.card_line(&gba.join("S.gba")).ends_with("Press A to stop"));
}

/// A game start pauses a shelf download instead of ending it without a word: the report says it
/// paused, lists the games left (not the skipped ones), and a run the player stopped stays stopped.
#[test]
fn a_game_start_pauses_the_shelf_and_keeps_the_games_left() {
    let root = TestDir::new("romm-dl-pause");
    let gba = root.join("roms/gba");
    let data = root.join("data");
    std::fs::create_dir_all(&gba).unwrap();
    let candidates = (1..=4u64).map(|i| rom_item(i, "gba", &format!("P{i}.gba"), &format!("P {i}"), b"PPPP", &gba)).collect();
    let plan = Plan::build("Game Boy Advance".into(), candidates, Some(512 << 20), false);
    let progress = Arc::new(BatchProgress::new(&plan));
    let mut server = FakeRomm::new().with_call("/api/platforms", 200, "[]");
    for i in 1..=4 {
        server = server.with_file(&format!("/api/roms/{i}/content/P{i}.gba"), b"PPPP".to_vec());
    }
    assert!(progress.remove(&gba.join("P4.gba")));
    let p = progress.clone();
    *server.on_fetch.lock().unwrap() = Some(Box::new(move |path, _| {
        if path.contains("P2.gba") {
            p.pause_for_game();
            return Some(Fetched::Stopped);
        }
        None
    }));
    let report = run_batch(&server, "http://romm", "tok", &data, &[sys_info("gba", &gba, "gba")], &[], &AtomicBool::new(false), &plan, &progress, &|_, _| {});
    assert!(report.stopped && report.paused, "{report:?}");
    assert_eq!(report.downloaded, 1);
    assert_eq!(report.left, vec![("gba".to_string(), gba.join("P2.gba")), ("gba".to_string(), gba.join("P3.gba"))]);
    assert_eq!(report.summary_line(), "Download paused for your game. It goes on after the game.");
    // Stopped by the player first: a game start after that is no pause.
    let stopped = BatchProgress::new(&plan);
    stopped.request_stop();
    stopped.pause_for_game();
    assert!(!stopped.paused_for_game.load(Ordering::Acquire));
}

/// A game start that lands while the next game of the shelf is being made current stops that game too: it never
/// downloads beside the running game.
#[test]
fn a_game_start_while_the_next_game_begins_is_never_lost() {
    let root = TestDir::new("romm-dl-begin-race");
    let gba = root.join("roms/gba");
    let data = root.join("data");
    std::fs::create_dir_all(&gba).unwrap();
    let candidates = (1..=2u64).map(|i| rom_item(i, "gba", &format!("R{i}.gba"), &format!("R {i}"), b"RRRR", &gba)).collect();
    let plan = Plan::build("Game Boy Advance".into(), candidates, Some(512 << 20), false);
    let progress = Arc::new(BatchProgress::new(&plan));
    let server = FakeRomm::new().with_call("/api/platforms", 200, "[]").with_file("/api/roms/1/content/R1.gba", b"RRRR".to_vec());
    BEGIN_RACE.with(|h| *h.borrow_mut() = Some(Box::new(|p: &BatchProgress| p.pause_for_game())));
    let report = run_batch(&server, "http://romm", "tok", &data, &[sys_info("gba", &gba, "gba")], &[], &AtomicBool::new(false), &plan, &progress, &|_, _| {});
    assert!(!gba.join("R1.gba").exists(), "the game being started must not download while a game runs");
    assert!(report.stopped && report.paused, "{report:?}");
    assert_eq!(report.downloaded, 0);
}

/// A running download keeps the Pocket awake while its bytes move, and lets it sleep once they have stood still for the
/// update cap (auto-sleep turns Wi-Fi off, and the shelf would end half way).
#[test]
fn a_moving_download_keeps_the_pocket_awake_a_stuck_one_not() {
    let plan = Plan::build("Game Boy Advance".into(), Vec::new(), None, false);
    let p = BatchProgress::new(&plan);
    let start = p.awake_since();
    let cap = crate::update::BUSY_BLOCKS_SLEEP_FOR;
    assert!(crate::update::busy_blocks_sleep(Some(p.awake_since()), start + cap - Duration::from_secs(1)));
    assert!(!crate::update::busy_blocks_sleep(Some(p.awake_since()), start + cap), "stuck since the start");
    // Two hours in, the bytes still move: awake.
    let later = start + Duration::from_secs(2 * 3600);
    p.note_moved_at(later);
    assert!(crate::update::busy_blocks_sleep(Some(p.awake_since()), later + cap - Duration::from_secs(1)));
    assert!(!crate::update::busy_blocks_sleep(Some(p.awake_since()), later + cap));
}

/// Favourites on two cards: the room is checked on each card the games go to, never only on the first one's.
#[test]
fn room_is_checked_on_every_card_the_games_go_to() {
    let root = TestDir::new("romm-dl-two-cards");
    let (sd1, sd2) = (root.join("sd1/gba"), root.join("sd2/gba"));
    let items = vec![
        rom_item(1, "gba", "A.gba", "A", &vec![0u8; 1_000], &sd1),
        rom_item(2, "gba", "B.gba", "B", &vec![0u8; 2_000], &sd2),
    ];
    let room = |p: &Path| Some(if p.starts_with(root.join("sd1")) { (1, romm::RESERVE + 10_000) } else { (2, romm::RESERVE + 500) });
    let plan = Plan::build_on("Favourites".into(), items, &room, false);
    assert!(!plan.has_room(), "the second card is short");
    assert_eq!(plan.missing_bytes, 1_500, "only what the second card misses");
    assert_eq!(plan.free_bytes, Some(2 * romm::RESERVE + 10_500), "both cards' free space");
    // One card, as before: one check of the whole size.
    let one = Plan::build("Game Boy Advance".into(), vec![rom_item(3, "gba", "C.gba", "C", &vec![0u8; 100], &sd1)], Some(romm::RESERVE), false);
    assert_eq!(one.missing_bytes, 100);
}

/// Quick settings' "Download this shelf" is counted only while the panel is open, once per shelf, list and change
/// (counted on every turn of the event loop, shelf × list each time, it took frames on slow handhelds).
#[test]
fn the_shelf_offer_is_counted_only_while_quick_settings_is_open() {
    let key = OfferKey { place: (1, 3), catalog: 0x1000, news: 7, remote: 2, favourites: 4 };
    let mut cache = OfferCache::default();
    // Closed: a thousand turns of the event loop count nothing.
    assert!((0..1000).all(|_| cache.work(false, false, key) == OfferWork::Keep));
    // Opened: counted once, then kept while nothing changes.
    assert_eq!(cache.work(true, false, key), OfferWork::Count);
    assert!((0..1000).all(|_| cache.work(true, false, key) == OfferWork::Keep));
    // Any change counts again: another shelf, a new list, RomM news, a library read, a new favourite.
    for changed in [
        OfferKey { place: (1, 4), ..key },
        OfferKey { catalog: 0x2000, ..key },
        OfferKey { news: 8, ..key },
        OfferKey { remote: 3, ..key },
        OfferKey { favourites: 5, ..key },
    ] {
        assert_eq!(cache.work(true, false, changed), OfferWork::Count, "{changed:?}");
        assert_eq!(cache.work(true, false, changed), OfferWork::Keep);
    }
    // A download runs: its progress every turn while open (from memory), nothing while closed.
    assert_eq!(cache.work(true, true, key), OfferWork::Progress);
    assert_eq!(cache.work(false, true, key), OfferWork::Keep);
    // Closed and opened again: counted afresh, the shelf may have changed meanwhile.
    assert_eq!(cache.work(true, false, key), OfferWork::Count);
    cache.work(false, false, key);
    assert_eq!(cache.work(true, false, key), OfferWork::Count);
}

/// Two games to download, the first with a part of an earlier try beside it. `answer` is what the server gives for the
/// first one. Returns the report and the games asked for, and checks that the part is as it was.
fn shelf_whose_first_game_gets(answer: Fetched) -> (RunReport, Vec<String>) {
    let root = TestDir::new("romm-dl-no-answer");
    let gba = root.join("roms/gba");
    std::fs::create_dir_all(&gba).unwrap();
    let (a_bytes, b_bytes) = (b"GBA_GAME_A".to_vec(), b"GBA_GAME_B".to_vec());
    let items = vec![rom_item(2, "gba", "GameA.gba", "Game A", &a_bytes, &gba), rom_item(3, "gba", "GameB.gba", "Game B", &b_bytes, &gba)];
    let paths: Vec<_> = items.iter().map(|i| i.path.clone()).collect();
    let server = FakeRomm::new().with_file("/api/roms/2/content/GameA.gba", a_bytes.clone()).with_file("/api/roms/3/content/GameB.gba", b_bytes.clone());
    let run = |plan: &Plan| {
        run_batch(&server, "http://romm", "tok", &root.join("data"), &[], &[], &AtomicBool::new(true), plan, &BatchProgress::new(plan), &|_, _| {})
    };
    let plan = Plan::build("Game Boy Advance".into(), items, Some(512 << 20), false);

    // An earlier try left the first half.
    let part = Arc::new(Mutex::new(PathBuf::new()));
    let kept = part.clone();
    *server.on_fetch.lock().unwrap() = Some(Box::new(move |_, p| {
        std::fs::write(p, b"GBA_G").unwrap();
        *kept.lock().unwrap() = p.to_path_buf();
        Some(Fetched::Stopped)
    }));
    assert!(run(&plan).stopped);
    let part = part.lock().unwrap().clone();
    assert_eq!(std::fs::read(&part).unwrap(), b"GBA_G");
    server.requested.lock().unwrap().clear();

    *server.on_fetch.lock().unwrap() = Some(Box::new(move |url, _| url.contains("/2/").then(|| answer.clone())));
    let report = run(&plan);
    assert_eq!(std::fs::read(&part).unwrap(), b"GBA_G", "the part stays for the next try");
    assert!(!paths[0].exists());
    assert_eq!(paths[1].exists(), report.downloaded == 1);
    (report, server.requested())
}

/// Without an answer the next game would get none either: the run ends at the first one and says why.
#[test]
fn a_shelf_download_ends_at_the_first_game_without_an_answer_and_says_why() {
    for (why, words) in [
        (Failure::Unreachable, "Can't reach your RomM server. Check Wi-Fi and that the server is on."),
        (Failure::NoTool, "This system has no secure download tool, so RomM can't connect."),
        (Failure::UnknownName, "That name wasn't found on your network. Try the server's IP address."),
        (Failure::Untrusted, "Your server's certificate isn't trusted here. Check the clock, or use a trusted certificate."),
    ] {
        let (report, asked) = shelf_whose_first_game_gets(Fetched::without(why.clone()));
        assert_eq!(asked, ["/api/roms/2/content/GameA.gba"], "{why:?}: asked once");
        assert_eq!(report.summary_line(), words);
        assert_eq!(report.error, Some(why));
        assert_eq!((report.downloaded, report.failed), (0, 0));
    }
}

/// A game the server doesn't have is that game's trouble alone.
#[test]
fn a_shelf_download_goes_on_after_a_game_the_server_does_not_have() {
    let (report, asked) = shelf_whose_first_game_gets(Fetched::Status(404));
    assert_eq!(asked, ["/api/roms/2/content/GameA.gba", "/api/roms/3/content/GameB.gba"]);
    assert_eq!((report.downloaded, report.failed, report.error.clone()), (1, 1, None));
    assert_eq!(report.summary_line(), "Downloaded 1 of 2 games. 1 failed.");
}
