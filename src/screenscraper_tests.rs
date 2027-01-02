//! ScreenScraper against a fake server that answers from `testdata/screenscraper/` (no real request is made): what is
//! asked, in which order, at which pace, where the pictures land, and how every refusal of the API ends a run.

use super::*;
use crate::romm::Fetched;
use crate::testutil::TestDir;
use std::sync::Mutex;

const USER: &str = include_str!("../testdata/screenscraper/ssuserInfos.json");
const FOUND: &str = include_str!("../testdata/screenscraper/jeuInfos-found.json");
const BASE: &str = "https://api.screenscraper.test/api2";

/// One answer of the fake server.
#[derive(Clone, Debug)]
enum Say {
    /// A status and a body (`jeuInfos`, `ssuserInfos`).
    Json(u16, String),
    /// A picture (`mediaJeu`).
    Png,
    /// Raw bytes for a picture (`mediaJeu`, e.g., a transparent/hollow PNG).
    Bytes(Vec<u8>),
    /// A text instead of the picture (`NOMEDIA`).
    Text(&'static str),
    /// A PNG cut after its header: its size reads, its picture doesn't.
    BrokenPng,
    /// Only a status, with ScreenScraper's error line as the body.
    Status(u16),
    /// No answer at all.
    Silent,
}

/// What a request asked for.
#[derive(Clone, Debug)]
struct Asked {
    endpoint: String,
    query: HashMap<String, String>,
}

type Answers = dyn Fn(&Asked, usize) -> Say + Send + Sync;

struct Server {
    log: Mutex<Vec<Asked>>,
    answer: Box<Answers>,
    /// Without a network: the server's name is not found.
    offline: bool,
}

fn decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 3 <= b.len() {
            out.push(u8::from_str_radix(&s[i + 1..i + 3], 16).unwrap());
            i += 3;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    String::from_utf8(out).unwrap()
}

impl Server {
    fn new(answer: impl Fn(&Asked, usize) -> Say + Send + Sync + 'static) -> Server {
        Server { log: Mutex::new(Vec::new()), answer: Box::new(answer), offline: false }
    }

    /// The usual server: the account, the game, every picture.
    fn usual() -> Server {
        Server::new(|a, _| match a.endpoint.as_str() {
            "ssuserInfos.php" => Say::Json(200, USER.into()),
            "jeuInfos.php" => Say::Json(200, FOUND.into()),
            _ => Say::Png,
        })
    }

    fn ask(&self, url: &str) -> Say {
        assert!(url.starts_with(&format!("{BASE}/")), "only the API, only https: {url}");
        let (endpoint, query) = url[BASE.len() + 1..].split_once('?').expect("a query");
        let query: HashMap<String, String> = query.split('&').filter_map(|kv| kv.split_once('=')).map(|(k, v)| (k.to_string(), decode(v))).collect();
        let asked = Asked { endpoint: endpoint.to_string(), query };
        let mut log = self.log.lock().unwrap();
        let nth = log.iter().filter(|a| a.endpoint == asked.endpoint).count();
        log.push(asked.clone());
        drop(log);
        (self.answer)(&asked, nth)
    }

    fn asked(&self) -> Vec<Asked> {
        self.log.lock().unwrap().clone()
    }

    fn endpoints(&self) -> Vec<String> {
        self.asked().into_iter().map(|a| a.endpoint).collect()
    }

    fn media(&self) -> Vec<String> {
        self.asked().into_iter().filter(|a| a.endpoint == "mediaJeu.php").map(|a| a.query["media"].clone()).collect()
    }
}

fn png_bytes() -> Vec<u8> {
    let mut out = Vec::new();
    {
        let mut enc = png::Encoder::new(&mut out, 16, 16);
        enc.set_color(png::ColorType::Rgb);
        enc.set_depth(png::BitDepth::Eight);
        enc.write_header().unwrap().write_image_data(&[200; 16 * 16 * 3]).unwrap();
    }
    out
}

fn transparent_png_bytes() -> Vec<u8> {
    let mut out = Vec::new();
    {
        let mut enc = png::Encoder::new(&mut out, 16, 16);
        enc.set_color(png::ColorType::Rgba);
        enc.set_depth(png::BitDepth::Eight);
        enc.write_header().unwrap().write_image_data(&[0; 16 * 16 * 4]).unwrap();
    }
    out
}

impl Net for Server {
    fn resolves(&self, url: &str) -> bool {
        assert_eq!(url, BASE);
        !self.offline
    }

    fn call(&self, method: &str, url: &str, token: Option<&str>, json: Option<&str>) -> Answer {
        assert_eq!((method, token, json), ("GET", None, None));
        match self.ask(url) {
            Say::Json(status, body) => Answer { status, body: body.into_bytes() },
            Say::Status(status) => Answer { status, body: b"Erreur de login : V\xc3\xa9rifier vos identifiants d\xc3\xa9veloppeur !".to_vec() },
            Say::Silent => Answer::none(),
            other => panic!("{other:?} for an API request"),
        }
    }

    fn fetch(&self, url: &str, token: &str, part: &Path, size: u64, _stop: &AtomicBool, _progress: &(dyn Fn(u64) + Sync)) -> Fetched {
        assert_eq!(token, "", "no Authorization header for ScreenScraper");
        assert_eq!(size, if url.contains("/mediaSysteme.php?") { crate::media::system_spine::MAX_FILE } else { MAX_MEDIA_BYTES });
        match self.ask(url) {
            Say::Png => {
                std::fs::write(part, png_bytes()).unwrap();
                Fetched::Done
            }
            Say::Bytes(b) => {
                std::fs::write(part, b).unwrap();
                Fetched::Done
            }
            Say::Text(t) => {
                std::fs::write(part, t).unwrap();
                Fetched::Done
            }
            Say::BrokenPng => {
                std::fs::write(part, &png_bytes()[..40]).unwrap();
                Fetched::Done
            }
            Say::Status(s) | Say::Json(s, _) => Fetched::Status(s),
            Say::Silent => Fetched::Unreachable,
        }
    }
}

/// A clock that only counts: waiting moves it on at once.
#[derive(Default)]
struct FakeClock {
    now: Mutex<Duration>,
    waits: Mutex<Vec<Duration>>,
    /// The wall clock for the day's counts (0: the real one); a test's server may move it past midnight.
    unix: std::sync::Arc<std::sync::atomic::AtomicU64>,
}

impl Clock for FakeClock {
    fn now(&self) -> Duration {
        *self.now.lock().unwrap()
    }

    fn unix(&self) -> u64 {
        match self.unix.load(std::sync::atomic::Ordering::SeqCst) {
            0 => now_unix(),
            u => u,
        }
    }

    fn wait(&self, d: Duration, stop: &dyn Fn() -> bool) -> bool {
        self.waits.lock().unwrap().push(d);
        *self.now.lock().unwrap() += d;
        !stop()
    }
}

fn test_dev() -> Dev {
    Dev { id: "devid-test".into(), password: "devpw&test".into(), softname: "pocket-ui-test".into() }
}

struct Card {
    _dir: TestDir,
    data: PathBuf,
    roms: PathBuf,
}

fn card(label: &str) -> Card {
    let dir = TestDir::new(&format!("screenscraper-{label}"));
    let data = dir.join("data");
    let roms = dir.join("roms");
    std::fs::create_dir_all(&data).unwrap();
    Card { data, roms, _dir: dir }
}

impl Card {
    /// A game file of `system` with made-up bytes (each name its own).
    fn game(&self, system: &str, file: &str, bytes: &[u8]) -> (String, PathBuf) {
        let d = self.roms.join(system);
        std::fs::create_dir_all(&d).unwrap();
        let p = d.join(file);
        let mut content = file.as_bytes().to_vec();
        content.extend_from_slice(bytes);
        std::fs::write(&p, content).unwrap();
        (system.to_string(), p)
    }
}

/// A run signed in as "player" (`ssuserInfos` first: a guest has none, `a_guest_asks_no_account_and_takes_its_limits_from_the_game`).
fn run(server: &Server, clock: &FakeClock, card: &Card, games: &[(String, PathBuf)], want: &[Face], stop: &(dyn Fn() -> bool + Sync)) -> Run {
    let mut client = Client::new(server, clock, BASE, test_dev(), Some(player())).unwrap();
    run_until(&mut client, &card.data, games, want, &|_| {}, stop)
}

fn player() -> Login {
    Login { user: "player".into(), password: "p&w d".into() }
}

fn never() -> bool {
    false
}

#[test]
fn the_id_is_unpacked_as_build_rs_packs_it_and_absent_builds_have_no_screenscraper() {
    let packed: String = screenscraper_mask(b"1234\npass word\npocket-ui").iter().map(|b| format!("{b:02x}")).collect();
    assert!(!packed.contains("pass"), "not as plain text in the binary");
    let dev = unpack_dev(&packed).unwrap();
    assert_eq!((dev.id.as_str(), dev.password.as_str(), dev.softname.as_str()), ("1234", "pass word", "pocket-ui"));
    assert!(!format!("{dev:?}").contains("pass"), "Debug never shows the password");
    for bad in ["", "0", "zz", &packed[..packed.len() - 1]] {
        assert_eq!(unpack_dev(bad), None, "{bad}");
    }
    // Only a build with the id has the feature (the gate's and every developer's build: none).
    assert_eq!(available(), !include_str!(concat!(env!("OUT_DIR"), "/screenscraper_dev.txt")).trim().is_empty());
    // build.rs never prints it, not even masked: a `cargo:` line stays in the build's output file.
    let script = include_str!("../build.rs");
    let body = &script[script.find("fn screenscraper_dev").unwrap()..script.find("/// Everything the script does").unwrap()];
    assert!(!body.contains("rustc-env") && !body.contains("println!(\"{") && !body.contains("eprintln"), "the id goes into a file, never into a printed line");
}

#[test]
fn the_players_login_is_private_and_can_be_forgotten() {
    use std::os::unix::fs::PermissionsExt;
    let c = card("login");
    assert_eq!(login(&c.data), None);
    let l = Login { user: "player".into(), password: "s3cret pass".into() };
    save_login(&c.data, &l).unwrap();
    assert_eq!(login(&c.data), Some(l.clone()));
    let file = c.data.join("screenscraper/login");
    assert_eq!(std::fs::metadata(&file).unwrap().permissions().mode() & 0o777, 0o600);
    assert!(!format!("{l:?}").contains("s3cret"));
    assert!(save_login(&c.data, &Login { user: "a\nb".into(), password: "x".into() }).is_err());
    assert!(save_login(&c.data, &Login { user: "a".into(), password: String::new() }).is_err());
    forget_login(&c.data);
    assert_eq!(login(&c.data), None);
}

#[test]
fn box_art_and_pictures_land_where_the_library_reads_them_the_new_faces_beside_them() {
    let d = Path::new("/data");
    let rom = Path::new("/roms/gba/Golden Sun (USA).gba");
    assert_eq!(path(d, Face::Cover, "gba", rom), crate::covers::cover_path(d, "gba", rom));
    assert_eq!(path(d, Face::Snap, "gba", rom), crate::game_pictures::path(d, crate::game_pictures::Kind::Snap, "gba", rom));
    assert_eq!(path(d, Face::Title, "gba", rom), crate::game_pictures::path(d, crate::game_pictures::Kind::Title, "gba", rom));
    assert_eq!(path(d, Face::BoxBack, "gba", rom), Path::new("/data/boxbacks/gba/Golden Sun (USA).png"));
    let folders: std::collections::HashSet<&str> = Face::ALL.iter().map(|f| f.folder()).collect();
    assert_eq!(folders.len(), Face::ALL.len(), "one folder each");
    for f in Face::ALL {
        assert_eq!(Face::from_media(f.media()), Some(f));
        assert!(crate::image::size_ok(f.max_edge(), f.max_edge()), "{f:?} is asked for at a size pocket-ui decodes");
    }
}

#[test]
fn regions_follow_the_rom_then_world_us_europe() {
    assert_eq!(rom_regions("Pokemon (USA, Europe) (Rev 1)"), ["us", "eu"]);
    assert_eq!(rom_regions("Mario (J) [!]"), ["jp"]);
    assert_eq!(rom_regions("Tetris (World)"), ["wor"]);
    assert_eq!(rom_regions("Zelda (Germany)"), ["de"]);
    assert!(rom_regions("homebrew").is_empty());
    let m = |kind: &str, region: &str| Media { kind: kind.into(), region: region.into(), support: None, format: "png".into() };
    let medias = [m("box-2D", "jp"), m("box-2D", "us"), m("box-2D", "eu"), m("box-2D-back", "jp")];
    let pick = |rom: &[String], stem: &str, face| pick_media(&medias, face, &region_order(rom, stem), 1).map(|m| m.region.clone());
    assert_eq!(pick(&[], "Game (Europe)", Face::Cover).as_deref(), Some("eu"), "the ROM's region first");
    assert_eq!(pick(&["jp".into()], "Game (Europe)", Face::Cover).as_deref(), Some("jp"), "what ScreenScraper says of the ROM beats the name");
    assert_eq!(pick(&[], "Game", Face::Cover).as_deref(), Some("us"), "no region: wor, then us");
    assert_eq!(pick(&[], "Game (France)", Face::Cover).as_deref(), Some("us"), "no French box: the fallbacks");
    assert_eq!(pick(&[], "Game (USA)", Face::BoxBack).as_deref(), Some("jp"), "any box back beats none");
    assert_eq!(pick(&[], "Game", Face::SupportTexture), None);
}

#[test]
fn the_accounts_limits_are_read_and_kept() {
    let q = parse_user(USER.as_bytes()).unwrap();
    assert_eq!(q, Quota { user: "player".into(), max_threads: 1, max_kbps: 256, per_min: 30, per_day: 20000, ko_per_day: 2000, today: 12, ko_today: 3 });
    assert_eq!(q.gap(), Duration::from_secs(2));
    assert_eq!(q.day_over(), None);
    assert_eq!(Quota { today: 20000, ..q.clone() }.day_over(), Some(Refusal::QuotaToday));
    assert_eq!(Quota { ko_today: 2000, ..q.clone() }.day_over(), Some(Refusal::UnknownToday));
    assert_eq!(Quota::default().gap(), DEFAULT_GAP, "unknown limit: a careful pace");
    // The documentation's other spelling, and numbers as numbers.
    let v: Value = serde_json::json!({"maxrequestsperdmin": 15, "maxthreads": 2});
    assert_eq!((Quota::from_ssuser(&v).per_min, Quota::from_ssuser(&v).max_threads), (15, 2));
}

#[test]
fn every_status_of_the_api_has_its_meaning() {
    let dev_text = "Erreur de login : Vérifier vos identifiants développeur !".as_bytes();
    assert_eq!(refusal_for(401, b"", false), Some(Refusal::Busy));
    assert_eq!(refusal_for(403, dev_text, false), Some(Refusal::DevRefused));
    assert_eq!(refusal_for(403, dev_text, true), Some(Refusal::DevRefused), "the developer's text wins");
    assert_eq!(refusal_for(403, b"Erreur de login", true), Some(Refusal::LoginRefused));
    assert_eq!(refusal_for(423, b"", false), Some(Refusal::Closed));
    assert_eq!(refusal_for(426, b"", false), Some(Refusal::Outdated));
    assert_eq!(refusal_for(430, b"", false), Some(Refusal::QuotaToday));
    assert_eq!(refusal_for(431, b"", false), Some(Refusal::UnknownToday));
    for status in [200, 400, 404, 429, 500, 0] {
        assert_eq!(refusal_for(status, b"", false), None, "{status} is about one request");
    }
    let all = [Refusal::Busy, Refusal::DevRefused, Refusal::LoginRefused, Refusal::Closed, Refusal::Outdated, Refusal::QuotaToday, Refusal::UnknownToday, Refusal::Unreachable];
    for r in all {
        assert!(r.message().ends_with('.') && r.message().len() < 110, "{r:?}: a short sentence for the player");
        assert_eq!(Refusal::from_code(r.code()), Some(r));
        assert!(!r.message().contains("43"), "no status numbers on screen");
    }
}

#[test]
fn the_day_ends_at_the_french_midnight_or_later_never_before() {
    // 24.11.2026 10:00 UTC → 25.11. 00:00 in France (UTC+1) = 24.11. 23:00 UTC.
    let now = 1_795_514_400; // 2026-11-24T10:00:00Z
    assert_eq!(next_french_day(now), 1_795_561_200);
    // Just before midnight in France, the next day is an hour away.
    assert_eq!(next_french_day(1_795_561_199), 1_795_561_200);
    assert_eq!(next_french_day(1_795_561_200), 1_795_561_200 + 86_400);
}

#[test]
fn the_index_keeps_what_was_found_and_forgets_a_changed_file() {
    let c = card("index");
    let id = Identity { crc: 0x36C0_8112, size: 4, alt: None, name: "a.gba".into() };
    let mut index = Index::default();
    let medias = vec![Media { kind: "box-2D-back".into(), region: "eu".into(), support: None, format: "png".into() }];
    index.set("a", &id, Entry::Found { game: 19512, system: 10, medias: medias.clone(), rom_regions: vec!["eu".into()], rom_support: RomSupport::Disc(0), series: Series { families: vec!["Test Quest".into()], number: Some(2) } });
    index.set("b", &id, Entry::Missing);
    index.save(&c.data, "gba").unwrap();
    let back = Index::load(&c.data, "gba");
    assert_eq!(back, index);
    assert_eq!(back.get("a", &id), Some(&Entry::Found { game: 19512, system: 10, medias, rom_regions: vec!["eu".into()], rom_support: RomSupport::Disc(0), series: Series { families: vec!["Test Quest".into()], number: Some(2) } }));
    assert_eq!(back.get("a", &Identity { crc: 1, ..id.clone() }), None, "another file under the same name");
    assert_eq!(back.get("b", &id), Some(&Entry::Missing));
    forget(&c.data, "gba", Path::new("/roms/gba/b.gba"));
    assert_eq!(Index::load(&c.data, "gba").get("b", &id), None);
}

#[test]
fn a_game_is_asked_for_by_its_checksum_and_its_pictures_land_on_the_card() {
    let c = card("found");
    let game = c.game("gba", "Test Quest (Europe).gba", &[7; 64]);
    let server = Server::usual();
    let clock = FakeClock::default();
    let r = run(&server, &clock, &c, std::slice::from_ref(&game), &Face::ALL, &never);
    // Preferred support-texture succeeds, so secondary support-2D is skipped (7 pictures, not 8).
    assert_eq!(r, Run { asked: 1, found: 1, pictures: 7, no_checksum: 0, held: 0, ended: Ended::Done });
    let asked = server.asked();
    assert_eq!(server.endpoints()[..2], ["ssuserInfos.php", "jeuInfos.php"]);
    let crc = crate::rom_id::checksums("gba", &game.1).unwrap().unwrap().crc;
    let q = &asked[1].query;
    assert_eq!(q["crc"], format!("{crc:08X}"));
    assert_eq!(q["romtaille"], std::fs::metadata(&game.1).unwrap().len().to_string());
    assert_eq!(q["systemeid"], "12");
    assert_eq!(q["romnom"], "Test Quest (Europe).gba");
    assert_eq!(q["romtype"], "rom");
    for a in &asked {
        assert_eq!((a.query["devid"].as_str(), a.query["devpassword"].as_str(), a.query["softname"].as_str()), ("devid-test", "devpw&test", "pocket-ui-test"));
        assert_eq!(a.query["output"], "json");
        assert_eq!((a.query["ssid"].as_str(), a.query["sspassword"].as_str()), ("player", "p&w d"), "the login with every request");
    }
    // The ROM is European: the European box, back and preferred label; what has no European one, its fallback.
    assert_eq!(server.media(), ["box-2D(eu)", "ss(wor)", "sstitle(wor)", "box-2D-back(eu)", "box-2D-side(us)", "box-texture(jp)", "support-texture(eu)"]);
    for a in asked.iter().filter(|a| a.endpoint == "mediaJeu.php") {
        assert_eq!((a.query["jeuid"].as_str(), a.query["systemeid"].as_str(), a.query["outputformat"].as_str()), ("19512", "12", "png"));
        assert!(a.query["maxwidth"].parse::<u32>().unwrap() <= 2048);
    }
    for f in Face::ALL {
        let p = path(&c.data, f, "gba", &game.1);
        if f == Face::Support {
            assert!(!p.exists(), "secondary support-2D skipped when preferred support-texture succeeded");
        } else {
            assert!(crate::image::png_size(&p).is_some(), "{f:?} at {}", p.display());
        }
        assert!(!p.with_extension("part").exists());
    }
    // Shown by the library as it is: the cover is the one the shelf reads.
    assert_eq!(crate::covers::active_cover_path(&c.data, "gba", &game.1), path(&c.data, Face::Cover, "gba", &game.1));
    assert!(matches!(Index::load(&c.data, "gba").get("Test Quest (Europe)", &identity("gba", &game.1, None).unwrap()), Some(Entry::Found { game: 19512, .. })));
}

#[test]
fn one_request_at_a_time_at_the_accounts_pace() {
    let c = card("pace");
    let games = [c.game("gba", "A (USA).gba", &[1; 32]), c.game("gba", "B (USA).gba", &[2; 32])];
    let server = Server::usual();
    let clock = FakeClock::default();
    let r = run(&server, &clock, &c, &games, &[Face::Cover, Face::BoxBack], &never);
    assert_eq!((r.found, r.pictures, r.ended), (2, 4, Ended::Done));
    let n = server.asked().len();
    assert_eq!(n, 1 + 2 * 3);
    // 30 a minute: every request after the first waits 2 s (the fake clock does not move by itself).
    assert_eq!(*clock.waits.lock().unwrap(), vec![Duration::from_secs(2); n - 1]);
}

#[test]
fn downloads_keep_to_the_accounts_speed() {
    let c = card("speed");
    let game = c.game("gba", "A (USA).gba", &[1; 32]);
    let user = USER.replace("\"maxdownloadspeed\": \"256\"", "\"maxdownloadspeed\": \"1\"");
    let found = FOUND.replace("\"maxdownloadspeed\": \"256\"", "\"maxdownloadspeed\": \"1\"");
    let server = Server::new(move |a, _| match a.endpoint.as_str() {
        "ssuserInfos.php" => Say::Json(200, user.clone()),
        "jeuInfos.php" => Say::Json(200, found.clone()),
        _ => Say::Png,
    });
    let clock = FakeClock::default();
    run(&server, &clock, &c, std::slice::from_ref(&game), &[Face::Cover], &never);
    // 1 KB/s: the picture's bytes in milliseconds.
    let bytes = png_bytes().len() as u64;
    assert!(clock.waits.lock().unwrap().contains(&Duration::from_millis(bytes * 1000 / 1024)), "{:?}", clock.waits.lock().unwrap());
}

#[test]
fn a_players_own_cover_and_pictures_already_there_are_never_asked_for() {
    let c = card("kept");
    let game = c.game("gba", "A (USA).gba", &[1; 32]);
    let cover = path(&c.data, Face::Cover, "gba", &game.1);
    std::fs::create_dir_all(cover.parent().unwrap()).unwrap();
    std::fs::write(&cover, b"the libretro cover").unwrap();
    let server = Server::usual();
    let clock = FakeClock::default();
    run(&server, &clock, &c, std::slice::from_ref(&game), &[Face::Cover, Face::BoxBack], &never);
    assert_eq!(server.media(), ["box-2D-back(eu)"], "no US back: the European one");
    assert_eq!(std::fs::read(&cover).unwrap(), b"the libretro cover");
    // All there: not even the account is asked.
    let server = Server::usual();
    run(&server, &clock, &c, std::slice::from_ref(&game), &[Face::Cover, Face::BoxBack], &never);
    assert!(server.asked().is_empty());
}

#[test]
fn an_unknown_game_is_not_asked_for_again_until_its_file_changes() {
    let c = card("missing");
    let game = c.game("gba", "Homebrew.gba", &[3; 32]);
    let server = Server::new(|a, _| match a.endpoint.as_str() {
        "ssuserInfos.php" => Say::Json(200, USER.into()),
        _ => Say::Status(404),
    });
    let clock = FakeClock::default();
    let r = run(&server, &clock, &c, std::slice::from_ref(&game), &[Face::Cover], &never);
    assert_eq!((r.asked, r.found, r.ended), (1, 0, Ended::Done));
    let again = Server::new(|_, _| panic!("asked again"));
    let r = run(&again, &clock, &c, std::slice::from_ref(&game), &[Face::Cover], &never);
    assert_eq!((r.asked, r.ended), (0, Ended::Done));
    assert!(again.asked().is_empty(), "not even the account");
    // A new dump under the same name is asked for.
    std::fs::write(&game.1, b"another dump").unwrap();
    let server = Server::usual();
    let r = run(&server, &clock, &c, std::slice::from_ref(&game), &[Face::Cover], &never);
    assert_eq!((r.asked, r.found, r.pictures), (1, 1, 1));
}

#[test]
fn a_headered_rom_is_asked_for_again_without_its_header() {
    let c = card("header");
    let mut nes = b"NES\x1a".to_vec();
    nes.extend_from_slice(&[0; 12]);
    nes.extend_from_slice(&[9; 4096]);
    let game = c.game("nes", "Game (USA).nes", &[]);
    std::fs::write(&game.1, &nes).unwrap();
    let server = Server::new(|a, nth| match (a.endpoint.as_str(), nth) {
        ("ssuserInfos.php", _) => Say::Json(200, USER.into()),
        ("jeuInfos.php", 0) => Say::Status(404),
        ("jeuInfos.php", _) => Say::Json(200, FOUND.into()),
        _ => Say::Png,
    });
    let clock = FakeClock::default();
    let r = run(&server, &clock, &c, std::slice::from_ref(&game), &[Face::Cover], &never);
    assert_eq!((r.asked, r.found, r.pictures), (1, 1, 1));
    let sizes: Vec<String> = server.asked().iter().filter(|a| a.endpoint == "jeuInfos.php").map(|a| a.query["romtaille"].clone()).collect();
    assert_eq!(sizes, [nes.len().to_string(), (nes.len() - 16).to_string()]);
    assert_eq!(server.asked().iter().filter(|a| a.endpoint == "jeuInfos.php").nth(1).unwrap().query["systemeid"], "3");
}

#[test]
fn games_without_a_checksum_cost_no_request() {
    let c = card("no-checksum");
    let games = [c.game("gba", "Several.rar", &[0; 16]), c.game("unknownsys", "x.bin", &[1; 8])];
    let server = Server::new(|_, _| panic!("no request for these"));
    let clock = FakeClock::default();
    let r = run(&server, &clock, &c, &games, &[Face::Cover], &never);
    assert_eq!((r.no_checksum, r.asked, r.ended), (2, 0, Ended::Done));
}

#[test]
fn quota_and_unknown_games_end_the_day_until_france_has_a_new_one() {
    for (status, why) in [(430, Refusal::QuotaToday), (431, Refusal::UnknownToday)] {
        let c = card("day");
        let games = [c.game("gba", "A (USA).gba", &[1; 32]), c.game("gba", "B (USA).gba", &[2; 32])];
        let server = Server::new(move |a, _| match a.endpoint.as_str() {
            "ssuserInfos.php" => Say::Json(200, USER.into()),
            _ => Say::Status(status),
        });
        let clock = FakeClock::default();
        let r = run(&server, &clock, &c, &games, &[Face::Cover], &never);
        assert_eq!(r.ended, Ended::Refused(why));
        assert_eq!(server.endpoints(), ["ssuserInfos.php", "jeuInfos.php"], "{status}: nothing more today");
        assert!(why.message().contains("tomorrow"), "{}", why.message());
        assert_eq!(day_over(&c.data, Some(&player()), now_unix()), Some(why));
        assert_eq!(day_over(&c.data, Some(&player()), next_french_day(now_unix())), None, "tomorrow it goes on");
        // A new run today asks nothing.
        let quiet = Server::new(|_, _| panic!("asked on a day that is over"));
        assert_eq!(run(&quiet, &clock, &c, &games, &[Face::Cover], &never).ended, Ended::Refused(why));
    }
}

#[test]
fn the_days_count_is_kept_before_the_server_has_to_say_so() {
    let c = card("count");
    let games = [c.game("gba", "A (USA).gba", &[1; 32])];
    let user = USER.replace("\"requeststoday\": \"12\"", "\"requeststoday\": \"20000\"");
    let server = Server::new(move |_, _| Say::Json(200, user.clone()));
    let clock = FakeClock::default();
    let r = run(&server, &clock, &c, &games, &[Face::Cover], &never);
    assert_eq!(r.ended, Ended::Refused(Refusal::QuotaToday));
    assert_eq!(server.endpoints(), ["ssuserInfos.php"]);
    // Counted here between the answers (a picture's answer has no counts): the last one allowed goes, nothing after it.
    let c = card("count2");
    let games = [c.game("gba", "A (USA).gba", &[1; 32]), c.game("gba", "B (USA).gba", &[2; 32])];
    let user = USER.replace("\"requeststoday\": \"12\"", "\"requeststoday\": \"19998\"");
    let found = FOUND.replace("\"requeststoday\": \"13\"", "\"requeststoday\": \"19999\"");
    let server = Server::new(move |a, _| match a.endpoint.as_str() {
        "ssuserInfos.php" => Say::Json(200, user.clone()),
        "jeuInfos.php" => Say::Json(200, found.clone()),
        _ => Say::Png,
    });
    let r = run(&server, &clock, &c, &games, &[Face::Cover], &never);
    assert_eq!(r.ended, Ended::Refused(Refusal::QuotaToday));
    // The answer said 19 999: the picture is the 20 000th, the second game's question would be one too many.
    assert_eq!(server.endpoints(), ["ssuserInfos.php", "jeuInfos.php", "mediaJeu.php"]);
}

#[test]
fn too_many_at_once_is_waited_out_twice_then_the_run_ends() {
    let c = card("busy");
    let game = c.game("gba", "A (USA).gba", &[1; 32]);
    let server = Server::new(|a, nth| match (a.endpoint.as_str(), nth) {
        ("ssuserInfos.php", _) => Say::Json(200, USER.into()),
        ("jeuInfos.php", 0 | 1) => Say::Status(429),
        ("jeuInfos.php", _) => Say::Json(200, FOUND.into()),
        _ => Say::Png,
    });
    let clock = FakeClock::default();
    let r = run(&server, &clock, &c, std::slice::from_ref(&game), &[Face::Cover], &never);
    assert_eq!((r.found, r.pictures, r.ended), (1, 1, Ended::Done));
    assert_eq!(clock.waits.lock().unwrap().iter().filter(|w| **w == BUSY_WAIT).count(), 2);
    let c = card("busy2");
    let game = c.game("gba", "A (USA).gba", &[1; 32]);
    let server = Server::new(|a, _| match a.endpoint.as_str() {
        "ssuserInfos.php" => Say::Json(200, USER.into()),
        _ => Say::Status(429),
    });
    let r = run(&server, &clock, &c, std::slice::from_ref(&game), &[Face::Cover], &never);
    assert_eq!(r.ended, Ended::Refused(Refusal::Busy));
    assert_eq!(server.endpoints().len(), 1 + 1 + BUSY_RETRIES);
    assert_eq!(day_over(&c.data, Some(&player()), now_unix()), None, "busy is not the end of the day");
}

#[test]
fn closed_refused_and_outdated_end_the_run_with_a_line_for_the_player() {
    for (status, on, why) in [
        (401, "ssuserInfos.php", Refusal::Busy),
        (403, "ssuserInfos.php", Refusal::DevRefused),
        (423, "jeuInfos.php", Refusal::Closed),
        (426, "jeuInfos.php", Refusal::Outdated),
        (430, "mediaJeu.php", Refusal::QuotaToday),
    ] {
        let c = card("refused");
        let games = [c.game("gba", "A (USA).gba", &[1; 32]), c.game("gba", "B (USA).gba", &[2; 32])];
        let server = Server::new(move |a, _| match a.endpoint.as_str() {
            e if e == on => Say::Status(status),
            "ssuserInfos.php" => Say::Json(200, USER.into()),
            "jeuInfos.php" => Say::Json(200, FOUND.into()),
            _ => Say::Png,
        });
        let clock = FakeClock::default();
        let r = run(&server, &clock, &c, &games, &[Face::Cover], &never);
        assert_eq!(r.ended, Ended::Refused(why), "{status} on {on}");
        assert_eq!(server.endpoints().last().map(String::as_str), Some(on), "{status}: nothing after it");
        assert!(!c.data.join("covers/gba/A (USA).part").exists());
    }
}

#[test]
fn a_wrong_login_says_so() {
    let c = card("badlogin");
    let game = c.game("gba", "A (USA).gba", &[1; 32]);
    let server = Server::new(|a, _| {
        assert_eq!((a.query["ssid"].as_str(), a.query["sspassword"].as_str()), ("player", "p&w d"));
        Say::Json(403, "Erreur de login : Vérifier vos identifiants !".into())
    });
    let clock = FakeClock::default();
    let mut client = Client::new(&server, &clock, BASE, test_dev(), Some(Login { user: "player".into(), password: "p&w d".into() })).unwrap();
    let r = run_until(&mut client, &c.data, std::slice::from_ref(&game), &[Face::Cover], &|_| {}, &never);
    assert_eq!(r.ended, Ended::Refused(Refusal::LoginRefused));
}

#[test]
fn a_silent_server_ends_the_run_after_three_and_marks_nothing() {
    let c = card("silent");
    let games: Vec<_> = (0..5).map(|i| c.game("gba", &format!("G{i} (USA).gba"), &[i; 32])).collect();
    let server = Server::new(|a, _| match a.endpoint.as_str() {
        "ssuserInfos.php" => Say::Json(200, USER.into()),
        _ => Say::Silent,
    });
    let clock = FakeClock::default();
    let r = run(&server, &clock, &c, &games, &[Face::Cover], &never);
    assert_eq!(r.ended, Ended::Refused(Refusal::Unreachable));
    assert_eq!(server.endpoints().len(), 1 + GIVE_UP_AFTER);
    assert!(Index::load(&c.data, "gba").is_empty(), "no game marked unknown");
    assert_eq!(day_over(&c.data, Some(&player()), now_unix()), None);
}

#[test]
fn a_stopped_run_goes_on_where_it_stopped() {
    let c = card("resume");
    let games = [c.game("gba", "A (USA).gba", &[1; 32]), c.game("gba", "B (USA).gba", &[2; 32])];
    let server = Server::usual();
    let clock = FakeClock::default();
    // Stop once the first game's back is in: the second game is not asked for.
    let back_a = path(&c.data, Face::BoxBack, "gba", &games[0].1);
    let stop = || back_a.exists();
    let r = run(&server, &clock, &c, &games, &[Face::BoxBack, Face::SupportTexture], &stop);
    assert_eq!(r.ended, Ended::Stopped);
    assert_eq!(server.endpoints(), ["ssuserInfos.php", "jeuInfos.php", "mediaJeu.php"]);
    // The next run: the first game's id is known (no jeuInfos for it), its missing picture comes, then the second game.
    let server = Server::usual();
    let r = run(&server, &clock, &c, &games, &[Face::BoxBack, Face::SupportTexture], &never);
    assert_eq!((r.asked, r.ended), (1, Ended::Done));
    assert_eq!(server.endpoints(), ["ssuserInfos.php", "mediaJeu.php", "jeuInfos.php", "mediaJeu.php", "mediaJeu.php"]);
    for g in &games {
        for f in [Face::BoxBack, Face::SupportTexture] {
            assert!(path(&c.data, f, "gba", &g.1).exists());
        }
    }
}

#[test]
fn a_stop_while_waiting_ends_the_run_at_once() {
    let c = card("stopwait");
    let game = c.game("gba", "A (USA).gba", &[1; 32]);
    let server = Server::usual();
    let clock = FakeClock::default();
    let waited = || !clock.waits.lock().unwrap().is_empty();
    let r = run(&server, &clock, &c, std::slice::from_ref(&game), &[Face::Cover], &waited);
    assert_eq!(r.ended, Ended::Stopped);
    assert_eq!(server.endpoints(), ["ssuserInfos.php"], "the pause before the next request was cut short");
}

#[test]
fn no_picture_or_a_broken_one_leaves_nothing_behind() {
    let c = card("nomedia");
    let game = c.game("gba", "A (USA).gba", &[1; 32]);
    let server = Server::new(|a, _| match a.endpoint.as_str() {
        "ssuserInfos.php" => Say::Json(200, USER.into()),
        "jeuInfos.php" => Say::Json(200, FOUND.into()),
        _ if a.query["media"].starts_with("box-2D(") => Say::Text("NOMEDIA"),
        _ => Say::Status(404),
    });
    let clock = FakeClock::default();
    let r = run(&server, &clock, &c, std::slice::from_ref(&game), &[Face::Cover, Face::BoxBack], &never);
    assert_eq!((r.found, r.pictures, r.ended), (1, 0, Ended::Done));
    let dir = c.data.join("covers/gba");
    let left: Vec<_> = std::fs::read_dir(&dir).map(|d| d.flatten().map(|e| e.file_name()).collect()).unwrap_or_default();
    assert!(left.is_empty(), "{left:?}");
    assert!(!c.data.join("boxbacks/gba").read_dir().is_ok_and(|mut d| d.next().is_some()));
}

#[test]
fn an_error_page_instead_of_the_game_is_asked_again_next_time() {
    let c = card("errpage");
    let game = c.game("gba", "A (USA).gba", &[1; 32]);
    let server = Server::new(|a, _| match a.endpoint.as_str() {
        "ssuserInfos.php" => Say::Json(200, USER.into()),
        _ => Say::Json(200, "Erreur : Serveur en maintenance".into()),
    });
    let clock = FakeClock::default();
    let r = run(&server, &clock, &c, std::slice::from_ref(&game), &[Face::Cover], &never);
    assert_eq!((r.asked, r.found, r.ended), (1, 0, Ended::Done));
    assert!(Index::load(&c.data, "gba").is_empty());
}

#[test]
fn only_https_is_spoken() {
    let server = Server::usual();
    let clock = FakeClock::default();
    assert!(Client::new(&server, &clock, "http://api.screenscraper.fr/api2", test_dev(), None).is_none());
    assert!(Client::new(&server, &clock, API, test_dev(), None).is_some());
    assert!(API.starts_with("https://"));
}

#[test]
fn the_credit_line_names_the_source_and_licence() {
    assert_eq!(CREDIT, "Data and media: ScreenScraper.fr (CC BY-NC-SA 4.0)");
}

/// The files this module reads (the login, a system's index, the day's state) cut, flipped, empty, missing or not UTF-8
/// (`file_faults`): no panic; the valid ones read; a broken login is no login, a broken state ends no day, a broken index
/// line is a game asked for again.
#[test]
fn file_source_rule_screenscraper_login_index_and_state() {
    let c = card("faults");
    let d = c.data.join(DIR);
    let game = c.game("gba", "A (USA).gba", &[1; 32]);
    save_login(&c.data, &Login { user: "player".into(), password: "pw".into() }).unwrap();
    run(&Server::usual(), &FakeClock::default(), &c, std::slice::from_ref(&game), &[Face::BoxBack], &never);
    let mut day = Ledger::load(&c.data, &quota_of(Some(&player())), now_unix()).unwrap();
    day.over = Some(Refusal::QuotaToday);
    day.save(&c.data, &quota_of(Some(&player())));
    let seeds: Vec<(&str, Vec<u8>)> = ["login", "gba.tsv", "day.json"].iter().map(|f| (*f, std::fs::read(d.join(f)).unwrap())).collect();
    let id = identity("gba", &game.1, None).unwrap();
    for (file, seed) in &seeds {
        for (label, bytes) in crate::file_faults::faults(seed) {
            let _ = std::fs::remove_file(d.join(file));
            if let Some(b) = &bytes {
                std::fs::write(d.join(file), b).unwrap();
            }
            match *file {
                "login" => {
                    let l = login(&c.data);
                    if label == "valid" {
                        assert_eq!(l.as_ref().map(|l| l.user.as_str()), Some("player"));
                    }
                    if matches!(label.as_str(), "missing" | "empty" | "encoding") {
                        assert_eq!(l, None, "{label}");
                    }
                    assert!(l.is_none_or(|l| !l.user.is_empty() && !l.password.is_empty()), "{label}");
                }
                "gba.tsv" => {
                    let index = Index::load(&c.data, "gba");
                    if label == "valid" {
                        assert!(matches!(index.get("A (USA)", &id), Some(Entry::Found { game: 19512, .. })));
                    }
                    if matches!(label.as_str(), "missing" | "empty" | "encoding") {
                        assert!(index.is_empty(), "{label}");
                    }
                    // A run over whatever is there finishes; the picture is on the card already.
                    let _ = std::fs::remove_file(d.join("day.json"));
                    let r = run(&Server::usual(), &FakeClock::default(), &c, std::slice::from_ref(&game), &[Face::BoxBack, Face::Support], &never);
                    assert!(matches!(r.ended, Ended::Done), "{label}: {r:?}");
                    let _ = std::fs::remove_file(path(&c.data, Face::Support, "gba", &game.1));
                    std::fs::write(d.join("day.json"), &seeds[2].1).unwrap();
                }
                _ => {
                    // A day's file that is there and can't be read holds every request back (a broken
                    // card must not start the day afresh); none at all is a new day.
                    let why = day_over(&c.data, Some(&player()), now_unix());
                    match label.as_str() {
                        "valid" => assert_eq!(why, Some(Refusal::QuotaToday)),
                        "missing" => assert_eq!(why, None, "{label}"),
                        "empty" | "encoding" => assert_eq!(why, Some(Refusal::DayDone), "{label}"),
                        _ => {}
                    }
                }
            }
        }
        std::fs::write(d.join(file), seed).unwrap();
    }
}

/// Live run 26.11.2026: ScreenScraper answers a guest's `ssuserInfos` with 403 "Vérifier les identifiants
/// utilisateurs", which ended every guest's run as "doesn't accept this pocket-ui version". A guest asks for the game
/// straight away and takes the day's numbers from its answer.
#[test]
fn a_guest_asks_no_account_and_takes_its_limits_from_the_game() {
    let c = card("guest");
    let game = c.game("gba", "Test Quest (Europe).gba", &[7; 64]);
    let server = Server::new(|a, _| match a.endpoint.as_str() {
        "ssuserInfos.php" => Say::Json(403, "Erreur de login : Vérifier les identifiants utilisateurs !".into()),
        "jeuInfos.php" => Say::Json(200, FOUND.into()),
        _ => Say::Png,
    });
    let clock = FakeClock::default();
    let mut client = Client::new(&server, &clock, BASE, test_dev(), None).unwrap();
    assert!(!client.signed_in());
    let r = run_until(&mut client, &c.data, std::slice::from_ref(&game), &[Face::BoxSide], &|_| {}, &never);
    assert_eq!(r.ended, Ended::Done);
    assert_eq!(r.pictures, 1);
    assert_eq!(server.endpoints(), ["jeuInfos.php", "mediaJeu.php"], "no ssuserInfos for a guest");
    assert!(server.asked().iter().all(|a| !a.query.contains_key("ssid")), "no login given: none sent");
    assert!(client.quota.per_day > 0, "the day's limit from the game's answer: {:?}", client.quota);
}

/// The two 403 lines of the live API: the developer id's and the player's.
#[test]
fn the_live_403_lines_tell_the_developer_id_from_the_players_login() {
    let dev = "Erreur de login : Vérifier vos identifiants développeur !".as_bytes();
    let user = "Erreur de login : Vérifier les identifiants utilisateurs !".as_bytes();
    assert_eq!(refusal_for(403, dev, true), Some(Refusal::DevRefused));
    assert_eq!(refusal_for(403, user, true), Some(Refusal::LoginRefused));
    assert_eq!(refusal_for(403, dev, false), Some(Refusal::DevRefused));
}

/// Live run 26.11.2026: Link's Awakening DX in the Game Boy folder is ScreenScraper's game under the Game Boy Color
/// (10, parent 9); `mediaJeu` by the folder's system answered NOMEDIA for every picture. The pictures are asked by the
/// game's own system, and the index keeps it for the next run.
#[test]
fn pictures_are_asked_by_the_games_own_system() {
    let c = card("gbc-in-gb");
    let game = c.game("gb", "Zelda DX (USA, Europe).gbc", &[9; 64]);
    let found = FOUND.replace(r#""id": "12", "text": "Game Boy Advance""#, r#""id": "10", "parentid": "9", "text": "Game Boy Color""#);
    assert_ne!(found, FOUND, "the fixture names its system");
    let server = Server::new(move |a, _| match a.endpoint.as_str() {
        "ssuserInfos.php" => Say::Json(200, USER.into()),
        "jeuInfos.php" => Say::Json(200, found.clone()),
        _ if a.query["systemeid"] == "10" => Say::Png,
        _ => Say::Text("NOMEDIA"),
    });
    let clock = FakeClock::default();
    let r = run(&server, &clock, &c, std::slice::from_ref(&game), &[Face::BoxSide], &never);
    assert_eq!(r.pictures, 1);
    let asked = server.asked();
    assert_eq!(asked.iter().find(|a| a.endpoint == "jeuInfos.php").unwrap().query["systemeid"], "9", "asked by the folder's system");
    assert_eq!(asked.iter().find(|a| a.endpoint == "mediaJeu.php").unwrap().query["systemeid"], "10", "the picture by the game's");
    let id = identity("gb", &game.1, None).unwrap();
    assert!(matches!(Index::load(&c.data, "gb").get("Zelda DX (USA, Europe)", &id), Some(Entry::Found { system: 10, .. })));
    // A stopped run's next one fetches by the index: the game's system again.
    std::fs::remove_file(path(&c.data, Face::BoxSide, "gb", &game.1)).unwrap();
    let again = Server::new(|a, _| match a.endpoint.as_str() {
        "ssuserInfos.php" => Say::Json(200, USER.into()),
        _ if a.query.get("systemeid").map(String::as_str) == Some("10") => Say::Png,
        _ => Say::Text("NOMEDIA"),
    });
    let r = run(&again, &clock, &c, std::slice::from_ref(&game), &[Face::BoxSide], &never);
    assert_eq!((r.pictures, again.media()), (1, vec!["box-2D-side(us)".to_string()]));
}

/// A picture `jeuInfos` lists that `mediaJeu` doesn't give (NOMEDIA) is not asked for again: each would cost a
/// request on every start.
#[test]
fn a_picture_answered_with_nomedia_is_not_asked_for_again() {
    let c = card("nomedia");
    let game = c.game("gba", "Test Quest (Europe).gba", &[7; 64]);
    let server = Server::new(|a, _| match a.endpoint.as_str() {
        "ssuserInfos.php" => Say::Json(200, USER.into()),
        "jeuInfos.php" => Say::Json(200, FOUND.into()),
        _ if a.query["media"].starts_with("box-2D-back") => Say::Text("NOMEDIA"),
        _ => Say::Png,
    });
    let clock = FakeClock::default();
    let want = [Face::BoxSide, Face::BoxBack];
    let r = run(&server, &clock, &c, std::slice::from_ref(&game), &want, &never);
    assert_eq!(r.pictures, 1);
    assert!(existing(&c.data, Face::BoxBack, "gba", &game.1).is_none(), "NOMEDIA leaves no file");
    let again = Server::usual();
    let r = run(&again, &clock, &c, std::slice::from_ref(&game), &want, &never);
    assert_eq!(r.pictures, 0);
    assert!(again.media().is_empty(), "nothing asked again: {:?}", again.media());
}

/// Europe's boxes are often under `uk` (Mario Kart DS has no `eu`): a European ROM takes those before the US ones.
#[test]
fn a_european_rom_takes_the_uk_box_before_the_us_one() {
    let order = region_order(&["eu".to_string()], "Mario Kart DS (E)");
    let medias = [Media { kind: "box-2D-side".into(), region: "us".into(), support: None, format: "png".into() }, Media { kind: "box-2D-side".into(), region: "uk".into(), support: None, format: "png".into() }];
    assert_eq!(pick_media(&medias, Face::BoxSide, &order, 1).map(|m| m.region.as_str()), Some("uk"));
}

/// The series shelf reads each known game's series from the index (`series_of`): ScreenScraper's `familles` (the main
/// one first, English or world-wide where it has the name, else its first language) and `numeros` when it is a plain
/// number. Old index lines without the two columns still load, without a series.
#[test]
fn a_games_series_is_kept_in_the_index_for_the_series_shelf() {
    let live = include_str!("../testdata/screenscraper/jeuInfos-series.json");
    let (game, quota) = parse_game(live.as_bytes()).unwrap();
    assert_eq!(game.series, Series { families: vec!["Metroid".into()], number: Some(1) });
    assert_eq!(game.system, 12);
    assert!(quota.is_some_and(|q| q.per_day == 10000), "a guest's day from the live answer");
    let named = r#"{"response": {"jeu": {"id": "1", "familles": [
        {"noms": [{"langue": "fr", "text": "Zelda (série)"}], "principale": "0"},
        {"noms": [{"langue": "fr", "text": "La Légende"}, {"langue": "en", "text": "The Legend of Zelda"}], "principale": "1"}],
        "numeros": [{"noms": [{"langue": "fr", "text": "II"}]}]}}}"#;
    let (g, _) = parse_game(named.as_bytes()).unwrap();
    assert_eq!(g.series, Series { families: vec!["The Legend of Zelda".into(), "Zelda (série)".into()], number: None }, "main first, English where there is one; II is no plain number");

    let c = card("series");
    let files = c.data.join(DIR);
    std::fs::create_dir_all(&files).unwrap();
    std::fs::write(files.join("gba.tsv"), "Old Line (USA)\t0000ABCD\t64\t19512 us box-2D-side(us).png\nUnknown (USA)\t0000ABCE\t64\t-\n").unwrap();
    let mut index = Index::load(&c.data, "gba");
    assert!(matches!(index.get("Old Line (USA)", &Identity { crc: 0xABCD, size: 64, alt: None, name: String::new() }), Some(Entry::Found { series, .. }) if *series == Series::default()));
    index.set("Metroid - Zero Mission (USA)", &Identity { crc: 1, size: 2, alt: None, name: String::new() }, Entry::Found { game: game.id, system: 0, medias: game.medias.clone(), rom_regions: Vec::new(), rom_support: RomSupport::Disc(0), series: game.series.clone() });
    index.save(&c.data, "gba").unwrap();
    let series = series_of(&c.data, "gba");
    assert_eq!(series.len(), 1, "only games with a series: {series:?}");
    assert_eq!(series["Metroid - Zero Mission (USA)"], (vec!["Metroid".to_string()], Some(1)));
}

fn guest_run(server: &Server, clock: &FakeClock, card: &Card, games: &[(String, PathBuf)], want: &[Face]) -> Run {
    let mut client = Client::new(server, clock, BASE, test_dev(), None).unwrap();
    run_until(&mut client, &card.data, games, want, &|_| {}, &never)
}

// The earlier media tests ran directly on lists with no card artwork. Exercise the library's pass selection
// with both sources of existing front covers and the same index across a pause and the later passes.
#[test]
fn the_shelf_gets_spines_for_recognized_games_without_replacing_their_fronts() {
    let c = card("library-coverage");
    let hack = c.game("gba", "A Hack.gba", &[1; 32]);
    let card_cover_game = c.game("megadrive", "B Original (Europe).md", &[2; 32]);
    let cached_cover_game = c.game("genesis", "C Original (USA).md", &[3; 32]);
    let no_cover_game = c.game("snes", "D Original (USA).sfc", &[4; 32]);
    let card_cover = c.roms.join("megadrive/.media/B Original (Europe).png");
    let cached_cover = crate::covers::cover_path(&c.data, &cached_cover_game.0, &cached_cover_game.1);
    let mut cover_bytes = png_bytes();
    cover_bytes.extend_from_slice(b"existing front cover");
    for cover in [&card_cover, &cached_cover] {
        std::fs::create_dir_all(cover.parent().unwrap()).unwrap();
        std::fs::write(cover, &cover_bytes).unwrap();
    }
    let gamelist = crate::gamelist::Index::load(&c.data, &crate::gamelist::Locations::none(),
        &[(card_cover_game.0.clone(), c.roms.join(&card_cover_game.0))]);
    assert!(gamelist.has_box_art(&card_cover_game.0, &card_cover_game.1));

    let names = [&card_cover_game, &cached_cover_game, &no_cover_game].into_iter()
        .map(|(_, rom)| (rom.clone(), rom.file_stem().unwrap().to_string_lossy().into_owned())).collect();
    let mut games = vec![hack, card_cover_game.clone(), cached_cover_game.clone(), no_cover_game.clone()];
    prioritize_recognized(&mut games, &names, &crate::disc_serial::Cache::default());

    let server = Server::new(|a, nth| match a.endpoint.as_str() {
        "jeuInfos.php" if a.query["romnom"] == "A Hack.gba" => Say::Status(404),
        "jeuInfos.php" => {
            let mut body: Value = serde_json::from_str(FOUND).unwrap();
            body["response"]["jeu"]["systeme"]["id"] = Value::String(a.query["systemeid"].clone());
            body["response"]["jeu"]["id"] = Value::String((nth + 1).to_string());
            Say::Json(200, body.to_string())
        }
        "mediaJeu.php" => Say::Png,
        _ => panic!("unexpected request: {a:?}"),
    });
    let clock = FakeClock::default();
    let mut client = Client::new(&server, &clock, BASE, test_dev(), None).unwrap();
    let side = [Face::BoxSide];
    let spine_games = games_for_pass(&games, &side, &gamelist);
    let stopped = AtomicBool::new(false);
    let first = run_until(&mut client, &c.data, &spine_games, &side,
        &|p| stopped.store(p.pictures == 1, std::sync::atomic::Ordering::Relaxed),
        &|| stopped.load(std::sync::atomic::Ordering::Relaxed));
    assert_eq!((first.pictures, first.ended), (1, Ended::Stopped));
    let (sys, rom) = &card_cover_game;
    assert_eq!(std::fs::read(path(&c.data, Face::BoxSide, sys, rom)).unwrap(), png_bytes());
    let requests = server.asked();
    assert_eq!(requests.len(), 2);
    assert_eq!(requests[0].query["romnom"], "B Original (Europe).md");
    assert_eq!(requests[0].query["systemeid"], "1");
    assert_eq!(requests[1].query["systemeid"], "1");

    let rest = run_until(&mut client, &c.data, &spine_games, &side, &|_| {}, &never);
    assert_eq!((rest.pictures, rest.ended), (2, Ended::Done));
    for (sys, rom) in [&card_cover_game, &cached_cover_game, &no_cover_game] {
        assert!(index_file(&c.data, sys).is_file(), "{sys} has its own index");
        assert!(path(&c.data, Face::BoxSide, sys, rom).is_file());
    }
    let requests = server.asked();
    let lookups: Vec<_> = requests.iter().filter(|a| a.endpoint == "jeuInfos.php")
        .map(|a| (a.query["romnom"].as_str(), a.query["systemeid"].as_str())).collect();
    assert_eq!(lookups, [("B Original (Europe).md", "1"), ("C Original (USA).md", "1"), ("D Original (USA).sfc", "4"), ("A Hack.gba", "12")]);

    let fronts = [Face::Cover];
    let (sys, rom) = &no_cover_game;
    assert!(!path(&c.data, Face::Cover, sys, rom).exists(), "spines arrive before new fronts");
    for backs in [false, true] {
        let show = Show { backs, ..Show::default() };
        let faces: Vec<_> = [Face::BoxBack, Face::SupportTexture, Face::Support].into_iter()
            .filter(|&face| show.fetches(face)).collect();
        let back_games = games_for_pass(&games, &faces, &gamelist);
        assert_eq!(run_until(&mut client, &c.data, &back_games, &faces, &|_| {}, &never).ended, Ended::Done);
        for (sys, rom) in [&card_cover_game, &cached_cover_game, &no_cover_game] {
            assert_eq!(path(&c.data, Face::BoxBack, sys, rom).is_file(), backs);
            assert!(path(&c.data, Face::SupportTexture, sys, rom).is_file());
        }
    }
    let front_games = games_for_pass(&games, &fronts, &gamelist);
    let front_run = run_until(&mut client, &c.data, &front_games, &fronts, &|_| {}, &never);
    assert_eq!((front_run.pictures, front_run.ended), (1, Ended::Done));
    assert_eq!(std::fs::read(path(&c.data, Face::Cover, sys, rom)).unwrap(), png_bytes());
    for cover in [card_cover, cached_cover] {
        assert_eq!(std::fs::read(cover).unwrap(), cover_bytes);
    }
    assert!(!path(&c.data, Face::Cover, &card_cover_game.0, &card_cover_game.1).exists());

    let pictures = [Face::Title, Face::Snap];
    let picture_games = games_for_pass(&games, &pictures, &gamelist);
    assert_eq!(run_until(&mut client, &c.data, &picture_games, &pictures, &|_| {}, &never).pictures, 6);
    for (sys, rom) in [&card_cover_game, &cached_cover_game, &no_cover_game] {
        for face in pictures {
            assert!(path(&c.data, face, sys, rom).is_file());
        }
    }
    assert_eq!(server.endpoints().iter().filter(|e| e.as_str() == "jeuInfos.php").count(), 4,
        "the later passes use the index, including the hack that was not found");
}

/// A guest looks up at most `GUEST_GAMES_PER_DAY` games a day on one handheld, whatever the server
/// would allow, and a new run or a new start the same day goes on counting (the count lived in one run). Only
/// new look-ups wait for tomorrow: the pictures of games already known still come (second round).
#[test]
fn a_guest_looks_up_at_most_a_thousand_games_a_day_and_known_games_pictures_go_on() {
    let c = card("guest-games");
    let games = [c.game("gba", "A (USA).gba", &[1; 32]), c.game("gba", "B (USA).gba", &[2; 32])];
    let mut day = Ledger::load(&c.data, "guest", now_unix()).unwrap();
    day.games = GUEST_GAMES_PER_DAY - 1;
    assert!(day.save(&c.data, "guest"));
    let server = Server::new(|a, _| match a.endpoint.as_str() {
        "jeuInfos.php" => Say::Json(200, FOUND.into()),
        _ => Say::Png,
    });
    let clock = FakeClock::default();
    let r = guest_run(&server, &clock, &c, &games, &[Face::BoxSide]);
    assert_eq!((r.asked, r.pictures, r.held, r.ended), (1, 1, 1, Ended::Done), "B waits for tomorrow");
    // A new run the same day: B is not looked up; A's missing picture (a known game) still comes.
    std::fs::remove_file(path(&c.data, Face::BoxSide, "gba", &games[0].1)).unwrap();
    let again = Server::new(|a, _| match a.endpoint.as_str() {
        "mediaJeu.php" => Say::Png,
        other => panic!("{other}: no look-up after the day's games"),
    });
    let r = guest_run(&again, &clock, &c, &games, &[Face::BoxSide]);
    assert_eq!((r.asked, r.pictures, r.held), (0, 1, 1));
    assert_eq!(Ledger::load(&c.data, "guest", next_french_day(now_unix())).unwrap().games, 0, "tomorrow B's turn comes");
    // An account's day is its own.
    assert_eq!(day_over(&c.data, Some(&player()), now_unix()), None);
}

/// A guest uses at most half of the requests ScreenScraper allows a guest a day, every request counted, pictures
/// too; the server's counts (in steps of ten) never lower the ones counted here.
#[test]
fn a_guest_uses_at_most_half_of_the_days_requests_and_the_count_only_grows() {
    let c = card("guest-share");
    let games: Vec<_> = (0..4).map(|i| c.game("gba", &format!("G{i} (USA).gba"), &[i + 1; 32])).collect();
    // The live guest's day: 10000. Half of it is 5000; four requests are left.
    let mut day = Ledger::load(&c.data, "guest", now_unix()).unwrap();
    day.requests = 4996;
    day.save(&c.data, "guest");
    // The answer says 4990 used: lower than counted here, so it changes nothing.
    let found = FOUND.replace("\"requeststoday\": \"13\"", "\"requeststoday\": \"4990\"").replace("\"maxrequestsperday\": \"20000\"", "\"maxrequestsperday\": \"10000\"");
    assert_ne!(found, FOUND);
    let server = Server::new(move |a, _| match a.endpoint.as_str() {
        "jeuInfos.php" => Say::Json(200, found.clone()),
        _ => Say::Png,
    });
    let clock = FakeClock::default();
    let r = guest_run(&server, &clock, &c, &games, &[Face::BoxSide, Face::BoxBack]);
    assert_eq!(r.ended, Ended::Refused(Refusal::DayDone));
    assert_eq!(server.endpoints().len(), 4, "jeuInfos and both pictures of the first, the second's jeuInfos: {:?}", server.endpoints());
    let day = Ledger::load(&c.data, "guest", now_unix()).unwrap();
    assert_eq!((day.requests, day.per_day), (5000, 10000));
    // An account has its whole day (no 50 % and no game brake with a login).
    let account = Ledger { requests: 5000, per_day: 20000, ..Ledger::default() };
    assert_eq!(account.limit(false), None);
    assert!(account.game_allowed(false) && !Ledger { games: GUEST_GAMES_PER_DAY, ..Ledger::default() }.game_allowed(true));
    assert_eq!(Ledger { requests: 20000, per_day: 20000, ..Ledger::default() }.limit(false), Some(Refusal::QuotaToday));
}

/// A stop while a picture downloads (Off, a game) ended as "no picture", which took the picture off
/// the game's list for good. A stop gives the download up and keeps the list; only ScreenScraper's own NOMEDIA or 404
/// takes a picture off it, and a 404 counts as a miss of the day.
#[test]
fn a_stop_during_a_download_keeps_the_picture_listed() {
    let c = card("stopdl");
    let game = c.game("gba", "Test Quest (Europe).gba", &[7; 64]);
    let stopping = std::sync::atomic::AtomicBool::new(false);
    let server = Server::new(|a, _| match a.endpoint.as_str() {
        "ssuserInfos.php" => Say::Json(200, USER.into()),
        "jeuInfos.php" => Say::Json(200, FOUND.into()),
        _ => Say::Png,
    });
    let clock = FakeClock::default();
    // Stops as soon as the first picture is asked for: the download's own check sees it.
    let stop = || stopping.load(std::sync::atomic::Ordering::Relaxed) || server.media().len() == 1;
    let r = run(&server, &clock, &c, std::slice::from_ref(&game), &[Face::BoxSide], &stop);
    assert_eq!(r.ended, Ended::Stopped);
    assert!(existing(&c.data, Face::BoxSide, "gba", &game.1).is_none(), "nothing half-made on the card");
    let id = identity("gba", &game.1, None).unwrap();
    let Some(Entry::Found { medias, .. }) = Index::load(&c.data, "gba").get("Test Quest (Europe)", &id).cloned() else { panic!("known") };
    assert!(medias.iter().any(|m| m.kind == "box-2D-side"), "the spine stays listed: {medias:?}");
    // The next run fetches it; a 404 for the back takes the back off the list and counts as a miss.
    let again = Server::new(|a, _| match a.endpoint.as_str() {
        "ssuserInfos.php" => Say::Json(200, USER.into()),
        _ if a.query["media"].starts_with("box-2D-back") => Say::Status(404),
        _ => Say::Png,
    });
    let r = run(&again, &clock, &c, std::slice::from_ref(&game), &[Face::BoxSide, Face::BoxBack], &never);
    assert_eq!((r.pictures, r.ended), (1, Ended::Done));
    let Some(Entry::Found { medias, .. }) = Index::load(&c.data, "gba").get("Test Quest (Europe)", &id).cloned() else { panic!("known") };
    assert!(!medias.iter().any(|m| m.kind == "box-2D-back"), "404: not asked again");
    assert!(Ledger::load(&c.data, &quota_of(Some(&player())), now_unix()).unwrap().ko >= 1, "the 404 counted as a miss");
}

/// A picture's 403 comes without ScreenScraper's line: only a refused login is known for sure (the account's own answer).
#[test]
fn a_pictures_403_asks_the_account_which_id_it_is() {
    // An account that is accepted tells nothing of the picture's 403: the neutral line, never "update pocket-ui" on a guess.
    for (account, why) in [(Say::Json(200, USER.into()), Refusal::PicturesRefused), (Say::Json(403, "Erreur de login : Vérifier les identifiants utilisateurs !".into()), Refusal::LoginRefused)] {
        let c = card("media403");
        let game = c.game("gba", "Test Quest (Europe).gba", &[7; 64]);
        let account = account.clone();
        let server = Server::new(move |a, n| match a.endpoint.as_str() {
            "ssuserInfos.php" if n == 0 => Say::Json(200, USER.into()),
            "ssuserInfos.php" => account.clone(),
            "jeuInfos.php" => Say::Json(200, FOUND.into()),
            _ => Say::Json(403, String::new()),
        });
        let r = run(&server, &FakeClock::default(), &c, std::slice::from_ref(&game), &[Face::BoxSide], &never);
        assert_eq!(r.ended, Ended::Refused(why));
    }
}

/// Second round: a day's file that is there and can't be read (a broken card) holds every quota back
/// for the rest of the day and starts tomorrow afresh; nothing is written over it while it can't be read.
#[test]
fn a_broken_days_file_holds_every_request_back_until_tomorrow() {
    let c = card("broken-day");
    let game = c.game("gba", "A (USA).gba", &[1; 32]);
    let file = c.data.join(DIR).join("day.json");
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    std::fs::write(&file, "{\"guest\": {\"day\": ").unwrap();
    assert!(!Ledger::default().save(&c.data, "guest"), "nothing written over a file it can't read");
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "{\"guest\": {\"day\": ");
    let quiet = Server::new(|_, _| panic!("asked with a broken day's file"));
    let r = guest_run(&quiet, &FakeClock::default(), &c, std::slice::from_ref(&game), &[Face::BoxSide]);
    assert_eq!(r.ended, Ended::Refused(Refusal::DayDone));
    for login in [None, Some(&player())] {
        assert_eq!(day_over(&c.data, login, now_unix()), Some(Refusal::DayDone), "every quota");
        assert_eq!(day_over(&c.data, login, next_french_day(now_unix())), None, "tomorrow afresh");
    }
}

/// Every request is on the card before it goes (one cut off after its answer was lost), and the day turns over
/// at midnight in France for the counts, not only at a run's start.
#[test]
fn a_request_is_counted_on_the_card_before_it_goes_and_the_day_turns_at_midnight() {
    let c = card("reserve");
    let game = c.game("gba", "A (USA).gba", &[1; 32]);
    let file = c.data.join(DIR).join("day.json");
    let seen = std::sync::Arc::new(Mutex::new(Vec::new()));
    let seen2 = seen.clone();
    let server = Server::new(move |a, _| {
        let l = serde_json::from_str::<Value>(&std::fs::read_to_string(&file).unwrap_or_default()).ok().and_then(|v| v["guest"]["requests"].as_u64());
        seen2.lock().unwrap().push(l.unwrap_or(0));
        match a.endpoint.as_str() {
            "jeuInfos.php" => Say::Json(200, FOUND.into()),
            _ => Say::Png,
        }
    });
    guest_run(&server, &FakeClock::default(), &c, std::slice::from_ref(&game), &[Face::BoxSide, Face::BoxBack]);
    // The first on an empty day is booked as 1 when it goes; the answer's own count (13) then raises the day, and each
    // later request is again on the card, one more, before it goes.
    let seen = seen.lock().unwrap().clone();
    assert_eq!(seen.len(), 3);
    assert_eq!(seen[0], 1, "booked before it was sent");
    assert!(seen.windows(2).all(|w| w[1] > w[0]), "{seen:?}");
    let today = Ledger { day: french_day(now_unix()), requests: 4000, games: 900, per_day: 10000, ..Ledger::default() };
    let tomorrow = today.next_day(next_french_day(now_unix()));
    assert_eq!((tomorrow.requests, tomorrow.games, tomorrow.per_day), (0, 0, 10000), "a new day keeps only the limits");
}

/// A PNG whose header is right and whose picture is broken passed as saved, and the shelf could never
/// show it. It is decoded whole first; a broken one is left for the next run, and the picture stays listed.
#[test]
fn a_broken_png_is_not_kept_and_comes_again_next_run() {
    let c = card("broken-png");
    let game = c.game("gba", "Test Quest (Europe).gba", &[7; 64]);
    let server = Server::new(|a, _| match a.endpoint.as_str() {
        "ssuserInfos.php" => Say::Json(200, USER.into()),
        "jeuInfos.php" => Say::Json(200, FOUND.into()),
        _ => Say::BrokenPng,
    });
    let r = run(&server, &FakeClock::default(), &c, std::slice::from_ref(&game), &[Face::BoxSide], &never);
    assert_eq!(r.pictures, 0);
    assert!(existing(&c.data, Face::BoxSide, "gba", &game.1).is_none());
    let r = run(&Server::usual(), &FakeClock::default(), &c, std::slice::from_ref(&game), &[Face::BoxSide], &never);
    assert_eq!(r.pictures, 1, "asked again and kept");
}

/// A limit nobody has said yet is never spent on a guess: no picture at all, and at most `PROBES` requests a day that
/// bring the limit, counted in the day's file, so a new start or a new client gets no fresh five (round 3). A
/// limit of one leaves a guest nothing (half of it rounds to nought).
#[test]
fn an_unknown_day_limit_is_never_spent_on_a_guess_and_its_probes_are_counted_on_the_card() {
    let c = card("unknown-limit");
    let games: Vec<_> = (0..3).map(|i| c.game("gba", &format!("G{i} (USA).gba"), &[i + 1; 32])).collect();
    let no_ssuser = r#"{"response": {"jeu": {"id": "19512", "medias": [{"type": "box-2D-side", "region": "us", "format": "png"}]}}}"#;
    let server = Server::new(move |a, _| match a.endpoint.as_str() {
        "jeuInfos.php" => Say::Json(200, no_ssuser.into()),
        _ => Say::Png,
    });
    let r = guest_run(&server, &FakeClock::default(), &c, &games, &[Face::BoxSide]);
    assert_eq!(r.ended, Ended::Refused(Refusal::Unreachable));
    assert_eq!(server.endpoints(), ["jeuInfos.php"], "no picture while the limit is unknown");
    // Restarts: each run is a new client; the probes add up in the file, and after PROBES nothing goes at all.
    for _ in 1..PROBES {
        guest_run(&server, &FakeClock::default(), &c, &games, &[Face::BoxSide]);
    }
    assert_eq!(server.endpoints().len() as u32, PROBES, "{:?}", server.endpoints());
    let quiet = Server::new(|_, _| panic!("a sixth probe"));
    assert_eq!(guest_run(&quiet, &FakeClock::default(), &c, &games, &[Face::BoxSide]).ended, Ended::Refused(Refusal::Unreachable));
    assert_eq!(book(&c.data, None, Booking::Ask, now_unix()), Err(NotBooked::Refused(Refusal::Unreachable)));
    assert_eq!(Ledger { per_day: 1, ..Ledger::default() }.limit(true), Some(Refusal::DayDone), "half of one is nought, not no limit");
    assert_eq!(Ledger { per_day: 1, ..Ledger::default() }.limit(false), None, "an account's one request");
}

/// Review, round 3: two clients at once (the spines' run and a sign-in's check, or the labels' run) book on one file. No
/// booking is lost, and one quota's bookings never drop another's.
#[test]
fn clients_booking_at_once_lose_nothing_and_keep_each_others_quota() {
    let c = card("parallel");
    for who in ["guest", "user:player"] {
        assert!(Ledger { day: french_day(now_unix()), per_day: 1_000_000, ..Ledger::default() }.save(&c.data, who));
    }
    let data = c.data.clone();
    std::thread::scope(|s| {
        for t in 0..6 {
            let data = &data;
            s.spawn(move || {
                let login = (t % 3 == 0).then(player);
                for _ in 0..40 {
                    book(data, login.as_ref(), Booking::Media, now_unix()).unwrap();
                }
            });
        }
    });
    let guest = Ledger::load(&c.data, "guest", now_unix()).unwrap();
    let account = Ledger::load(&c.data, "user:player", now_unix()).unwrap();
    assert_eq!((guest.requests, account.requests), (4 * 40, 2 * 40));
    // An answer taken in raises, never lowers (a stale client's 3 doesn't undo the 160 booked).
    assert!(note(&c.data, None, now_unix(), |l| l.take(&Quota { today: 3, per_day: 1_000_000, ..Quota::default() })));
    assert_eq!(Ledger::load(&c.data, "guest", now_unix()).unwrap().requests, 160);
}

/// Review, round 3: midnight in France between two games (or while a request waits for its turn) starts the new day for
/// every count, the game in the same booking as its request: a guest whose games were used up yesterday looks up today.
#[test]
fn midnight_between_two_games_books_the_next_one_on_the_new_day() {
    let c = card("midnight");
    let today = now_unix();
    let tomorrow = next_french_day(today);
    assert!(Ledger { day: french_day(today), games: GUEST_GAMES_PER_DAY, requests: 4000, probes: 2, per_day: 10_000, ..Ledger::default() }.save(&c.data, "guest"));
    assert_eq!(book(&c.data, None, Booking::Game, today), Err(NotBooked::GameHeld), "today's games are used up");
    let l = book(&c.data, None, Booking::Game, tomorrow).unwrap();
    assert_eq!((l.day, l.games, l.requests, l.probes, l.per_day), (french_day(tomorrow), 1, 1, 0, 10_000), "tomorrow: the game and its request, on the new day");
    // A day's end of yesterday is gone today.
    assert!(note(&c.data, None, tomorrow, |l| l.over = Some(Refusal::QuotaToday)));
    assert!(book(&c.data, None, Booking::Media, next_french_day(tomorrow)).is_ok());
}

/// Review, round 3: a day's file that reads as JSON but whose counts are damaged (a number as text, a null) is damaged:
/// it holds every request back, and nothing is written over it but the day's broken mark.
#[test]
fn a_damaged_count_in_the_days_file_holds_every_request_back() {
    let c = card("schema");
    let file = c.data.join(DIR).join("day.json");
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    let damaged = format!("{{\"guest\": {{\"day\": {}, \"requests\": \"5000\", \"ko\": 0, \"games\": null, \"probes\": 0, \"per_day\": 10000, \"ko_per_day\": 1000, \"over\": null}}}}", french_day(now_unix()));
    std::fs::write(&file, &damaged).unwrap();
    assert_eq!(Ledger::load(&c.data, "guest", now_unix()), Err(Unreadable));
    assert_eq!(book(&c.data, None, Booking::Ask, now_unix()), Err(NotBooked::Refused(Refusal::DayDone)));
    assert_eq!(std::fs::read_to_string(&file).unwrap(), damaged, "a booking writes nothing over it");
    assert_eq!(day_over(&c.data, None, now_unix()), Some(Refusal::DayDone));
    let quiet = Server::new(|_, _| panic!("asked with a damaged day's file"));
    assert_eq!(guest_run(&quiet, &FakeClock::default(), &c, &[c.game("gba", "A (USA).gba", &[1; 32])], &[Face::BoxSide]).ended, Ended::Refused(Refusal::DayDone));
}

/// Review, round 3: a picture's 403 whose diagnosis (the account's `ssuserInfos`) answers with the day's end ends the day,
/// it isn't turned into the neutral line.
#[test]
fn a_pictures_403_whose_diagnosis_ends_the_day_ends_it() {
    let c = card("media403-day");
    let game = c.game("gba", "Test Quest (Europe).gba", &[7; 64]);
    let server = Server::new(|a, n| match a.endpoint.as_str() {
        "ssuserInfos.php" if n == 0 => Say::Json(200, USER.into()),
        "ssuserInfos.php" => Say::Status(430),
        "jeuInfos.php" => Say::Json(200, FOUND.into()),
        _ => Say::Json(403, String::new()),
    });
    let r = run(&server, &FakeClock::default(), &c, std::slice::from_ref(&game), &[Face::BoxSide], &never);
    assert_eq!(r.ended, Ended::Refused(Refusal::QuotaToday));
    assert_eq!(day_over(&c.data, Some(&player()), now_unix()), Some(Refusal::QuotaToday));
}


/// The known game `A (USA)` of `c`'s gba folder in the index (FOUND's pictures), and a guest's day with the limit known.
fn known_game(c: &Card, requests: u32, day_at: u64) -> (String, PathBuf) {
    let game = c.game("gba", "A (USA).gba", &[1; 32]);
    let (g, _) = parse_game(FOUND.as_bytes()).unwrap();
    let mut index = Index::load(&c.data, "gba");
    index.set("A (USA)", &identity("gba", &game.1, None).unwrap(), Entry::Found { game: g.id, system: g.system, medias: g.medias, rom_regions: g.rom_regions, rom_support: RomSupport::Disc(0), series: g.series });
    index.save(&c.data, "gba").unwrap();
    assert!(Ledger { day: french_day(day_at), requests, per_day: 10_000, ko_per_day: 1000, ..Ledger::default() }.save(&c.data, "guest"));
    game
}

/// Review round 4: the guest's last request of a day is answered after midnight. The next one is the new day's (no
/// "that's all for today" from yesterday's full count, and nothing of today written over with yesterday's end); a miss
/// answered after midnight counts on the day its request was booked on, not the new one.
#[test]
fn an_answer_after_midnight_counts_on_its_requests_day_and_the_next_goes_on_the_new_day() {
    let c = card("midnight-client");
    let before = next_french_day(now_unix()) - 60;
    let after = before + 120;
    let game = known_game(&c, 4999, before);
    let clock = FakeClock::default();
    clock.unix.store(before, std::sync::atomic::Ordering::SeqCst);
    let unix = clock.unix.clone();
    let server = Server::new(move |a, n| {
        // The day's last allowed request goes before midnight; its answer, a miss, comes after.
        unix.store(after, std::sync::atomic::Ordering::SeqCst);
        match (a.endpoint.as_str(), n) {
            ("mediaJeu.php", 0) => Say::Status(404),
            _ => Say::Png,
        }
    });
    let mut client = Client::new(&server, &clock, BASE, test_dev(), None).unwrap();
    let r = run_until(&mut client, &c.data, std::slice::from_ref(&game), &[Face::BoxSide, Face::BoxBack], &|_| {}, &never);
    assert_eq!(r.ended, Ended::Done, "the new day goes on: {r:?}");
    assert_eq!((r.pictures, server.media().len()), (1, 2), "the back went on the new day");
    let today = Ledger::load(&c.data, "guest", after).unwrap();
    assert_eq!((today.day, today.requests, today.ko, today.over), (french_day(after), 1, 0, None), "yesterday's miss and count stay yesterday's");
}

/// Review round 4: what an answer says of the quota (here the day's end) is in the day's file before the next request
/// can be booked by anyone (a second sign-in waiting for the lane books on the file, not on what a caller writes later).
#[test]
fn a_days_end_is_on_the_card_before_the_next_request_can_be_booked() {
    let c = card("lane-answer");
    let game = known_game(&c, 10, now_unix());
    let server = Server::new(|_, _| Say::Status(430));
    let clock = FakeClock::default();
    let mut client = Client::new(&server, &clock, BASE, test_dev(), None).unwrap();
    client.keep_day(&c.data);
    let r = client.download(12, 19512, Face::BoxSide, &Media { kind: "box-2D-side".into(), region: "us".into(), support: None, format: "png".into() }, &path(&c.data, Face::BoxSide, "gba", &game.1), &never);
    assert_eq!(r, Err(Refusal::QuotaToday));
    assert_eq!(day_over(&c.data, None, now_unix()), Some(Refusal::QuotaToday), "written by the request itself");
    assert_eq!(book(&c.data, None, Booking::Ask, now_unix()), Err(NotBooked::Refused(Refusal::QuotaToday)), "the next booking sees it");
}

/// Review round 4: a card that refuses an answer's count (a miss) holds every further request back until it is written,
/// instead of booking again on the older count.
#[test]
fn an_answer_the_card_refuses_holds_further_requests_back() {
    use std::os::unix::fs::PermissionsExt;
    let c = card("unsaved");
    let game = known_game(&c, 10, now_unix());
    let dir = c.data.join(DIR);
    // A card that refuses writes (as root nothing is refused: nothing to test then).
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o555)).unwrap();
    let refuses = std::fs::write(dir.join("probe"), b"x").is_err();
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o755)).unwrap();
    if !refuses {
        eprintln!("skipped: this user writes into a read-only folder");
        return;
    }
    let d2 = dir.clone();
    let server = Server::new(move |_, _| {
        std::fs::set_permissions(&d2, std::fs::Permissions::from_mode(0o555)).unwrap();
        Say::Status(404)
    });
    let clock = FakeClock::default();
    let mut client = Client::new(&server, &clock, BASE, test_dev(), None).unwrap();
    client.keep_day(&c.data);
    let media = Media { kind: "box-2D-side".into(), region: "us".into(), support: None, format: "png".into() };
    let dest = path(&c.data, Face::BoxSide, "gba", &game.1);
    assert_eq!(client.download(12, 19512, Face::BoxSide, &media, &dest, &never), Ok(Some(Got::Nothing)));
    let second = client.download(12, 19512, Face::BoxBack, &media, &path(&c.data, Face::BoxBack, "gba", &game.1), &never);
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o755)).unwrap();
    assert_eq!(second, Err(Refusal::DayDone), "held back while the miss isn't written");
    assert_eq!(server.media().len(), 1, "nothing more was sent");
}

/// Review round 4: the row's "Today: n of m" is the count the limits use (every booked request, the share this quota
/// may use), not the server's last number.
#[test]
fn the_days_count_shown_is_the_one_the_limits_use() {
    let c = card("day-count");
    known_game(&c, 1234, now_unix());
    let server = Server::new(|_, _| panic!("nothing asked"));
    let clock = FakeClock::default();
    let mut guest = Client::new(&server, &clock, BASE, test_dev(), None).unwrap();
    guest.keep_day(&c.data);
    assert_eq!(guest.day_count(), (1234, 5000), "a guest's half of 10 000");
    // Another client books meanwhile: the row shows the file's count, not this client's last look (review round 5).
    for _ in 0..5 {
        book(&c.data, None, Booking::Media, now_unix()).unwrap();
    }
    assert_eq!(guest.day_count(), (1239, 5000));
}

/// Review round 5: a day's end the card refused to take belongs to the whole program, not to the client that got it. A
/// gets 430 while the card refuses writes and its run ends (the client is dropped); once the card takes writes again,
/// the next client writes A's stop first and sends nothing.
#[test]
fn a_days_end_the_card_refused_stops_the_next_client_too() {
    use std::os::unix::fs::PermissionsExt;
    let c = card("unsaved-shared");
    let game = known_game(&c, 10, now_unix());
    let dir = c.data.join(DIR);
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o555)).unwrap();
    let refuses = std::fs::write(dir.join("probe"), b"x").is_err();
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o755)).unwrap();
    if !refuses {
        eprintln!("skipped: this user writes into a read-only folder");
        return;
    }
    let media = Media { kind: "box-2D-side".into(), region: "us".into(), support: None, format: "png".into() };
    let dest = path(&c.data, Face::BoxSide, "gba", &game.1);
    {
        let d2 = dir.clone();
        let server = Server::new(move |_, _| {
            std::fs::set_permissions(&d2, std::fs::Permissions::from_mode(0o555)).unwrap();
            Say::Status(430)
        });
        let clock = FakeClock::default();
        let mut a = Client::new(&server, &clock, BASE, test_dev(), None).unwrap();
        a.keep_day(&c.data);
        assert_eq!(a.download(12, 19512, Face::BoxSide, &media, &dest, &never), Err(Refusal::QuotaToday));
    }
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o755)).unwrap();
    assert_eq!(day_over(&c.data, None, now_unix()), None, "the card refused it: not written yet");
    let quiet = Server::new(|_, _| panic!("sent after a day's end"));
    let clock = FakeClock::default();
    let mut b = Client::new(&quiet, &clock, BASE, test_dev(), None).unwrap();
    b.keep_day(&c.data);
    assert_eq!(b.download(12, 19512, Face::BoxSide, &media, &dest, &never), Err(Refusal::QuotaToday));
    assert_eq!(day_over(&c.data, None, now_unix()), Some(Refusal::QuotaToday), "written by the next client before its request");
}

/// Review round 5: an answer's `ssuser` is taken in once, under the lane, in the order the requests went; nothing applies
/// an older answer again later (its limit over a newer, smaller one).
#[test]
fn each_answers_limits_are_taken_once_in_the_order_they_came() {
    let c = card("ssuser-once");
    known_game(&c, 10, now_unix());
    let first = USER.to_string();
    let second = USER.replace("\"maxrequestsperday\": \"20000\"", "\"maxrequestsperday\": \"10000\"");
    assert_ne!(first, second);
    let (sa, sb) = (Server::new(move |_, _| Say::Json(200, first.clone())), Server::new(move |_, _| Say::Json(200, second.clone())));
    let clock = FakeClock::default();
    let mut a = Client::new(&sa, &clock, BASE, test_dev(), Some(player())).unwrap();
    let mut b = Client::new(&sb, &clock, BASE, test_dev(), Some(player())).unwrap();
    a.keep_day(&c.data);
    b.keep_day(&c.data);
    assert_eq!(a.user_info(&never).unwrap().map(|q| q.per_day), Some(20000));
    assert_eq!(b.user_info(&never).unwrap().map(|q| q.per_day), Some(10000));
    // A's run goes on with what it read (its jeuInfos answers are read, not taken in a second time).
    assert_eq!(Ledger::load(&c.data, &quota_of(Some(&player())), now_unix()).unwrap().per_day, 10000, "the newer answer's limit stays");
}

/// An arcade set is asked for by its set's name (`romnom`) under ScreenScraper's arcade system, never by its zip's CRC
/// or size (Discord, 0.8.1: an FBNeo rompack got no picture at all; the zip's checksum is the packer's, not the game's).
#[test]
fn an_arcade_set_is_asked_for_by_its_set_name_alone() {
    let c = card("arcade");
    let games = [c.game("fbneo", "sf2ce.zip", &[1; 64]), c.game("cps2", "ssf2t.zip", &[2; 64]), c.game("mame", "pacman.zip", &[3; 64])];
    let server = Server::usual();
    let clock = FakeClock::default();
    let r = run(&server, &clock, &c, &games, &[Face::Cover], &never);
    assert_eq!((r.asked, r.found, r.pictures, r.no_checksum), (3, 3, 3, 0));
    let asked: Vec<Asked> = server.asked().into_iter().filter(|a| a.endpoint == "jeuInfos.php").collect();
    let said: Vec<(&str, &str)> = asked.iter().map(|a| (a.query["romnom"].as_str(), a.query["systemeid"].as_str())).collect();
    assert_eq!(said, [("sf2ce.zip", "75"), ("ssf2t.zip", "7"), ("pacman.zip", "75")]);
    for a in &asked {
        assert!(!a.query.contains_key("crc") && !a.query.contains_key("romtaille"), "no zip checksum or size: {:?}", a.query);
        assert_eq!(a.query["romtype"], "rom");
    }
    for (sys, rom) in &games {
        assert!(crate::image::png_size(&path(&c.data, Face::Cover, sys, rom)).is_some());
    }
}

/// Flycast's and Supermodel's boards are romsets too (a player's Atomiswave folder got nothing): asked for by the set's
/// name under ScreenScraper's own board (Atomiswave 53, NAOMI 56, Model 3 55), never by the zip's checksum, and never for
/// the boards' BIOS sets. The pictures stay under the card's folder id.
#[test]
fn atomiswave_naomi_and_model3_sets_are_asked_for_by_set_name_under_their_board() {
    let c = card("flycast-boards");
    let games = [
        c.game("atomiswave", "dolphin.zip", &[1; 64]),
        c.game("naomi", "mvsc2.zip", &[2; 64]),
        c.game("model3", "scud.zip", &[3; 64]),
        c.game("atomiswave", "awbios.zip", &[4; 64]),
        c.game("naomi", "naomi.zip", &[5; 64]),
    ];
    let server = Server::usual();
    let clock = FakeClock::default();
    let r = run(&server, &clock, &c, &games, &[Face::Cover], &never);
    assert_eq!((r.asked, r.found, r.no_checksum), (3, 3, 2), "{r:?}");
    let asked: Vec<Asked> = server.asked().into_iter().filter(|a| a.endpoint == "jeuInfos.php").collect();
    let said: Vec<(&str, &str)> = asked.iter().map(|a| (a.query["romnom"].as_str(), a.query["systemeid"].as_str())).collect();
    assert_eq!(said, [("dolphin.zip", "53"), ("mvsc2.zip", "56"), ("scud.zip", "55")]);
    assert!(asked.iter().all(|a| !a.query.contains_key("crc")), "no zip checksum");
    for (sys, rom) in &games[..3] {
        let file = path(&c.data, Face::Cover, sys, rom);
        assert_eq!(file.parent().and_then(|p| p.file_name()).and_then(|n| n.to_str()), Some(sys.as_str()), "kept under the folder's id");
        assert!(crate::image::png_size(&file).is_some(), "{sys}");
    }
}

#[test]
fn arcade_files_that_cant_be_found_by_name_cost_no_request() {
    let c = card("arcade-hopeless");
    let mut games = vec![
        c.game("fbneo", "Street Fighter II (World).zip", &[1; 8]),
        c.game("fbneo", "neogeo.zip", &[1; 8]),
        c.game("arcade", "sf2ce.chd", &[1; 8]),
    ];
    let server = Server::new(|_, _| panic!("no request for these"));
    let clock = FakeClock::default();
    let r = run(&server, &clock, &c, &games, &[Face::Cover], &never);
    assert_eq!((r.no_checksum, r.asked), (3, 0));
    // With the FBNeo list on the card, a set it doesn't have isn't guessed at either.
    let table = crate::arcade_names::parse_dat(crate::arcade_names::tests::FBNEO_DAT);
    assert!(table.contains_key("sf2ce"));
    crate::rom_id::run_until(&c.data, &[c.game("fbneo", "sf2ce.zip", &[1; 8])], &|_| Some(crate::arcade_names::tests::FBNEO_DAT.into()), false, || false);
    games.push(c.game("fbneo", "notinlist.zip", &[1; 8]));
    let r = run(&server, &clock, &c, &games, &[Face::Cover], &never);
    assert_eq!((r.no_checksum, r.asked), (4, 0));
}

/// ScreenScraper counts every game it doesn't know against the account's day (`maxrequestskoperday`, 2000 here); used
/// up, no system gets pictures that day. A big arcade folder it doesn't know by these names must not get there: it stops
/// after `ARCADE_MISSES` misses, the next run asks none of it, and a cartridge game behind it is still looked up.
#[test]
fn a_500_set_arcade_folder_cannot_use_up_the_days_unknown_games() {
    let c = card("arcade-ko");
    let mut games: Vec<(String, PathBuf)> = (0..500).map(|i| c.game("fbneo", &format!("set{i:03}.zip"), &[7; 16])).collect();
    games.push(c.game("gba", "Test Quest (Europe).gba", &[7; 64]));
    let server = Server::new(|a, _| match a.endpoint.as_str() {
        "ssuserInfos.php" => Say::Json(200, USER.into()),
        "jeuInfos.php" if a.query.contains_key("crc") => Say::Json(200, FOUND.into()),
        "jeuInfos.php" => Say::Status(404),
        _ => Say::Png,
    });
    let clock = FakeClock::default();
    let r = run(&server, &clock, &c, &games, &[Face::Cover], &never);
    let by_name = |s: &Server| s.asked().iter().filter(|a| a.endpoint == "jeuInfos.php" && !a.query.contains_key("crc")).count();
    assert_eq!(by_name(&server), ARCADE_MISSES, "it stops after {ARCADE_MISSES} misses in a row");
    assert_eq!((r.found, r.pictures, r.ended), (1, 1, Ended::Done), "the cartridge game behind the folder still gets its box");
    let day = Ledger::load(&c.data, &quota_of(Some(&player())), now_unix()).unwrap();
    // The account had used 3 before (`ssuserInfos.json`).
    assert_eq!(day.ko, 3 + ARCADE_MISSES as u32);
    assert!(day.ko < day.ko_per_day / 2 && day.over.is_none(), "{day:?}");
    assert_eq!(day_over(&c.data, Some(&player()), now_unix()), None);

    // The next run asks ten more (others than before), then the folder has missed `ARCADE_HOLD` times and found
    // nothing: no later run asks any of it, and the misses aren't asked again either.
    let r = run(&server, &clock, &c, &games, &[Face::Cover], &never);
    assert_eq!((by_name(&server), r.ended), (2 * ARCADE_MISSES, Ended::Done));
    let names: std::collections::HashSet<String> = server.asked().iter().filter(|a| !a.query.contains_key("crc")).filter_map(|a| a.query.get("romnom").cloned()).collect();
    assert_eq!(names.len(), 2 * ARCADE_MISSES, "no set asked twice");
    for _ in 0..3 {
        let again = Server::new(|a, _| match a.endpoint.as_str() {
            "ssuserInfos.php" => Say::Json(200, USER.into()),
            other => panic!("asked {other} {:?}", a.query),
        });
        let r = run(&again, &clock, &c, &games, &[Face::Cover], &never);
        assert_eq!((r.asked, r.ended), (0, Ended::Done));
    }
    let day = Ledger::load(&c.data, &quota_of(Some(&player())), now_unix()).unwrap();
    assert_eq!(day.ko, 3 + ARCADE_HOLD as u32, "500 sets cost {ARCADE_HOLD} of the day's 2000 unknown games");

    // A new pack in the folder (the old sets gone, or the same names as other dumps) is asked for again: the misses of
    // files that are gone or changed don't hold it.
    for (_, rom) in games.iter().filter(|(s, _)| s == "fbneo").skip(1) {
        std::fs::remove_file(rom).unwrap();
    }
    let mut pack = vec![c.game("fbneo", "sf2ce.zip", &[1; 16])];
    std::fs::write(&games[0].1, b"another dump of this set, another size").unwrap();
    pack.push(games[0].clone());
    let server = Server::usual();
    let r = run(&server, &clock, &c, &pack, &[Face::Cover], &never);
    assert_eq!((r.asked, r.found, r.pictures), (2, 2, 2));
}

/// A guest's day starts without its limits: the few requests that may go before an answer says them (`PROBES`) are
/// not spent on arcade guesses, which come back as 404 without any limits. One arcade set may go first.
#[test]
fn a_guests_first_requests_are_not_spent_on_arcade_guesses() {
    let c = card("arcade-guest");
    let mut games: Vec<(String, PathBuf)> = (0..8).map(|i| c.game("fbneo", &format!("set{i:03}.zip"), &[7; 16])).collect();
    games.push(c.game("gba", "Test Quest (Europe).gba", &[7; 64]));
    let server = Server::new(|a, _| match a.endpoint.as_str() {
        "jeuInfos.php" if a.query.contains_key("crc") => Say::Json(200, FOUND.into()),
        "jeuInfos.php" => Say::Status(404),
        "ssuserInfos.php" => panic!("a guest has no account to read"),
        _ => Say::Png,
    });
    let clock = FakeClock::default();
    let r = guest_run(&server, &clock, &c, &games, &[Face::Cover]);
    let by_name = server.asked().iter().filter(|a| a.endpoint == "jeuInfos.php" && !a.query.contains_key("crc")).count();
    assert_eq!(by_name, 1, "one guess while the day's limits are unknown");
    assert_eq!((r.found, r.pictures, r.ended), (1, 1, Ended::Done), "the cartridge game still gets its box");
}

/// Arcade guesses never take the second half of the day's unknown games: what the account has left is kept for the
/// games asked for by their checksum.
#[test]
fn arcade_guesses_leave_half_of_the_days_unknown_games() {
    let c = card("arcade-half");
    let mut games: Vec<(String, PathBuf)> = (0..40).map(|i| c.game("fbneo", &format!("set{i:03}.zip"), &[7; 16])).collect();
    games.push(c.game("gba", "Test Quest (Europe).gba", &[7; 64]));
    // The account has used 999 of its 2000 already today.
    let user = USER.replace("\"requestskotoday\": \"3\"", "\"requestskotoday\": \"999\"");
    assert_ne!(user, USER);
    let server = Server::new(move |a, _| match a.endpoint.as_str() {
        "ssuserInfos.php" => Say::Json(200, user.clone()),
        "jeuInfos.php" if a.query.contains_key("crc") => Say::Json(200, FOUND.into()),
        "jeuInfos.php" => Say::Status(404),
        _ => Say::Png,
    });
    let clock = FakeClock::default();
    let r = run(&server, &clock, &c, &games, &[Face::Cover], &never);
    let day = Ledger::load(&c.data, &quota_of(Some(&player())), now_unix()).unwrap();
    assert_eq!(day.ko, 1000, "one miss, then the half is reached");
    assert_eq!(server.asked().iter().filter(|a| a.endpoint == "jeuInfos.php" && !a.query.contains_key("crc")).count(), 1);
    assert_eq!(r.no_checksum, 39, "{r:?}");
    assert_eq!(r.ended, Ended::Done);
    assert!(server.asked().iter().any(|a| a.endpoint == "jeuInfos.php" && a.query.contains_key("crc")), "the cartridge game is still asked for");
}

/// An arcade set ScreenScraper knew (in the index) whose picture is still missing: its picture is not asked on a day
/// the account says is half spent on unknown games, even when this handheld's own count was low (a
/// picture's 404 counts as an unknown game too).
#[test]
fn a_known_arcade_sets_picture_waits_when_the_account_says_the_day_is_half_spent() {
    let c = card("arcade-media");
    let game = c.game("fbneo", "sf2ce.zip", &[1; 16]);
    let clock = FakeClock::default();
    // Known from an earlier day, its picture not fetched then.
    run(&Server::usual(), &clock, &c, std::slice::from_ref(&game), &[Face::BoxBack], &never);
    let user = USER.replace("\"requestskotoday\": \"3\"", "\"requestskotoday\": \"1999\"");
    let server = Server::new(move |a, _| match a.endpoint.as_str() {
        "ssuserInfos.php" => Say::Json(200, user.clone()),
        other => panic!("asked {other}"),
    });
    let r = run(&server, &clock, &c, std::slice::from_ref(&game), &[Face::Cover], &never);
    assert_eq!((r.pictures, r.ended), (0, Ended::Done));
    assert_eq!(server.endpoints(), ["ssuserInfos.php"]);
}

/// A signed-in arcade-only library whose account read failed once (no limits known, a probe spent) is not held back
/// for the day: the next pass reads the account again and asks.
#[test]
fn a_failed_account_read_doesnt_hold_an_arcade_folder_back_for_the_day() {
    let c = card("arcade-retry");
    let game = c.game("fbneo", "sf2ce.zip", &[1; 16]);
    let clock = FakeClock::default();
    let silent = Server::new(|_, _| Say::Silent);
    let r = run(&silent, &clock, &c, std::slice::from_ref(&game), &[Face::Cover], &never);
    assert_eq!(r.found, 0);
    let server = Server::usual();
    let r = run(&server, &clock, &c, std::slice::from_ref(&game), &[Face::Cover], &never);
    assert_eq!((r.asked, r.found, r.pictures), (1, 1, 1), "{:?}", server.endpoints());
}

// ---- discs (`disc`) -------------------------------------------------------------------------------------------------

/// A disc game file with these bytes (a header fixture, never a real disc).
fn disc(c: &Card, system: &str, file: &str, bytes: &[u8]) -> (String, PathBuf) {
    let p = c.roms.join(system).join(file);
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(&p, bytes).unwrap();
    (system.to_string(), p)
}

/// A `jeuInfos` answer for a disc game: the recorded one with this system, ROM serial, name and a description.
fn disc_found(system: u32, romserial: &str, name: &str) -> String {
    let mut body: Value = serde_json::from_str(FOUND).unwrap();
    let jeu = &mut body["response"]["jeu"];
    jeu["systeme"]["id"] = Value::String(system.to_string());
    jeu["rom"]["romserial"] = Value::String(romserial.to_string());
    jeu["noms"] = serde_json::json!([{ "region": "us", "text": name }]);
    jeu["synopsis"] = serde_json::json!([{ "langue": "en", "text": "A disc game." }]);
    body.to_string()
}

const PS1_CNF: &str = "BOOT = cdrom:\\SLES_556.73;1\r\nTCB = 4\r\n";

#[test]
fn a_disc_is_found_by_its_serial_and_gets_its_spine_its_face_and_its_facts() {
    let c = card("disc-serial");
    let game = disc(&c, "psx", "SLES_556.73.bin", &crate::disc_serial::test_image(PS1_CNF, 2352));
    let server = Server::new(|a, _| match a.endpoint.as_str() {
        "ssuserInfos.php" => Say::Json(200, USER.into()),
        "jeuInfos.php" => Say::Json(200, disc_found(57, "SLES-55673", "Some Other Title")),
        _ => Say::Png,
    });
    let clock = FakeClock::default();
    let r = run(&server, &clock, &c, std::slice::from_ref(&game), &[Face::BoxSide, Face::BoxBack, Face::SupportTexture, Face::Support], &never);
    assert_eq!((r.asked, r.found, r.no_checksum, r.ended), (1, 1, 0, Ended::Done), "{r:?}");
    let ask = server.asked().into_iter().find(|a| a.endpoint == "jeuInfos.php").unwrap();
    assert_eq!((ask.query["serialnum"].as_str(), ask.query["romtype"].as_str(), ask.query["systemeid"].as_str()), ("SLES-55673", "iso", "57"));
    assert!(!ask.query.contains_key("romnom") && !ask.query.contains_key("crc") && !ask.query.contains_key("romtaille"), "the serial alone: {:?}", ask.query);
    // The spine, the back and the disc's face; its texture is not fetched when it has a face.
    assert_eq!(server.media(), ["box-2D-side(us)", "box-2D-back(eu)", "support-2D(wor)"]);
    for f in [Face::BoxSide, Face::BoxBack, Face::Support] {
        assert!(crate::image::png_size(&path(&c.data, f, "psx", &game.1)).is_some(), "{f:?}");
    }
    assert!(!path(&c.data, Face::SupportTexture, "psx", &game.1).exists());
    assert!(crate::screenscraper_facts::load(&c.data, "psx", &game.1).is_some_and(|f| !f.synopsis.is_empty()), "the description came with it");
    let crc = crc32fast::hash(b"SLES55673");
    assert!(matches!(Index::load(&c.data, "psx").files.get("SLES_556.73"), Some((k, _, Entry::Found { .. })) if *k == crc));
}

/// A playlist beside its discs' folders, each disc a `.cue` with its `.bin`: "FF7.m3u" → "discs/ff7/… (Disc 1).cue".
fn playlist(c: &Card, cnf: &str) -> (String, PathBuf) {
    for n in [1, 2] {
        let disc_name = format!("discs/ff7/Final Fantasy VII (USA) (Disc {n})");
        disc(c, "psx", &format!("{disc_name}.bin"), &crate::disc_serial::test_image(cnf, 2352));
        let cue = format!("FILE \"Final Fantasy VII (USA) (Disc {n}).bin\" BINARY\n  TRACK 01 MODE2/2352\n    INDEX 01 00:00:00\n");
        disc(c, "psx", &format!("{disc_name}.cue"), cue.as_bytes());
    }
    disc(c, "psx", "FF7.m3u", b"discs\\ff7\\Final Fantasy VII (USA) (Disc 1).cue\r\ndiscs\\ff7\\Final Fantasy VII (USA) (Disc 2).cue\r\n")
}

/// A `jeuInfos` answer for a set whose disc pictures hang on the ROM, one numbered type per disc.
fn set_found() -> String {
    let mut body: Value = serde_json::from_str(include_str!("../testdata/screenscraper/jeuInfos-disc-psx.json")).unwrap();
    let medias = body["response"]["jeu"]["medias"].as_array_mut().unwrap();
    medias.retain(|m| !m["type"].as_str().unwrap().starts_with("support"));
    for (kind, region) in [("support-2D-2", "us"), ("support-2D-1", "eu"), ("support-2D-1", "us")] {
        medias.push(serde_json::json!({ "type": kind, "parent": "rom", "region": region, "format": "jpg" }));
    }
    body.to_string()
}

/// A photo of a disc as a JPEG: a red print on white.
fn jpeg_bytes() -> Vec<u8> {
    let (w, h) = (64u16, 64u16);
    let px: Vec<u8> = (0..h as i32)
        .flat_map(|y| (0..w as i32).map(move |x| if (x - 32).pow(2) + (y - 32).pow(2) <= 31 * 31 { [208, 32, 32] } else { [255; 3] }))
        .flatten()
        .collect();
    let mut out = Vec::new();
    jpeg_encoder::Encoder::new(&mut out, 90).encode(&px, w, h, jpeg_encoder::ColorType::Rgb).unwrap();
    out
}

/// The same disc as a PNG with a palette, clear round the print.
fn palette_png_bytes() -> Vec<u8> {
    let px: Vec<u8> = (0..64i32).flat_map(|y| (0..64i32).map(move |x| u8::from((x - 32).pow(2) + (y - 32).pow(2) <= 31 * 31))).collect();
    let mut out = Vec::new();
    let mut enc = png::Encoder::new(&mut out, 64, 64);
    enc.set_color(png::ColorType::Indexed);
    enc.set_depth(png::BitDepth::Eight);
    enc.set_palette(vec![0, 0, 0, 208, 32, 32]);
    enc.set_trns(vec![0, 255]);
    enc.write_header().unwrap().write_image_data(&px).unwrap();
    out
}

/// From the playlist to the printed disc: its first disc, two folders down, gives the serial; the picture ScreenScraper has
/// only for the ROM's disc 1 is fetched, in whatever format it comes, and is what the shelf's disc is printed with.
#[test]
fn a_playlist_with_its_discs_in_folders_gets_its_first_discs_print() {
    for (label, picture) in [("jpeg", jpeg_bytes()), ("palette", palette_png_bytes())] {
        let c = card(&format!("playlist-{label}"));
        let game = playlist(&c, "BOOT = cdrom:\\SCUS_941.63;1\r\n");
        let server = Server::new(move |a, _| match a.endpoint.as_str() {
            "ssuserInfos.php" => Say::Json(200, USER.into()),
            "jeuInfos.php" if a.query.get("serialnum").is_some_and(|s| s == "SCUS-94163") => Say::Json(200, set_found()),
            "mediaJeu.php" => Say::Bytes(picture.clone()),
            other => panic!("{label}: {other} {:?}", a.query),
        });
        let r = run(&server, &FakeClock::default(), &c, std::slice::from_ref(&game), &[Face::SupportTexture, Face::Support], &never);
        assert_eq!((r.found, r.pictures, r.ended), (1, 1, Ended::Done), "{label}: {r:?}");
        assert_eq!(server.media(), ["support-2D-1(us)"], "{label}");
        let kept = path(&c.data, Face::Support, "psx", &game.1);
        assert!(crate::image::png_size(&kept).is_some(), "{label}: kept as a PNG");
        let target = crate::real_label::Target::of("psx", "FF7.m3u").unwrap();
        let print = crate::real_label::make(&kept, Face::Support, target).expect(label);
        let p = print.px[(print.h / 4 * print.w + print.w / 2) as usize];
        assert!((p >> 16 & 0xff) > 180 && (p >> 8 & 0xff) < 60 && (p & 0xff) < 60, "{label}: the print is red, not {p:06x}");
        // Nothing left to ask.
        let again = Server::new(|a, _| panic!("{} asked again", a.endpoint));
        assert_eq!(run(&again, &FakeClock::default(), &c, std::slice::from_ref(&game), &[Face::SupportTexture, Face::Support], &never).pictures, 0);
    }
}

/// A playlist whose discs say no serial is asked for by its first disc's name; the playlist's own name, which only its
/// owner knows, comes last. An index line from before that was so doesn't keep it from being asked.
#[test]
fn a_playlist_without_a_serial_is_asked_by_its_first_discs_name() {
    let c = card("playlist-name");
    let game = playlist(&c, "");
    let bin = c.roms.join("psx/discs/ff7/Final Fantasy VII (USA) (Disc 1).bin");
    // An audio disc's worth of nothing: no file system, so no serial.
    std::fs::write(&bin, [0u8; 4096]).unwrap();
    let mut old = Index::default();
    old.set("FF7", &Identity { crc: 0, size: 4096, alt: None, name: "FF7.m3u".into() }, Entry::Missing);
    old.save(&c.data, "psx").unwrap();
    let server = Server::new(|a, _| match a.endpoint.as_str() {
        "ssuserInfos.php" => Say::Json(200, USER.into()),
        "jeuInfos.php" if a.query["romnom"] == "Final Fantasy VII (USA) (Disc 1).cue" => Say::Json(200, set_found()),
        "jeuInfos.php" => Say::Status(404),
        _ => Say::Png,
    });
    let r = run(&server, &FakeClock::default(), &c, std::slice::from_ref(&game), &[Face::Support], &never);
    let asked: Vec<String> = server.asked().iter().filter(|a| a.endpoint == "jeuInfos.php").map(|a| a.query["romnom"].clone()).collect();
    assert_eq!(asked, ["Final Fantasy VII (USA) (Disc 1).bin", "Final Fantasy VII (USA) (Disc 1).cue"], "{r:?}");
    assert_eq!((r.found, r.pictures), (1, 1), "{r:?}");
}

/// A disc read for the first time in this run goes by the Redump list like one read earlier.
#[test]
fn a_serial_read_in_the_run_is_named_by_the_list_on_the_card() {
    let c = card("disc-fresh-list");
    let game = playlist(&c, "BOOT = cdrom:\\SCUS_941.63;1\r\n");
    let list = c.data.join("identify").join(format!("{}.serials.tsv", crate::disc_serial::dat("psx").unwrap()));
    std::fs::create_dir_all(list.parent().unwrap()).unwrap();
    std::fs::write(&list, "SCUS94163\tFinal Fantasy VII (USA) (Disc 1)\n").unwrap();
    // The serial brings another game: the list's name says so, and is the name asked by next.
    let server = Server::new(|a, _| match a.endpoint.as_str() {
        "ssuserInfos.php" => Say::Json(200, USER.into()),
        "jeuInfos.php" if a.query.contains_key("serialnum") => Say::Json(200, disc_found(57, "", "Crash Bandicoot")),
        "jeuInfos.php" => Say::Status(404),
        _ => panic!("no picture of another game"),
    });
    let r = run(&server, &FakeClock::default(), &c, std::slice::from_ref(&game), &[Face::Support], &never);
    let last = server.asked().into_iter().filter(|a| a.endpoint == "jeuInfos.php").last().unwrap();
    assert_eq!((r.found, last.query["romnom"].as_str()), (0, "Final Fantasy VII (USA) (Disc 1).bin"), "{r:?}");
}

#[test]
fn a_disc_picture_is_taken_by_type_then_region_and_a_numbered_one_only_without_a_plain_one() {
    let media = |kind: &str, parent: &str, region: &str| serde_json::json!({ "type": kind, "parent": parent, "region": region, "format": "png" });
    let pick = |medias: Vec<Value>, face: Face| {
        let mut body: Value = serde_json::from_str(FOUND).unwrap();
        body["response"]["jeu"]["medias"] = Value::Array(medias);
        let (game, _) = parse_game(body.to_string().as_bytes()).unwrap();
        pick_media(&game.medias, face, &["us".to_string(), "eu".to_string()], 1).map(media_text)
    };
    let (rom, jeu) = ("rom", "jeu");
    // The plain type first, whatever its region; then the lowest number; a region only orders those of one type.
    assert_eq!(pick(vec![media("support-2D-1", rom, "us"), media("support-2D", jeu, "jp")], Face::Support).as_deref(), Some("support-2D(jp).png"));
    assert_eq!(pick(vec![media("support-2D-10", rom, "us"), media("support-2D-2", rom, "eu"), media("support-2D-2", rom, "us")], Face::Support).as_deref(), Some("support-2D-2(us).png"));
    assert_eq!(pick(vec![media("support-2D", rom, "us"), media("support-2D", jeu, "eu")], Face::Support).as_deref(), Some("support-2D(us).png"));
    assert_eq!(pick(vec![media("support-texture-1", rom, "eu")], Face::SupportTexture).as_deref(), Some("support-texture-1(eu).png"));
    // Not one face for another, not an unknown ending, and of a ROM's pictures only the disc's own.
    assert_eq!(pick(vec![media("support-texture-1", rom, "us"), media("support-2D-back", rom, "us"), media("support-2D-", rom, "us")], Face::Support), None);
    assert_eq!(pick(vec![media("box-2D", rom, "us"), media("box-2D", jeu, "eu")], Face::Cover).as_deref(), Some("box-2D(eu).png"));
    assert_eq!(pick(vec![media("support-2D", "editeur", "us")], Face::Support), None);
}

/// A ROM's disc picture without a region is asked for by its type alone, as ScreenScraper names it.
#[test]
fn a_disc_picture_of_no_region_is_asked_by_its_type() {
    let c = card("disc-no-region");
    let game = disc(&c, "psx", "SLES_556.73.bin", &crate::disc_serial::test_image(PS1_CNF, 2352));
    let server = Server::new(|a, _| match a.endpoint.as_str() {
        "ssuserInfos.php" => Say::Json(200, USER.into()),
        "jeuInfos.php" => {
            let mut body: Value = serde_json::from_str(&disc_found(57, "SLES-55673", "Disc Game")).unwrap();
            body["response"]["jeu"]["medias"] = serde_json::json!([{ "type": "support-2D", "parent": "rom", "format": "png" }]);
            Say::Json(200, body.to_string())
        }
        _ => Say::Png,
    });
    let r = run(&server, &FakeClock::default(), &c, std::slice::from_ref(&game), &[Face::Support], &never);
    assert_eq!((server.media(), r.pictures), (vec!["support-2D".to_string()], 1));
}

/// What isn't a whole picture is not kept, whatever it starts as: a JPEG cut short, one with a header only, an error page.
#[test]
fn a_broken_jpeg_is_no_picture() {
    let whole = jpeg_bytes();
    let mut huge = whole.clone();
    let sof = huge.windows(2).position(|w| w == [0xFF, 0xC0]).expect("a baseline JPEG");
    huge[sof + 5..sof + 9].copy_from_slice(&[0xFF; 4]);
    for (label, bytes) in [("cut", whole[..whole.len() / 2].to_vec()), ("header", whole[..20].to_vec()), ("magic", vec![0xFF, 0xD8, 0xFF]), ("huge", huge), ("page", b"<html>".to_vec())] {
        let c = card(&format!("jpeg-{label}"));
        let game = disc(&c, "psx", "SLES_556.73.bin", &crate::disc_serial::test_image(PS1_CNF, 2352));
        let server = Server::new(move |a, _| match a.endpoint.as_str() {
            "ssuserInfos.php" => Say::Json(200, USER.into()),
            "jeuInfos.php" => Say::Json(200, disc_found(57, "SLES-55673", "Disc Game")),
            _ => Say::Bytes(bytes.clone()),
        });
        let r = run(&server, &FakeClock::default(), &c, std::slice::from_ref(&game), &[Face::Support], &never);
        assert_eq!(r.pictures, 0, "{label}");
        assert!(!path(&c.data, Face::Support, "psx", &game.1).exists(), "{label}");
    }
}

#[test]
fn a_wrong_game_for_a_disc_leaves_nothing_on_the_card() {
    let c = card("disc-wrong");
    // A Saturn disc whose serial ScreenScraper answers with another game (another serial, another name).
    let mut sectors = crate::disc_serial::iso_with(&[]);
    sectors[0][..16].copy_from_slice(b"SEGA SEGASATURN ");
    sectors[0][0x20..0x2A].copy_from_slice(b"MK-81009  ");
    let game = disc(&c, "saturn", "Nights into Dreams (USA).iso", &crate::disc_serial::raw_image(&sectors, 2048, 0));
    let server = Server::new(|a, _| match a.endpoint.as_str() {
        "ssuserInfos.php" => Say::Json(200, USER.into()),
        "jeuInfos.php" => Say::Json(200, disc_found(22, "MK-81088", "Sega Rally Championship")),
        _ => panic!("no picture of a game that isn't surely this one"),
    });
    let clock = FakeClock::default();
    let r = run(&server, &clock, &c, std::slice::from_ref(&game), &[Face::BoxSide, Face::Support], &never);
    assert_eq!((r.asked, r.found, r.pictures), (1, 0, 0), "{r:?}");
    // Serial, then name and size (a raw image), then the name alone; each answer another serial, so never this disc.
    let asked: Vec<HashMap<String, String>> = server.asked().into_iter().filter(|a| a.endpoint == "jeuInfos.php").map(|a| a.query).collect();
    assert_eq!(asked.len(), 3, "{asked:?}");
    assert_eq!(asked[0]["serialnum"], "MK-81009");
    assert_eq!((asked[1]["romnom"].as_str(), asked[1]["romtaille"].clone()), ("Nights into Dreams (USA).iso", std::fs::metadata(&game.1).unwrap().len().to_string()));
    assert!(!asked[1].contains_key("serialnum"));
    assert!(asked[2]["romnom"] == "Nights into Dreams (USA).iso" && !asked[2].contains_key("romtaille") && !asked[2].contains_key("serialnum"));
    assert!(crate::screenscraper_facts::load(&c.data, "saturn", &game.1).is_none(), "no facts of another game");
    assert!(matches!(Index::load(&c.data, "saturn").files.get("Nights into Dreams (USA)"), Some((_, _, Entry::Missing))));
    // Noted: the next run asks nothing for it.
    let again = Server::new(|a, _| match a.endpoint.as_str() {
        "ssuserInfos.php" => Say::Json(200, USER.into()),
        other => panic!("{other} asked again"),
    });
    let r = run(&again, &clock, &c, std::slice::from_ref(&game), &[Face::BoxSide], &never);
    assert_eq!(r.asked, 0);
}

#[test]
fn a_disc_without_a_serial_is_found_by_its_name_when_the_answer_has_it() {
    let c = card("disc-name");
    let game = disc(&c, "pcenginecd", "Ys Book I & II (USA).cue", b"FILE \"Ys.bin\" BINARY\n TRACK 01 AUDIO\n INDEX 01 00:00:00\n");
    let server = Server::new(|a, _| match a.endpoint.as_str() {
        "ssuserInfos.php" => Say::Json(200, USER.into()),
        "jeuInfos.php" => Say::Json(200, disc_found(114, "", "Ys Book I & II")),
        _ => Say::Png,
    });
    let clock = FakeClock::default();
    let r = run(&server, &clock, &c, std::slice::from_ref(&game), &[Face::BoxSide], &never);
    assert_eq!((r.asked, r.found, r.pictures), (1, 1, 1), "{r:?}");
    let ask = server.asked().into_iter().find(|a| a.endpoint == "jeuInfos.php").unwrap().query;
    assert_eq!((ask["romnom"].as_str(), ask["romtype"].as_str()), ("Ys Book I & II (USA).cue", "iso"));
    assert!(!ask.contains_key("serialnum") && !ask.contains_key("romtaille") && !ask.contains_key("crc"));
}

#[test]
fn discs_asked_by_name_alone_keep_the_days_unknown_games() {
    // A folder of discs ScreenScraper doesn't know by their names: a run stops asking after `ARCADE_MISSES` in a row,
    // like arcade sets, and a disc with a serial is still asked.
    let c = card("disc-misses");
    let mut games: Vec<(String, PathBuf)> = (0..15).map(|i| disc(&c, "neocd", &format!("Unknown {i}.iso"), &[0u8; 64])).collect();
    games.push(disc(&c, "psx", "SLES_556.73.bin", &crate::disc_serial::test_image(PS1_CNF, 2352)));
    let server = Server::new(|a, _| match a.endpoint.as_str() {
        "ssuserInfos.php" => Say::Json(200, USER.into()),
        "jeuInfos.php" if a.query.contains_key("serialnum") => Say::Json(200, disc_found(57, "SLES-55673", "x")),
        "jeuInfos.php" => Say::Status(404),
        _ => Say::Png,
    });
    let clock = FakeClock::default();
    let r = run(&server, &clock, &c, &games, &[Face::BoxSide], &never);
    // Each raw image is asked by its name and size, then by its name.
    let names = server.asked().iter().filter(|a| a.endpoint == "jeuInfos.php" && !a.query.contains_key("serialnum")).count();
    assert_eq!(names, 2 * ARCADE_MISSES, "{r:?}");
    assert_eq!(r.found, 1, "the disc with a serial is asked: {r:?}");
}

#[test]
fn the_disc_with_a_serial_goes_before_the_ones_without() {
    let c = card("disc-order");
    let named = disc(&c, "psx", "Later.bin", &crate::disc_serial::test_image(PS1_CNF, 2352));
    let plain = disc(&c, "psx", "Plain.chd", &[0; 64]);
    let arcade = c.game("fbneo", "sf2.zip", &[1; 8]);
    let cart = c.game("gba", "Cart (USA).gba", &[2; 8]);
    crate::disc_serial::run_until(&c.data, std::slice::from_ref(&named), &|_| None, false, || false);
    let serials = crate::disc_serial::Cache::load(&c.data);
    let names: crate::rom_id::Names = [(cart.1.clone(), "Cart".to_string())].into_iter().collect();
    let mut games = vec![arcade.clone(), plain.clone(), named.clone(), cart.clone()];
    prioritize_recognized(&mut games, &names, &serials);
    assert_eq!(games, vec![cart, named, plain, arcade]);
}

#[test]
fn look_up_again_takes_screenscrapers_part_of_the_game_away() {
    // "Refresh artwork" left a wrong match's spine, back, labels and facts behind.
    let c = card("forget-all");
    let game = c.game("gba", "Test Quest (Europe).gba", &[7; 64]);
    let faces = [Face::BoxSide, Face::BoxBack, Face::Support, Face::SupportTexture];
    let clock = FakeClock::default();
    run(&Server::usual(), &clock, &c, std::slice::from_ref(&game), &faces, &never);
    // Fetch the secondary support face explicitly too so forget_all is proven to clean up both support files.
    run(&Server::usual(), &clock, &c, std::slice::from_ref(&game), &[Face::Support], &never);
    for f in faces {
        assert!(path(&c.data, f, "gba", &game.1).exists(), "{f:?}");
    }
    crate::screenscraper_facts::save(&c.data, "gba", &game.1, &crate::screenscraper_facts::parse(include_bytes!("../testdata/screenscraper/jeuInfos-facts.json")));
    assert!(crate::screenscraper_facts::load(&c.data, "gba", &game.1).is_some());
    let other = c.game("gba", "Other (USA).gba", &[8; 64]);
    run(&Server::usual(), &clock, &c, std::slice::from_ref(&other), &[Face::BoxSide], &never);
    forget_all(&c.data, "gba", &game.1);
    for f in faces {
        assert!(!path(&c.data, f, "gba", &game.1).exists(), "{f:?} stayed");
    }
    assert!(crate::screenscraper_facts::load(&c.data, "gba", &game.1).is_none());
    let index = Index::load(&c.data, "gba");
    assert!(!index.files.contains_key("Test Quest (Europe)") && index.files.contains_key("Other (USA)"), "only that game's line goes");
    assert!(path(&c.data, Face::BoxSide, "gba", &other.1).exists(), "another game's spine stays");
}

/// A disc whose serial ScreenScraper didn't know, on a day already half spent on unknown games,
/// must not be noted as unknown for good: its name questions were never asked, so a later day asks it again.
#[test]
fn a_disc_whose_name_questions_wait_for_another_day_is_not_noted_as_unknown() {
    let c = card("disc-half");
    let game = disc(&c, "psx", "SLES_556.73.bin", &crate::disc_serial::test_image(PS1_CNF, 2352));
    let user = USER.replace("\"requestskotoday\": \"3\"", "\"requestskotoday\": \"999\"");
    let server = Server::new(move |a, _| match a.endpoint.as_str() {
        "ssuserInfos.php" => Say::Json(200, user.clone()),
        "jeuInfos.php" => Say::Status(404),
        _ => Say::Png,
    });
    let clock = FakeClock::default();
    run(&server, &clock, &c, std::slice::from_ref(&game), &[Face::BoxSide], &never);
    let asked: Vec<Asked> = server.asked().into_iter().filter(|a| a.endpoint == "jeuInfos.php").collect();
    assert_eq!(asked.len(), 1, "the serial only: the day's misses are half used after it");
    assert!(asked[0].query.contains_key("serialnum"));
    assert!(Index::load(&c.data, "psx").is_empty(), "not noted: asked again another day");
    // The same day, another run doesn't spend another miss on the same serial.
    let again = Server::new(|a, _| match a.endpoint.as_str() {
        "ssuserInfos.php" => Say::Json(200, USER.replace("\"requestskotoday\": \"3\"", "\"requestskotoday\": \"1000\"")),
        other => panic!("{other} asked again the same day"),
    });
    let r = run(&again, &clock, &c, std::slice::from_ref(&game), &[Face::BoxSide], &never);
    assert_eq!(r.asked, 0);
}

/// A live answer (03.12.2026): Final Fantasy VII by its serial alone, no `romserial` in it. Found, its spine fetched.
#[test]
fn a_disc_is_found_by_its_serial_as_screenscraper_really_answers() {
    let c = card("disc-live");
    let cnf = "BOOT = cdrom:\\SCUS_941.63;1\r\nTCB = 4\r\n";
    let game = disc(&c, "psx", "SCUS_941.63.bin", &crate::disc_serial::test_image(cnf, 2352));
    let server = Server::new(|a, _| match a.endpoint.as_str() {
        "ssuserInfos.php" => Say::Json(200, USER.into()),
        "jeuInfos.php" if a.query.get("serialnum").map(String::as_str) == Some("SCUS-94163") => Say::Json(200, include_str!("../testdata/screenscraper/jeuInfos-disc-psx.json").into()),
        "jeuInfos.php" => Say::Status(404),
        _ => Say::Png,
    });
    let clock = FakeClock::default();
    let r = run(&server, &clock, &c, std::slice::from_ref(&game), &[Face::BoxSide], &never);
    assert_eq!((r.asked, r.found, r.pictures), (1, 1, 1), "{r:?}");
    assert_eq!(server.asked().iter().filter(|a| a.endpoint == "jeuInfos.php").count(), 1);
    assert!(crate::screenscraper_facts::load(&c.data, "psx", &game.1).is_some_and(|f| !f.synopsis.is_empty()));
}

/// NEC PC-98: its games are asked for under ScreenScraper's PC-98 (system 208, "NEC PC-9801"), by ROCKNIX's id
/// `pc-9800` and by dArkOS's `pc98`. Without an id the box art download skipped every PC-98 game.
#[test]
fn pc98_games_are_asked_for_under_screenscrapers_pc98() {
    assert_eq!(system_id("pc-9800"), Some(208));
    assert_eq!(system_id("pc98"), Some(208));
}

/// Builds a minimal NCSD (.3ds) image whose partition 0 NCCH header carries `product_code` at 0x150.
fn ncsd_3ds(product_code: &str) -> Vec<u8> {
    let mut img = vec![0u8; 0x600];
    img[0x100..0x104].copy_from_slice(b"NCSD");
    // Partition 0 at 1 * 0x200 = 0x200.
    img[0x120..0x124].copy_from_slice(&1u32.to_le_bytes());
    img[0x300..0x304].copy_from_slice(b"NCCH");
    let b = product_code.as_bytes();
    img[0x350..0x350 + b.len()].copy_from_slice(b);
    img
}

/// Builds a minimal Nintendo DS header with `game_code` at 0x0C and the retail Nintendo logo CRC (0xCF56) at 0x15C.
fn nds_header(game_code: &str, dsi: bool) -> Vec<u8> {
    let mut img = vec![0u8; 0x200];
    img[0x0C..0x10].copy_from_slice(&game_code.as_bytes()[..4]);
    img[0x12] = if dsi { 0x02 } else { 0x00 };
    img[0x15C..0x15E].copy_from_slice(&[0x56, 0xCF]);
    img
}

#[test]
fn nintendo_3ds_is_found_by_ncch_serial_and_gets_spine_and_preferred_label_only() {
    let c = card("3ds-serial");
    let game = disc(&c, "3ds", "Mario Kart 7 (Europe).3ds", &ncsd_3ds("CTR-P-AMKP"));
    let server = Server::new(|a, _| match a.endpoint.as_str() {
        "ssuserInfos.php" => Say::Json(200, USER.into()),
        "jeuInfos.php" => Say::Json(200, disc_found(17, "LNA-CTR-AMKP-EUR", "Mario Kart 7")),
        _ => Say::Png,
    });
    let clock = FakeClock::default();
    let r = run(&server, &clock, &c, std::slice::from_ref(&game), &[Face::BoxSide, Face::SupportTexture, Face::Support], &never);
    assert_eq!((r.asked, r.found, r.no_checksum, r.ended), (1, 1, 0, Ended::Done), "{r:?}");
    let ask = server.asked().into_iter().find(|a| a.endpoint == "jeuInfos.php").unwrap();
    assert_eq!((ask.query["serialnum"].as_str(), ask.query["romtype"].as_str(), ask.query["systemeid"].as_str()), ("CTR-P-AMKP", "rom", "17"));
    // 3DS prefers support-texture; once saved and usable, support-2D is NOT downloaded (exact request count = 4).
    assert_eq!(server.media(), ["box-2D-side(us)", "support-texture(eu)"]);
    assert_eq!(server.asked().len(), 4, "exact requests: ssuserInfos + jeuInfos + box-2D-side + support-texture");
    for f in [Face::BoxSide, Face::SupportTexture] {
        assert!(crate::image::png_size(&path(&c.data, f, "3ds", &game.1)).is_some(), "{f:?}");
    }
    assert!(!path(&c.data, Face::Support, "3ds", &game.1).exists(), "secondary support-2D must not be fetched");
    // A repeat run sends zero requests because the preferred support label satisfies the support slot.
    let again = Server::new(|a, _| panic!("unexpected repeat request: {} {:?}", a.endpoint, a.query));
    let r2 = run(&again, &clock, &c, std::slice::from_ref(&game), &[Face::BoxSide, Face::SupportTexture, Face::Support], &never);
    assert_eq!((r2.asked, r2.pictures), (0, 0));
    assert_eq!(disc::serial_region("3ds", "CTR-P-AMKP"), Some("eu"));
    assert_eq!(disc::serial_region("3ds", "CTR-P-AQEE"), Some("us"));
    assert_eq!(disc::serial_region("3ds", "CTR-P-AREJ"), Some("jp"));
}

#[test]
fn support_label_fallback_downloads_secondary_only_when_preferred_is_missing_or_unusable() {
    let clock = FakeClock::default();

    // Case 1: Cartridge whose preferred support-texture returns 404 falls back to support-2D.
    let c1 = card("support-fallback-404");
    let g1 = c1.game("gba", "Test Quest (Europe).gba", &[7; 64]);
    let s1 = Server::new(|a, _| match a.endpoint.as_str() {
        "ssuserInfos.php" => Say::Json(200, USER.into()),
        "jeuInfos.php" => Say::Json(200, FOUND.into()),
        "mediaJeu.php" if a.query["media"].starts_with("support-texture") => Say::Status(404),
        _ => Say::Png,
    });
    let r1 = run(&s1, &clock, &c1, std::slice::from_ref(&g1), &[Face::SupportTexture, Face::Support], &never);
    assert_eq!(s1.media(), ["support-texture(eu)", "support-2D(wor)"]);
    assert_eq!(s1.asked().len(), 4, "ssuserInfos + jeuInfos + 404 support-texture + fallback support-2D");
    assert_eq!(r1.pictures, 1);
    assert!(path(&c1.data, Face::Support, "gba", &g1.1).exists());

    // Case 2: Cartridge whose preferred support-texture is an unusable empty transparent PNG falls back to support-2D.
    let c2 = card("support-fallback-hollow");
    let g2 = c2.game("gba", "Test Quest (Europe).gba", &[7; 64]);
    let s2 = Server::new(|a, _| match a.endpoint.as_str() {
        "ssuserInfos.php" => Say::Json(200, USER.into()),
        "jeuInfos.php" => Say::Json(200, FOUND.into()),
        "mediaJeu.php" if a.query["media"].starts_with("support-texture") => Say::Bytes(transparent_png_bytes()),
        _ => Say::Png,
    });
    let r2 = run(&s2, &clock, &c2, std::slice::from_ref(&g2), &[Face::SupportTexture, Face::Support], &never);
    assert_eq!(s2.media(), ["support-texture(eu)", "support-2D(wor)"]);
    assert_eq!(r2.pictures, 2);
    assert!(path(&c2.data, Face::Support, "gba", &g2.1).exists());

    // Case 3: Round disc whose preferred support-2D is 404 falls back to support-texture in the same pass.
    let c3 = card("disc-support-fallback-404");
    let g3 = disc(&c3, "psx", "SLES_556.73.bin", &crate::disc_serial::test_image(PS1_CNF, 2352));
    let s3 = Server::new(|a, _| match a.endpoint.as_str() {
        "ssuserInfos.php" => Say::Json(200, USER.into()),
        "jeuInfos.php" => Say::Json(200, disc_found(57, "SLES-55673", "Disc Game")),
        "mediaJeu.php" if a.query["media"].starts_with("support-2D") => Say::Status(404),
        _ => Say::Png,
    });
    let r3 = run(&s3, &clock, &c3, std::slice::from_ref(&g3), &[Face::SupportTexture, Face::Support], &never);
    assert_eq!(s3.media(), ["support-2D(wor)", "support-texture(eu)"]);
    assert_eq!(r3.pictures, 1);
    assert!(path(&c3.data, Face::SupportTexture, "psx", &g3.1).exists());

    // Case 4: Non-intended systems (e.g. DOS) and non-DS oversized files do not trigger serial/name fallback requests.
    let c4 = card("fallback-scope-guard");
    let dos_game = disc(&c4, "dos", "Doom.exe", &[1u8; 32]);
    let s4 = Server::new(|a, _| panic!("non-intended system must not send requests: {} {:?}", a.endpoint, a.query));
    let r4 = run(&s4, &clock, &c4, std::slice::from_ref(&dos_game), &[Face::BoxSide], &never);
    assert_eq!((r4.asked, r4.no_checksum), (0, 1));
    assert_eq!(s4.asked().len(), 0);
}

#[test]
fn nintendo_3ds_container_without_ncch_header_is_found_by_name() {
    let c = card("3ds-cia");
    let game = disc(&c, "3ds", "Legend of Zelda, The - Ocarina of Time 3D (USA).cia", &[0u8; 64]);
    let server = Server::new(|a, _| match a.endpoint.as_str() {
        "ssuserInfos.php" => Say::Json(200, USER.into()),
        "jeuInfos.php" => Say::Json(200, disc_found(17, "", "The Legend of Zelda: Ocarina of Time 3D")),
        _ => Say::Png,
    });
    let clock = FakeClock::default();
    let r = run(&server, &clock, &c, std::slice::from_ref(&game), &[Face::BoxSide, Face::Support], &never);
    assert_eq!((r.asked, r.found, r.pictures, r.no_checksum), (1, 1, 2, 0), "{r:?}");
    let ask = server.asked().into_iter().find(|a| a.endpoint == "jeuInfos.php").unwrap().query;
    assert_eq!((ask["romtype"].as_str(), ask["systemeid"].as_str()), ("rom", "17"));
    assert!(!ask.contains_key("serialnum") && !ask.contains_key("romtaille"));
}

#[test]
fn nds_header_serial_and_region_are_read_for_large_cartridge_fallback() {
    let c = card("nds-serial");
    let (_, rom) = disc(&c, "nds", "Pokemon - HeartGold Version (USA).nds", &nds_header("IPKE", false));
    let (_, dsi) = disc(&c, "nds", "Pokemon - Black Version (Europe).nds", &nds_header("IRBP", true));
    assert_eq!(crate::disc_serial::serial_for("nds", &rom, &|| false).unwrap().as_deref(), Some("NTR-IPKE"));
    assert_eq!(crate::disc_serial::serial_for("nds", &dsi, &|| false).unwrap().as_deref(), Some("TWL-IRBP"));
    assert_eq!(disc::serial_region("nds", "NTR-IPKE"), Some("us"));
    assert_eq!(disc::serial_region("nds", "TWL-IRBP"), Some("eu"));
    assert_eq!(disc::nintendo_game_code("nds", "NTR-IPKE").as_deref(), Some("IPKE"));
    assert_eq!(disc::rom_type("nds"), "rom");
}

#[test]
fn every_major_system_has_screenscraper_lookup_spine_and_real_label_target() {
    let mut text = crate::text::Text::new();
    let look = crate::cabinet_art::Look { color: 0x203050, band: 0x506080, plastic: 0x606060, tape: false };
    let sample_spine = crate::image::Image { w: 64, h: 400, px: vec![0x2080d0; 64 * 400] };
    for (sys, rom) in [
        ("3ds", "Mario Kart 7 (Europe).3ds"),
        ("n3ds", "Mario Kart 7 (Europe).3ds"),
        ("nds", "Mario Kart DS (Europe).nds"),
        ("gba", "Metroid Fusion (USA).gba"),
        ("gb", "Tetris (World).gb"),
        ("gbc", "Pokemon Crystal (USA).gbc"),
        ("nes", "Super Mario Bros. (World).nes"),
        ("snes", "Super Metroid (USA).sfc"),
        ("n64", "Super Mario 64 (USA).z64"),
        ("megadrive", "Sonic the Hedgehog (USA).md"),
        ("genesis", "Sonic the Hedgehog (USA).md"),
        ("mastersystem", "Alex Kidd (Europe).sms"),
        ("gamegear", "Sonic Chaos (USA).gg"),
        ("psx", "Ridge Racer (USA).chd"),
        ("ps2", "Gran Turismo 4 (USA).iso"),
        ("gamecube", "Super Smash Bros. Melee (USA).rvz"),
        ("wii", "Super Mario Galaxy (USA).rvz"),
        ("dreamcast", "Sonic Adventure (USA).chd"),
        ("saturn", "Sega Rally (USA).chd"),
        ("psp", "Patapon (USA).iso"),
        ("xbox", "Halo (USA).iso"),
    ] {
        assert!(system_id(sys).is_some(), "{sys}: missing ScreenScraper system_id");
        assert!(
            crate::rom_id::dat_name(sys).is_some() || disc::is_disc(sys) || crate::arcade_names::is_arcade(sys),
            "{sys}: silently skipped by ScreenScraper (no checksum, disc/card, or arcade lookup)"
        );
        let m = crate::media::Medium::of(sys);
        let fallback = crate::media::spine(&mut text, m, 1.0, look, "Test Game");
        assert!(fallback.w > 0 && fallback.h > 0, "{sys}: fallback spine failed");
        let real = crate::media::photo_spine(m, 1.0, look, &sample_spine);
        assert!(real.is_some(), "{sys}: real photo_spine failed");
        assert!(crate::real_label::Target::of(sys, rom).is_some(), "{sys}: missing real_label Target");
    }
}

/// Settings → Games → RomM → Box art from RomM first, through a real local RomM: on, a game RomM has a cover for gets it
/// and ScreenScraper is asked nothing for it (not even the account); a game whose cover RomM can't give (404) is asked of
/// ScreenScraper as before. Off: ScreenScraper's box art, RomM not asked.
#[test]
fn box_art_from_romm_first_leaves_screenscraper_only_what_romm_cant_give() {
    use crate::testutil::{png_of, romm_entry, romm_paired, HttpMock, Reply};
    let romms = png_of(30, 42, [20, 160, 40]);
    let romm = HttpMock::new(vec![("/assets/romm/resources/roms/1/cover/big.png".into(), Reply::ok(romms.clone()))]);
    let list = || {
        vec![
            romm_entry(1, "gba", "A (USA).gba", Some("/assets/romm/resources/roms/1/cover/big.png"), None),
            romm_entry(2, "gba", "B (USA).gba", Some("/assets/romm/resources/roms/2/cover/big.png"), None),
        ]
    };
    let clock = FakeClock::default();
    // On, RomM has the cover: nothing for ScreenScraper.
    let c = card("romm-first");
    let a = c.game("gba", "A (USA).gba", &[1; 32]);
    romm_paired(&c.data, &romm.url, list(), true);
    let server = Server::usual();
    run(&server, &clock, &c, std::slice::from_ref(&a), &[Face::Cover], &never);
    assert!(server.asked().is_empty(), "{:?}", server.endpoints());
    assert_eq!(std::fs::read(path(&c.data, Face::Cover, "gba", &a.1)).unwrap(), romms);
    // On, RomM answers 404 for its cover: ScreenScraper's.
    let b = c.game("gba", "B (USA).gba", &[2; 32]);
    let server = Server::usual();
    run(&server, &clock, &c, std::slice::from_ref(&b), &[Face::Cover], &never);
    assert_eq!(server.media(), ["box-2D(eu)"], "ScreenScraper's box art");
    assert_eq!(std::fs::read(path(&c.data, Face::Cover, "gba", &b.1)).unwrap(), png_bytes());
    assert_eq!(romm.heads("/assets/romm/resources/roms/2/").len(), 1, "RomM was asked first");
    // Off: ScreenScraper's, RomM not asked.
    let off = card("romm-first-off");
    let a = off.game("gba", "A (USA).gba", &[1; 32]);
    romm_paired(&off.data, &romm.url, list(), false);
    let before = romm.asked();
    let server = Server::usual();
    run(&server, &clock, &off, std::slice::from_ref(&a), &[Face::Cover], &never);
    assert_eq!(server.media(), ["box-2D(eu)"], "ScreenScraper's box art");
    assert_eq!(romm.asked(), before, "off: RomM is not asked");
}

#[test]
fn index_flushes_are_batched_instead_of_fsyncing_every_game() {
    use std::os::unix::fs::MetadataExt;
    let _lock = crate::covers::READER_TEST.lock().unwrap_or_else(|e| e.into_inner());
    let c = card("index-batch");
    let games: Vec<(String, PathBuf)> = (0..40)
        .map(|i| c.game("gba", &format!("Game {i:02} (USA).gba"), &[i as u8; 32]))
        .collect();
    let server = Server::new(|a, _| match a.endpoint.as_str() {
        "ssuserInfos.php" => Say::Json(200, USER.into()),
        "jeuInfos.php" => Say::Json(200, FOUND.into()),
        // Return NOMEDIA so each game touches index.set twice (once on jeuInfos, once when trimming missing media).
        _ => Say::Text("NOMEDIA"),
    });
    let clock = FakeClock::default();
    let tsv_path = index_file(&c.data, "gba");
    let writes = std::cell::Cell::new(0usize);
    let last_stamp = std::cell::Cell::new(None::<(u64, u64)>);
    let observe = || {
        if let Ok(m) = std::fs::metadata(&tsv_path) {
            let stamp = (m.ino(), m.len());
            if last_stamp.get() != Some(stamp) {
                last_stamp.set(Some(stamp));
                writes.set(writes.get() + 1);
            }
        }
    };
    let mut client = Client::new(&server, &clock, BASE, test_dev(), Some(player())).unwrap();
    let res = run_until(&mut client, &c.data, &games, &[Face::Cover], &|_| observe(), &never);
    observe();
    assert_eq!(res.ended, Ended::Done);
    assert_eq!(res.found, 40);
    // 40 games with batch size 16 -> 2 periodic flushes + 1 final flush = 3 writes (vs 40-80 unbatched -> >92% reduction).
    assert!(
        writes.get() <= 4,
        "expected batched index flushes (<= 4 writes for 40 games), observed {}",
        writes.get()
    );
    let saved = Index::load(&c.data, "gba");
    assert_eq!(saved.files.len(), 40, "all 40 games must be persisted on disk");

    // Early stop mid-batch must still flush dirty index entries via Drop.
    let c2 = card("index-batch-stop");
    let partial_games: Vec<(String, PathBuf)> = (0..10)
        .map(|i| c2.game("gba", &format!("Early {i:02} (USA).gba"), &[100 + i as u8; 32]))
        .collect();
    let seen = std::sync::atomic::AtomicUsize::new(0);
    let mut client2 = Client::new(&server, &clock, BASE, test_dev(), Some(player())).unwrap();
    let res2 = run_until(
        &mut client2,
        &c2.data,
        &partial_games,
        &[Face::Cover],
        &|p| seen.store(p.done, std::sync::atomic::Ordering::SeqCst),
        &|| seen.load(std::sync::atomic::Ordering::SeqCst) >= 5,
    );
    assert_eq!(res2.ended, Ended::Stopped);
    let saved_partial = Index::load(&c2.data, "gba");
    assert_eq!(saved_partial.files.len(), 5, "early stop must flush dirty index entries on drop");
}

/// Builds an Android SAF picked-folder fixture with 0-byte placeholder files and their Android-listed sizes.
fn saf_card(label: &str, docs: &[(&str, i64)]) -> (Card, crate::android_handheld::picked::TestDataGuard, PathBuf) {
    use crate::android_handheld::picked;
    let c = card(label);
    let guard = picked::with_test_data(&c.data);
    let tree = "content://com.android.externalstorage.documents/tree/primary%3AROMs";
    let list: Vec<crate::document_library::Document> = docs
        .iter()
        .map(|(rel, size)| crate::document_library::Document {
            uri: format!("content://com.android.externalstorage.documents/document/primary%3AROMs/{rel}"),
            id: format!("primary:ROMs/{rel}"),
            authority: crate::android_handheld::STORAGE_AUTHORITY.to_string(),
            relative: (*rel).to_string(),
            root_name: "ROMs".to_string(),
            size: *size,
            sheet: String::new(),
        })
        .collect();
    let mut index = picked::Index::default();
    picked::sync(&c.data, &mut index, tree, &list).unwrap();
    index.save(&c.data).unwrap();
    let mirror = picked::mirror_root(&c.data, "primary:ROMs");
    (c, guard, mirror)
}

#[test]
fn android_saf_zip_7z_loose_and_disc_placeholders_fetch_real_spines_across_systems() {
    let (c, _guard, mirror) = saf_card(
        "android-saf-spines",
        &[
            ("gba/Legend of Zelda, The - The Minish Cap (USA).zip", 16_777_216),
            ("gba/Pokemon - Emerald Version (USA, Europe).7z", 8_388_608),
            ("snes/Super Metroid (Japan, USA).zip", 3_145_728),
            ("snes/Yoshi's Cookie (USA).zip", 524_288),
            ("snes/Zombies Ate My Neighbors (USA).zip", 1_048_576),
            ("snes/Ys III - Wanderers from Ys (USA).zip", 1_048_576),
            ("snes/Young Merlin (USA).zip", 1_048_576),
            ("snes/X-Men - Mutant Apocalypse (USA).zip", 2_097_152),
            ("nes/Super Mario Bros. 3 (USA).7z", 393_232),
            ("gb/Legend of Zelda, The - Link's Awakening DX (USA, Europe).zip", 1_048_576),
            ("gb/Pokemon - Red Version (USA, Europe).zip", 524_288),
            ("megadrive/Sonic The Hedgehog 2 (World).zip", 1_048_576),
            ("n64/Super Mario 64 (USA).zip", 8_388_608),
            ("nds/Mario Kart DS (USA).nds", 33_554_432),
            ("nds/Rune Factory - A Fantasy Harvest Moon (USA).zip", 67_108_864),
            ("pcengine/Bonk's Adventure (USA).zip", 524_288),
            ("gamegear/Sonic Chaos (USA, Europe).7z", 524_288),
            ("mastersystem/Alex Kidd in Miracle World (USA, Europe).zip", 262_144),
            ("psx/Final Fantasy VII (USA) (Disc 1).chd", 450_000_000),
            ("gba/Metroid Fusion (USA).gba", 8_388_608),
            ("gba/Wrong Match Test (USA).zip", 4_194_304),
        ],
    );

    let games = vec![
        ("gba".into(), mirror.join("gba/Legend of Zelda, The - The Minish Cap (USA).zip")),
        ("gba".into(), mirror.join("gba/Pokemon - Emerald Version (USA, Europe).7z")),
        ("snes".into(), mirror.join("snes/Super Metroid (Japan, USA).zip")),
        ("snes".into(), mirror.join("snes/Yoshi's Cookie (USA).zip")),
        ("snes".into(), mirror.join("snes/Zombies Ate My Neighbors (USA).zip")),
        ("snes".into(), mirror.join("snes/Ys III - Wanderers from Ys (USA).zip")),
        ("snes".into(), mirror.join("snes/Young Merlin (USA).zip")),
        ("snes".into(), mirror.join("snes/X-Men - Mutant Apocalypse (USA).zip")),
        ("nes".into(), mirror.join("nes/Super Mario Bros. 3 (USA).7z")),
        ("gb".into(), mirror.join("gb/Legend of Zelda, The - Link's Awakening DX (USA, Europe).zip")),
        ("gb".into(), mirror.join("gb/Pokemon - Red Version (USA, Europe).zip")),
        ("megadrive".into(), mirror.join("megadrive/Sonic The Hedgehog 2 (World).zip")),
        ("n64".into(), mirror.join("n64/Super Mario 64 (USA).zip")),
        ("nds".into(), mirror.join("nds/Mario Kart DS (USA).nds")),
        ("nds".into(), mirror.join("nds/Rune Factory - A Fantasy Harvest Moon (USA).zip")),
        ("pcengine".into(), mirror.join("pcengine/Bonk's Adventure (USA).zip")),
        // Also verify system aliases ("gg", "sms") against SAF placeholders.
        ("gg".into(), mirror.join("gamegear/Sonic Chaos (USA, Europe).7z")),
        ("sms".into(), mirror.join("mastersystem/Alex Kidd in Miracle World (USA, Europe).zip")),
        ("psx".into(), mirror.join("psx/Final Fantasy VII (USA) (Disc 1).chd")),
        ("gba".into(), mirror.join("gba/Metroid Fusion (USA).gba")),
        ("gba".into(), mirror.join("gba/Wrong Match Test (USA).zip")),
    ];

    for (_, rom) in &games {
        assert!(crate::android_handheld::picked::is_placeholder(rom), "expected SAF placeholder: {}", rom.display());
        assert_eq!(std::fs::metadata(rom).unwrap().len(), 0, "SAF placeholder is 0 bytes on disk");
    }

    let make_answer = |sys_id: u32, title: &str, romfile: &str| {
        let mut body: Value = serde_json::from_str(FOUND).unwrap();
        let jeu = &mut body["response"]["jeu"];
        jeu["systeme"]["id"] = Value::String(sys_id.to_string());
        jeu["noms"] = serde_json::json!([{ "region": "us", "text": title }]);
        jeu["rom"]["romserial"] = Value::String(String::new());
        jeu["rom"]["romfilename"] = Value::String(romfile.to_string());
        jeu["synopsis"] = serde_json::json!([{ "langue": "en", "text": format!("Synopsis for {title}.") }]);
        body.to_string()
    };

    let server = Server::new(move |a, _| match a.endpoint.as_str() {
        "ssuserInfos.php" => Say::Json(200, USER.into()),
        "jeuInfos.php" => {
            assert!(!a.query.contains_key("crc"), "SAF placeholder must not send a 0-byte CRC: {:?}", a.query);
            assert!(!a.query.contains_key("romtaille"), "SAF placeholder must not send raw size: {:?}", a.query);
            let romnom = a.query["romnom"].as_str();
            let expected_romtype = if romnom.ends_with(".chd") { "iso" } else { "rom" };
            assert_eq!(a.query["romtype"].as_str(), expected_romtype, "wrong romtype for {romnom}");
            let (sys, title, romfile) = match romnom {
                "Legend of Zelda, The - The Minish Cap (USA).zip" => (12, "The Legend of Zelda: The Minish Cap", "Legend of Zelda, The - The Minish Cap (USA).gba"),
                "Pokemon - Emerald Version (USA, Europe).7z" => (12, "Pokémon Emerald Version", "Pokemon - Emerald Version (USA, Europe).gba"),
                "Super Metroid (Japan, USA).zip" => (4, "Super Metroid", "Super Metroid (Japan, USA).sfc"),
                "Yoshi's Cookie (USA).zip" => (4, "Yoshi's Cookie", "Yoshi's Cookie (USA).sfc"),
                "Zombies Ate My Neighbors (USA).zip" => (4, "Zombies Ate My Neighbors", "Zombies Ate My Neighbors (USA).sfc"),
                "Ys III - Wanderers from Ys (USA).zip" => (4, "Ys III: Wanderers from Ys", "Ys III - Wanderers from Ys (USA).sfc"),
                "Young Merlin (USA).zip" => (4, "Young Merlin", "Young Merlin (USA).sfc"),
                "X-Men - Mutant Apocalypse (USA).zip" => (4, "X-Men: Mutant Apocalypse", "X-Men - Mutant Apocalypse (USA).sfc"),
                "Super Mario Bros. 3 (USA).7z" => (3, "Super Mario Bros. 3", "Super Mario Bros. 3 (USA).nes"),
                // GBC game stored inside the GB folder returns system 10 (parent 9).
                "Legend of Zelda, The - Link's Awakening DX (USA, Europe).zip" => (10, "The Legend of Zelda: Link's Awakening DX", "Legend of Zelda, The - Link's Awakening DX (USA, Europe).gbc"),
                // Shortened ScreenScraper title matched via exact romfilename stem.
                "Pokemon - Red Version (USA, Europe).zip" => (9, "Pokémon Red", "Pokemon - Red Version (USA, Europe).gb"),
                "Sonic The Hedgehog 2 (World).zip" => (1, "Sonic the Hedgehog 2", "Sonic The Hedgehog 2 (World).md"),
                "Super Mario 64 (USA).zip" => (14, "Super Mario 64", "Super Mario 64 (USA).z64"),
                "Mario Kart DS (USA).nds" => (15, "Mario Kart DS", "Mario Kart DS (USA).nds"),
                "Rune Factory - A Fantasy Harvest Moon (USA).zip" => (15, "Rune Factory: A Fantasy Harvest Moon", "Rune Factory - A Fantasy Harvest Moon (USA).nds"),
                "Bonk's Adventure (USA).zip" => (31, "Bonk's Adventure", "Bonk's Adventure (USA).pce"),
                "Sonic Chaos (USA, Europe).7z" => (21, "Sonic Chaos", "Sonic Chaos (USA, Europe).gg"),
                "Alex Kidd in Miracle World (USA, Europe).zip" => (2, "Alex Kidd in Miracle World", "Alex Kidd in Miracle World (USA, Europe).sms"),
                "Final Fantasy VII (USA) (Disc 1).chd" => (57, "Final Fantasy VII", "Final Fantasy VII (USA) (Disc 1).bin"),
                "Metroid Fusion (USA).gba" => (12, "Metroid Fusion", "Metroid Fusion (USA).gba"),
                // Deliberately mismatched game: disc::judge must reject it so no wrong spine is downloaded.
                "Wrong Match Test (USA).zip" => (12, "Completely Different Game", "Completely Different Game (USA).gba"),
                other => panic!("unexpected SAF romnom lookup: {other}"),
            };
            Say::Json(200, make_answer(sys, title, romfile))
        }
        "mediaJeu.php" => Say::Png,
        other => panic!("unexpected endpoint: {other}"),
    });

    let clock = FakeClock::default();
    let r = run(&server, &clock, &c, &games, &[Face::BoxSide], &never);
    assert_eq!(r.ended, Ended::Done);
    assert_eq!(r.no_checksum, 0, "no SAF zip/7z/loose/disc placeholder should be dropped as no_checksum: {r:?}");
    assert_eq!(r.asked, 21, "every SAF game should be queried: {r:?}");
    assert_eq!(r.found, 20, "20 valid matches + 1 strictly rejected wrong match: {r:?}");
    assert_eq!(r.pictures, 20, "every matched SAF game downloads its real spine: {r:?}");

    for (sys, rom) in &games[..20] {
        let spine = path(&c.data, Face::BoxSide, sys, rom);
        assert!(crate::image::png_size(&spine).is_some(), "missing real spine for {sys} {}", rom.display());
    }
    let (wrong_sys, wrong_rom) = &games[20];
    assert!(!path(&c.data, Face::BoxSide, wrong_sys, wrong_rom).exists(), "wrong match must never save a spine");
    assert!(crate::screenscraper_facts::load(&c.data, wrong_sys, wrong_rom).is_none(), "wrong match must never save facts");

    // Enabling Real labels / Real box backs later reuses the cached index without sending new jeuInfos requests.
    let followup_server = Server::new(|a, _| match a.endpoint.as_str() {
        "ssuserInfos.php" => Say::Json(200, USER.into()),
        "mediaJeu.php" => Say::Png,
        "jeuInfos.php" => panic!("cached SAF games must not re-query jeuInfos: {:?}", a.query),
        other => panic!("unexpected endpoint: {other}"),
    });
    let r2 = run(&followup_server, &clock, &c, &games[..2], &[Face::BoxBack, Face::SupportTexture], &never);
    assert_eq!((r2.asked, r2.found, r2.pictures, r2.ended), (0, 2, 4, Ended::Done));
    for (sys, rom) in &games[..2] {
        assert!(crate::image::png_size(&path(&c.data, Face::BoxBack, sys, rom)).is_some());
        assert!(crate::image::png_size(&path(&c.data, Face::SupportTexture, sys, rom)).is_some());
    }
}

#[test]
fn non_placeholder_corrupt_or_multi_game_archives_and_rar_stay_skipped() {
    let (c, _guard, mirror) = saf_card("saf-archive-guard", &[("gba/Some Game (USA).zip", 4_194_304)]);
    // A real (non-placeholder) corrupt zip and 7z on normal storage, plus a real rar and a placeholder rar.
    let corrupt_zip = c.game("gba", "Corrupt (USA).zip", b"not-a-valid-zip");
    let corrupt_7z = c.game("gba", "Corrupt7z (USA).7z", b"not-a-valid-7z");
    let real_rar = c.game("gba", "Archive (USA).rar", b"Rar!");
    let saf_rar = mirror.join("gba/Archive (USA).rar");
    std::fs::write(&saf_rar, b"").unwrap();
    let games = [corrupt_zip, corrupt_7z, real_rar, ("gba".into(), saf_rar)];

    let server = Server::new(|a, _| panic!("non-placeholder corrupt archives and rar must never send requests: {} {:?}", a.endpoint, a.query));
    let clock = FakeClock::default();
    let r = run(&server, &clock, &c, &games, &[Face::BoxSide], &never);
    assert_eq!((r.asked, r.found, r.pictures, r.no_checksum, r.ended), (0, 0, 0, 4, Ended::Done));
}

#[test]
fn pure_saf_guest_survives_an_initial_miss_and_fetches_remaining_spines() {
    let (c, _guard, mirror) = saf_card(
        "saf-guest-probe",
        &[
            ("gba/000 Unknown Romhack.zip", 4_194_304),
            ("gba/Legend of Zelda, The - The Minish Cap (USA).zip", 16_777_216),
            ("snes/Super Metroid (Japan, USA).zip", 3_145_728),
        ],
    );
    let games = vec![
        ("gba".into(), mirror.join("gba/000 Unknown Romhack.zip")),
        ("gba".into(), mirror.join("gba/Legend of Zelda, The - The Minish Cap (USA).zip")),
        ("snes".into(), mirror.join("snes/Super Metroid (Japan, USA).zip")),
    ];

    let server = Server::new(|a, _| match a.endpoint.as_str() {
        "jeuInfos.php" if a.query["romnom"] == "000 Unknown Romhack.zip" => Say::Status(404),
        "jeuInfos.php" if a.query["romnom"] == "Legend of Zelda, The - The Minish Cap (USA).zip" => {
            Say::Json(200, disc_found(12, "", "The Legend of Zelda: The Minish Cap"))
        }
        "jeuInfos.php" if a.query["romnom"] == "Super Metroid (Japan, USA).zip" => {
            Say::Json(200, disc_found(4, "", "Super Metroid"))
        }
        "mediaJeu.php" => Say::Png,
        other => panic!("unexpected guest request: {other} {:?}", a.query),
    });

    let clock = FakeClock::default();
    let r = guest_run(&server, &clock, &c, &games, &[Face::BoxSide]);
    assert_eq!(r.ended, Ended::Done);
    assert_eq!((r.asked, r.found, r.pictures, r.no_checksum), (3, 2, 2, 0), "a single 404 on game #1 must not lock out a pure-SAF guest: {r:?}");
    assert!(crate::image::png_size(&path(&c.data, Face::BoxSide, "gba", &games[1].1)).is_some());
    assert!(crate::image::png_size(&path(&c.data, Face::BoxSide, "snes", &games[2].1)).is_some());
}

#[test]
fn saf_only_misses_uses_logical_placeholder_size_consistently() {
    let docs: Vec<(String, i64)> = (0..ARCADE_HOLD).map(|i| (format!("gba/Unknown Hack {i:02}.zip"), 1_000_000 + i as i64)).collect();
    let doc_refs: Vec<(&str, i64)> = docs.iter().map(|(p, s)| (p.as_str(), *s)).collect();
    let (c, _guard, mirror) = saf_card("saf-only-misses", &doc_refs);
    let games: Vec<(String, PathBuf)> = docs.iter().map(|(p, _)| ("gba".into(), mirror.join(p))).collect();

    // Seed ARCADE_HOLD recorded misses using each SAF placeholder's logical size.
    let mut index = Index::default();
    for (i, (_, rom)) in games.iter().enumerate() {
        let stem = rom.file_stem().unwrap().to_str().unwrap();
        let id = Identity { crc: 0, size: 1_000_000 + i as u64, alt: None, name: rom.file_name().unwrap().to_str().unwrap().into() };
        index.set(stem, &id, Entry::Missing);
    }
    index.save(&c.data, "gba").unwrap();

    // A new unknown file in the same folder is held back because logical sizes match the recorded misses.
    let extra = mirror.join("gba/Extra Unknown.zip");
    std::fs::write(&extra, b"").unwrap();
    let mut with_extra = games.clone();
    with_extra.push(("gba".into(), extra));
    let quiet = Server::new(|a, _| panic!("held-back SAF folder must not query ScreenScraper: {} {:?}", a.endpoint, a.query));
    let r = run(&quiet, &FakeClock::default(), &c, &with_extra, &[Face::BoxSide], &never);
    assert_eq!((r.asked, r.no_checksum, r.ended), (0, 1, Ended::Done));
}

/// Builds a minimal stored ZIP file containing `(entry_name, bytes)` entries so `Mode::Path` real-ZIP lookup is tested
/// against a real central directory.
fn stored_zip(entries: &[(&str, &[u8])]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut central = Vec::new();
    for (name, data) in entries {
        let offset = out.len() as u32;
        let crc = crc32fast::hash(data);
        let len = data.len() as u32;
        let nb = name.as_bytes();
        // Local file header.
        out.extend_from_slice(b"PK\x03\x04");
        out.extend_from_slice(&20u16.to_le_bytes()); // version
        out.extend_from_slice(&0u16.to_le_bytes()); // flags
        out.extend_from_slice(&0u16.to_le_bytes()); // method: stored
        out.extend_from_slice(&0u32.to_le_bytes()); // time/date
        out.extend_from_slice(&crc.to_le_bytes());
        out.extend_from_slice(&len.to_le_bytes());
        out.extend_from_slice(&len.to_le_bytes());
        out.extend_from_slice(&(nb.len() as u16).to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes()); // extra len
        out.extend_from_slice(nb);
        out.extend_from_slice(data);
        // Central directory header.
        central.extend_from_slice(b"PK\x01\x02");
        central.extend_from_slice(&20u16.to_le_bytes());
        central.extend_from_slice(&20u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u32.to_le_bytes());
        central.extend_from_slice(&crc.to_le_bytes());
        central.extend_from_slice(&len.to_le_bytes());
        central.extend_from_slice(&len.to_le_bytes());
        central.extend_from_slice(&(nb.len() as u16).to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes()); // extra len
        central.extend_from_slice(&0u16.to_le_bytes()); // comment len
        central.extend_from_slice(&0u16.to_le_bytes()); // disk
        central.extend_from_slice(&0u16.to_le_bytes()); // internal attrs
        central.extend_from_slice(&0u32.to_le_bytes()); // external attrs
        central.extend_from_slice(&offset.to_le_bytes());
        central.extend_from_slice(nb);
    }
    let cd_offset = out.len() as u32;
    let cd_size = central.len() as u32;
    out.extend_from_slice(&central);
    // End of central directory record.
    out.extend_from_slice(b"PK\x05\x06");
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&(entries.len() as u16).to_le_bytes());
    out.extend_from_slice(&(entries.len() as u16).to_le_bytes());
    out.extend_from_slice(&cd_size.to_le_bytes());
    out.extend_from_slice(&cd_offset.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out
}

#[test]
fn mode_path_real_zip_cartridges_fetch_spines_and_skip_multi_game_zips() {
    let c = card("mode-path-zips");
    let snes_dir = c.roms.join("snes");
    let nds_dir = c.roms.join("nds");
    std::fs::create_dir_all(&snes_dir).unwrap();
    std::fs::create_dir_all(&nds_dir).unwrap();

    let yoshi_rom = b"SNES_YOSHIS_COOKIE_ROM_DATA_0123456789";
    let yoshi_zip = snes_dir.join("Yoshi's Cookie (USA).zip");
    // Includes a non-clutter helper file (.md) beside the .sfc ROM: system archive_extensions picks the single .sfc cleanly.
    std::fs::write(&yoshi_zip, stored_zip(&[
        ("Yoshi's Cookie (USA).sfc", yoshi_rom),
        ("readme.txt", b"readme"),
        ("notes.md", b"release notes"),
    ])).unwrap();

    let rune_rom = b"NDS_RUNE_FACTORY_ROM_DATA_ABCDEFGHIJ";
    let rune_zip = nds_dir.join("Rune Factory - A Fantasy Harvest Moon (USA).zip");
    std::fs::write(&rune_zip, stored_zip(&[
        ("Rune Factory - A Fantasy Harvest Moon (USA).nds", rune_rom),
    ])).unwrap();

    let multi_zip = snes_dir.join("Two Games (USA).zip");
    std::fs::write(&multi_zip, stored_zip(&[
        ("Game A.sfc", b"AAA"),
        ("Game B.sfc", b"BBB"),
    ])).unwrap();

    let games = vec![
        ("snes".into(), yoshi_zip.clone()),
        ("nds".into(), rune_zip.clone()),
        ("snes".into(), multi_zip.clone()),
    ];

    let yoshi_crc = format!("{:08X}", crc32fast::hash(yoshi_rom));
    let rune_crc = format!("{:08X}", crc32fast::hash(rune_rom));
    let server = Server::new(move |a, _| match a.endpoint.as_str() {
        "ssuserInfos.php" => Say::Json(200, USER.into()),
        "jeuInfos.php" => {
            let mut body: Value = serde_json::from_str(FOUND).unwrap();
            body["response"]["jeu"]["systeme"]["id"] = Value::String(a.query["systemeid"].clone());
            Say::Json(200, body.to_string())
        }
        "mediaJeu.php" => Say::Png,
        other => panic!("unexpected endpoint: {other}"),
    });

    let clock = FakeClock::default();
    let r = run(&server, &clock, &c, &games, &[Face::BoxSide], &never);
    assert_eq!((r.asked, r.found, r.pictures, r.no_checksum, r.ended), (2, 2, 2, 1, Ended::Done), "{r:?}");

    let lookups: Vec<_> = server.asked().into_iter().filter(|a| a.endpoint == "jeuInfos.php").collect();
    assert_eq!(lookups.len(), 2);
    assert_eq!(lookups[0].query["systemeid"], "4");
    assert_eq!(lookups[0].query["romtype"], "rom");
    assert_eq!(lookups[0].query["crc"], yoshi_crc);
    assert_eq!(lookups[0].query["romtaille"], yoshi_rom.len().to_string());
    assert_eq!(lookups[0].query["romnom"], "Yoshi's Cookie (USA).zip");
    assert_eq!(lookups[1].query["systemeid"], "15");
    assert_eq!(lookups[1].query["romtype"], "rom");
    assert_eq!(lookups[1].query["crc"], rune_crc);
    assert_eq!(lookups[1].query["romtaille"], rune_rom.len().to_string());
    assert_eq!(lookups[1].query["romnom"], "Rune Factory - A Fantasy Harvest Moon (USA).zip");

    assert!(crate::image::png_size(&path(&c.data, Face::BoxSide, "snes", &yoshi_zip)).is_some());
    assert!(crate::image::png_size(&path(&c.data, Face::BoxSide, "nds", &rune_zip)).is_some());
    assert!(!path(&c.data, Face::BoxSide, "snes", &multi_zip).exists(), "multi-game zip stays skipped");
}

// ---- sets of discs: pictures listed by number (`support`) -----------------------------------------------------------

const SET_SERIAL_CNF: &str = "BOOT = cdrom:\\SLUS_005.94;1\r\n";

/// A picture as `jeuInfos` lists it for one disc of a set: the number in `support` and at the end of its address.
fn numbered(kind: &str, region: &str, n: u32) -> Value {
    serde_json::json!({
        "type": kind, "parent": "jeu", "region": region, "support": n.to_string(), "format": "png",
        "url": format!("https://neoclone.screenscraper.fr/api2/mediaJeu.php?devid=x&systemeid=57&jeuid=19260&media={kind}({region})[{n}]"),
    })
}

/// A `jeuInfos` answer for a game on two discs, each with its photo and its label scan.
fn two_discs(system: u32, name: &str) -> String {
    let mut body: Value = serde_json::from_str(&disc_found(system, "", name)).unwrap();
    let jeu = &mut body["response"]["jeu"];
    jeu["rom"]["romregions"] = "us".into();
    let mut medias = vec![serde_json::json!({ "type": "box-2D-side", "parent": "jeu", "region": "us", "support": "", "format": "png" })];
    for kind in ["support-2D", "support-texture"] {
        medias.extend([numbered(kind, "us", 2), numbered(kind, "us", 1)]);
    }
    jeu["medias"] = Value::Array(medias);
    body.to_string()
}

/// A round print of one colour as a palette PNG, clear around it.
fn print_png(rgb: [u8; 3]) -> Vec<u8> {
    let px: Vec<u8> = (0..64i32).flat_map(|y| (0..64i32).map(move |x| u8::from((x - 32).pow(2) + (y - 32).pow(2) <= 31 * 31))).collect();
    let mut out = Vec::new();
    let mut enc = png::Encoder::new(&mut out, 64, 64);
    enc.set_color(png::ColorType::Indexed);
    enc.set_depth(png::BitDepth::Eight);
    enc.set_palette([[0; 3], rgb].concat());
    enc.set_trns(vec![0, 255]);
    enc.write_header().unwrap().write_image_data(&px).unwrap();
    out
}

const DISC_1: [u8; 3] = [208, 32, 32];
const DISC_2: [u8; 3] = [32, 32, 208];

/// `body` as the answer to a question by a game's id: that game, and nothing of a ROM. Any other question's as it is.
fn by_id(body: String, a: &Asked) -> String {
    let Some(id) = a.query.get("gameid") else { return body };
    let mut body: Value = serde_json::from_str(&body).unwrap();
    let jeu = body["response"]["jeu"].as_object_mut().unwrap();
    jeu.insert("id".into(), id.as_str().into());
    jeu.remove("rom");
    body.to_string()
}

/// ScreenScraper for a game on two discs: disc 1's print is red, disc 2's blue, and a disc's picture asked for without
/// its number is `NOMEDIA`.
fn two_disc_server(system: u32, name: &'static str) -> Server {
    Server::new(move |a, _| match a.endpoint.as_str() {
        "ssuserInfos.php" => Say::Json(200, USER.into()),
        "jeuInfos.php" => Say::Json(200, by_id(two_discs(system, name), a)),
        _ => match a.query["media"].as_str() {
            "support-2D(us)[1]" | "support-texture(us)[1]" => Say::Bytes(print_png(DISC_1)),
            "support-2D(us)[2]" | "support-texture(us)[2]" => Say::Bytes(print_png(DISC_2)),
            m if m.starts_with("support") => Say::Text("NOMEDIA"),
            _ => Say::Png,
        },
    })
}

/// The colour in the middle of the upper half of the print the shelf's disc gets, as `(red, blue)`.
fn printed(c: &Card, game: &(String, PathBuf)) -> Option<(u32, u32)> {
    let target = crate::real_label::Target::of(&game.0, game.1.file_name()?.to_str()?)?;
    let print = crate::real_label::make_best(&c.data, &game.0, &game.1, target)?;
    let p = print.px[(print.h / 4 * print.w + print.w / 2) as usize];
    Some((p >> 16 & 0xff, p & 0xff))
}

const LABELS: [Face; 2] = [Face::SupportTexture, Face::Support];

fn is_disc_1(p: Option<(u32, u32)>) -> bool {
    p.is_some_and(|(r, b)| r > 180 && b < 60)
}

fn is_disc_2(p: Option<(u32, u32)>) -> bool {
    p.is_some_and(|(r, b)| b > 180 && r < 60)
}

/// Every way a set lies on the card, on every disc system, gets a printed disc: its own where the file is one disc, the
/// first one's for a playlist, a single file of the whole set and a file that doesn't say.
#[test]
fn every_game_on_several_discs_gets_its_own_discs_print() {
    let systems = [
        "psx", "ps2", "psp", "saturn", "segacd", "dreamcast", "gamecube", "wii", "3do", "pcenginecd", "neogeocd", "amigacd32", "cdi", "xbox",
    ];
    for system in systems {
        let id = system_id(system).unwrap();
        let files = [
            ("Two Discs (USA).m3u", true),
            ("Two Discs (USA) (Disc 1).chd", true),
            ("Two Discs (USA) (Disc 2).chd", false),
            ("Two Discs (USA) (Disc 2).iso", false),
            ("Two Discs [CD2].bin", false),
            ("Two Discs (USA).pbp", true),
        ];
        for (file, first) in files {
            let c = card(&format!("set-{system}"));
            let game = disc(&c, system, file, if file.ends_with(".m3u") { b"Two Discs (USA) (Disc 1).chd\nTwo Discs (USA) (Disc 2).chd\n" } else { &[0; 4096] });
            let server = two_disc_server(id, "Two Discs");
            let r = run(&server, &FakeClock::default(), &c, std::slice::from_ref(&game), &LABELS, &never);
            assert_eq!((r.found, r.pictures, r.ended), (1, 1, Ended::Done), "{system} {file}: {r:?} {:?}", server.media());
            let print = printed(&c, &game);
            assert!(if first { is_disc_1(print) } else { is_disc_2(print) }, "{system} {file}: {print:?} from {:?}", server.media());
        }
    }
}

/// The number survives a stopped run: the pictures fetched later from the index are asked for by it too.
#[test]
fn a_discs_number_is_kept_in_the_index() {
    let c = card("set-index");
    let game = disc(&c, "psx", "Two Discs (USA) (Disc 2).bin", &crate::disc_serial::test_image(SET_SERIAL_CNF, 2352));
    let first = two_disc_server(57, "Two Discs");
    run(&first, &FakeClock::default(), &c, std::slice::from_ref(&game), &[Face::BoxSide], &never);
    let later = two_disc_server(57, "Two Discs");
    let r = run(&later, &FakeClock::default(), &c, std::slice::from_ref(&game), &LABELS, &never);
    assert_eq!((r.asked, r.pictures), (0, 1), "{:?}", later.endpoints());
    assert!(is_disc_2(printed(&c, &game)), "{:?}", later.media());
}

/// Another game looked up earlier today: the day's limits are known, so a game in the index is not asked for again just
/// to learn them.
fn limits_known(c: &Card) {
    let other = c.game("gba", "Test Quest (Europe).gba", &[7; 64]);
    run(&Server::usual(), &FakeClock::default(), c, std::slice::from_ref(&other), &[Face::BoxSide], &never);
}

/// How an older version left a two-disc game: found, its disc pictures struck off after `NOMEDIA`, everything else there.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Left {
    /// 1.0.1's line.
    V101,
    /// 1.0.0's: a playlist under its disc's own serial and size.
    V100,
}

/// ScreenScraper's id of the game on the old lines.
const OLD_GAME: u64 = 19260;

/// The game `file` with the line an older version wrote, and the manual that version kept.
fn left_behind(c: &Card, file: &str, left: Left) -> (String, PathBuf) {
    let image = crate::disc_serial::test_image(SET_SERIAL_CNF, 2352);
    let playlist = file.ends_with(".m3u");
    if playlist {
        disc(c, "psx", "Two Discs (USA) (Disc 1).bin", &image);
    }
    let game = disc(c, "psx", file, if playlist { b"Two Discs (USA) (Disc 1).bin\n" } else { &image });
    let serial = crc32fast::hash(b"SLUS00594");
    let crc = if playlist && left == Left::V101 { serial ^ 0x4D33_5531 } else { serial };
    let stem = game.1.file_stem().unwrap().to_str().unwrap();
    let line = format!("{stem}\t{crc:08X}\t{}\t{OLD_GAME}@57 us box-2D(us).png,box-2D-side(us).png,box-2D-back(us).png,manuel(us).pdf,maps(us).jpg\tTest Series\t2\n", image.len());
    std::fs::create_dir_all(c.data.join(DIR)).unwrap();
    std::fs::write(index_file(&c.data, "psx"), line).unwrap();
    let pdf = crate::manual_pdf::tests::scans(&[(20, 20, [9, 9, 9]), (20, 20, [9, 9, 9])]);
    manual::save_pages(&pdf, &manual::dir_of(&c.data, "psx", &game.1, "us")).unwrap();
    crate::screenscraper_facts::save(&c.data, "psx", &game.1, &crate::screenscraper_facts::Facts { players: "1-2".into(), ..Default::default() });
    game
}

/// Everything the older version knew is still there, read from the card again: the manual opens without a network, the
/// series, the facts, and every picture that can still be fetched.
fn nothing_lost(c: &Card, game: &(String, PathBuf), label: &str) {
    let quiet = Server::new(|a, _| panic!("{} without a network", a.endpoint));
    for lang in ["en", "de"] {
        let opened = manual::open(&quiet, &c.data, "psx", &game.1, lang, false, &never, &|_| {});
        assert!(matches!(&opened, manual::Opened::Pages(p) if p.len() == 2), "{label}: the manual, {lang}: {opened:?}");
    }
    let stem = game.1.file_stem().unwrap().to_str().unwrap();
    assert_eq!(series_of(&c.data, "psx").get(stem), Some(&(vec!["Test Series".to_string()], Some(2))), "{label}");
    assert_eq!(crate::screenscraper_facts::load(&c.data, "psx", &game.1).unwrap().players, "1-2", "{label}");
    assert_eq!(manual::map_available(&c.data, "psx", &game.1, "en").map(|(_, id, m)| (id, m.asked_as())), Some((OLD_GAME, "maps(us)".into())), "{label}");
    let Some((_, _, Entry::Found { game: id, medias, .. })) = Index::load(&c.data, "psx").files.get(stem).cloned() else { panic!("{label}: the game is gone") };
    assert_eq!(id, OLD_GAME, "{label}");
    for kind in ["box-2D", "box-2D-side", "box-2D-back"] {
        assert!(medias.iter().any(|m| m.kind == kind && m.region == "us"), "{label}: {kind} of {medias:?}");
    }
}

fn lookups(server: &Server) -> Vec<Asked> {
    server.asked().into_iter().filter(|a| a.endpoint == "jeuInfos.php").collect()
}

/// A clock `days` after now.
fn days_on(days: u64) -> FakeClock {
    let clock = FakeClock::default();
    clock.unix.store(now_unix() + days * 86_400, std::sync::atomic::Ordering::SeqCst);
    clock
}

const LEFT: [(&str, Left); 5] = [
    ("Two Discs (USA).m3u", Left::V101),
    ("Two Discs (USA).m3u", Left::V100),
    ("Two Discs (USA) (Disc 2).bin", Left::V101),
    ("Two Discs (USA) (Disc 1).bin", Left::V100),
    ("Two Discs (USA).bin", Left::V101),
];

/// A set an older version left without its print gets it with one question by the id it knows, for a playlist and a single
/// disc, from 1.0.0 and 1.0.1. The answer lists only the discs' pictures and a spine: nothing else is lost by it.
#[test]
fn a_set_an_older_version_left_without_its_print_gets_it_on_the_next_run() {
    for (file, left) in LEFT {
        let label = format!("{file} {left:?}");
        let c = card("set-old-line");
        let game = left_behind(&c, file, left);
        nothing_lost(&c, &game, &format!("{label}, before"));
        limits_known(&c);
        let server = two_disc_server(57, "Two Discs");
        let r = run(&server, &FakeClock::default(), &c, std::slice::from_ref(&game), &LABELS, &never);
        assert_eq!((r.asked, r.pictures, r.ended), (1, 1, Ended::Done), "{label}: {r:?} {:?}", server.endpoints());
        let asked = lookups(&server);
        assert_eq!(asked.len(), 1, "{label}: {asked:?}");
        assert_eq!((asked[0].query["gameid"].as_str(), asked[0].query["systemeid"].as_str()), ("19260", "57"), "{label}");
        assert!(["serialnum", "romnom", "crc"].iter().all(|k| !asked[0].query.contains_key(*k)), "{label}: no search");
        let print = printed(&c, &game);
        assert!(if file.contains("(Disc 2)") { is_disc_2(print) } else { is_disc_1(print) }, "{label}: {print:?}");
        nothing_lost(&c, &game, &label);
        // A game whose print is there costs nothing.
        let again = Server::new(|a, _| panic!("{} asked again", a.endpoint));
        assert_eq!(run(&again, &days_on(1), &c, std::slice::from_ref(&game), &LABELS, &never).ended, Ended::Done);
    }
}

/// Whatever comes back, an old line costs one look-up for good: every start is a new client, every run another day. The
/// line goes on bringing the game's other pictures, and nothing it knew is lost.
#[test]
fn an_old_line_costs_one_look_up_whatever_the_answer() {
    fn without_discs(a: &Asked, id: Option<&str>) -> Say {
        let mut body: Value = serde_json::from_str(&by_id(two_discs(57, "Two Discs"), a)).unwrap();
        body["response"]["jeu"]["medias"] = serde_json::json!([{ "type": "wheel", "parent": "jeu", "region": "us", "format": "png" }]);
        if let Some(id) = id {
            body["response"]["jeu"]["id"] = id.into();
        }
        Say::Json(200, body.to_string())
    }
    type Reply = Box<dyn Fn(&Asked) -> Say + Send + Sync>;
    let answers: [(&str, fn() -> Reply); 11] = [
        ("no disc picture", || Box::new(move |a| without_discs(a, None))),
        ("another game", || Box::new(move |a| without_discs(a, Some("7")))),
        ("404", || Box::new(|_| Say::Status(404))),
        ("400", || Box::new(|_| Say::Status(400))),
        ("a page", || Box::new(|_| Say::Json(200, "<html>busy</html>".into()))),
        ("an empty answer", || Box::new(|_| Say::Json(200, "{}".into()))),
        ("500", || Box::new(|_| Say::Status(500))),
        ("silence", || Box::new(|_| Say::Silent)),
        ("429", || Box::new(|_| Say::Status(429))),
        ("430", || Box::new(|_| Say::Status(430))),
        ("401", || Box::new(|_| Say::Status(401))),
    ];
    for (answer, reply) in answers {
        for (file, left) in LEFT {
            let label = format!("{answer}, {file} {left:?}");
            let c = card("set-once");
            let game = left_behind(&c, file, left);
            limits_known(&c);
            let mut sent = Vec::new();
            for day in 0..4 {
                let reply = reply();
                let server = Server::new(move |a, _| match a.endpoint.as_str() {
                    "ssuserInfos.php" => Say::Json(200, USER.into()),
                    "jeuInfos.php" => reply(a),
                    _ => Say::Png,
                });
                // The same day twice, then the next ones.
                run(&server, &days_on(day / 2), &c, std::slice::from_ref(&game), &[Face::BoxBack, Face::SupportTexture, Face::Support], &never);
                sent.push(lookups(&server).len());
                nothing_lost(&c, &game, &label);
                if day == 3 {
                    assert!(server.endpoints().is_empty(), "{label}: nothing is left to ask: {:?}", server.endpoints());
                }
            }
            assert_eq!(sent, [1, 0, 0, 0], "{label}");
            assert!(path(&c.data, Face::BoxBack, "psx", &game.1).exists(), "{label}: its back came");
        }
    }
}

/// A picture a line lists without its number is asked for once after a failed look-up (a game on one disc has it so) and
/// struck off when there is none.
#[test]
fn a_print_listed_without_a_number_still_comes_when_the_look_up_failed() {
    for (label, picture) in [("one disc", true), ("a set", false)] {
        let c = card("set-plain");
        let game = left_behind(&c, "Two Discs (USA).bin", Left::V101);
        let file = index_file(&c.data, "psx");
        let text = std::fs::read_to_string(&file).unwrap().replace("manuel(us)", "support-2D(us).png,manuel(us)");
        std::fs::write(&file, text).unwrap();
        limits_known(&c);
        let mut media = Vec::new();
        for _ in 0..2 {
            let server = Server::new(move |a, _| match a.endpoint.as_str() {
                "ssuserInfos.php" => Say::Json(200, USER.into()),
                "jeuInfos.php" => Say::Status(400),
                _ if picture => Say::Bytes(print_png(DISC_1)),
                _ => Say::Text("NOMEDIA"),
            });
            run(&server, &FakeClock::default(), &c, std::slice::from_ref(&game), &LABELS, &never);
            media.push(server.media());
        }
        assert_eq!(media, [vec!["support-2D(us)".to_string()], vec![]], "{label}");
        assert_eq!(is_disc_1(printed(&c, &game)), picture, "{label}");
    }
}

/// A picture an old line lists without its number gives way to the numbered ones the answer brings: under its plain name it
/// would be asked for in vain. One of another region that is no disc's own stays.
#[test]
fn a_picture_noted_without_its_number_gives_way_to_the_numbered_ones() {
    let c = card("set-plain-old");
    let game = left_behind(&c, "Two Discs (USA) (Disc 1).bin", Left::V101);
    let file = index_file(&c.data, "psx");
    let text = std::fs::read_to_string(&file).unwrap().replace("manuel(us)", "support-2D(us).png,support-2D(wor).png,manuel(de).pdf,manuel(us)");
    std::fs::write(&file, text).unwrap();
    limits_known(&c);
    let mut body: Value = serde_json::from_str(&two_discs(57, "Two Discs")).unwrap();
    body["response"]["jeu"]["medias"].as_array_mut().unwrap().push(numbered("manuel", "us", 1));
    let pictures = two_disc_server(57, "Two Discs");
    let server = Server::new(move |a, n| if a.endpoint == "jeuInfos.php" { Say::Json(200, by_id(body.to_string(), a)) } else { (pictures.answer)(a, n) });
    run(&server, &FakeClock::default(), &c, std::slice::from_ref(&game), &LABELS, &never);
    assert_eq!(server.media(), ["support-2D(us)[1]"]);
    let manual = |lang: &str| manual::available(&c.data, "psx", &game.1, lang).unwrap().2.asked_as();
    assert_eq!([manual("en"), manual("de")], ["manuel(us)[1]", "manuel(de)"]);
    nothing_lost(&c, &game, "plain gives way");
}

/// While nothing goes to ScreenScraper the one look-up isn't used up: the day is over, this handheld's own count says so,
/// half of the day's misses are spent, or there is no network. It goes when it can.
#[test]
fn an_old_lines_look_up_waits_while_nothing_may_go() {
    let over = |f: fn(&mut Ledger)| move |c: &Card| assert!(note(&c.data, Some(&player()), now_unix(), f));
    let day = |f: Box<dyn Fn(&Card)>| f;
    let holds: [(&str, Box<dyn Fn(&Card)>); 5] = [
        ("430 before", day(Box::new(over(|l| l.over = Some(Refusal::QuotaToday))))),
        ("431 before", day(Box::new(over(|l| l.over = Some(Refusal::UnknownToday))))),
        ("own count", day(Box::new(over(|l| l.requests = l.per_day)))),
        ("half the misses", day(Box::new(over(|l| l.ko = l.ko_per_day / 2)))),
        ("no network", day(Box::new(|_| {}))),
    ];
    for (hold, set) in holds {
        for (file, left) in LEFT {
            let label = format!("{hold}, {file} {left:?}");
            let c = card("set-held");
            let game = left_behind(&c, file, left);
            limits_known(&c);
            let line = std::fs::read_to_string(index_file(&c.data, "psx")).unwrap();
            set(&c);
            let mut server = two_disc_server(57, "Two Discs");
            server.offline = hold == "no network";
            for _ in 0..2 {
                run(&server, &FakeClock::default(), &c, std::slice::from_ref(&game), &LABELS, &never);
            }
            assert!(lookups(&server).is_empty(), "{label}");
            assert_eq!(std::fs::read_to_string(index_file(&c.data, "psx")).unwrap(), line, "{label}: nothing is noted");
            nothing_lost(&c, &game, &label);
            let next = two_disc_server(57, "Two Discs");
            run(&next, &days_on(1), &c, std::slice::from_ref(&game), &LABELS, &never);
            assert_eq!(lookups(&next).len(), 1, "{label}: the next day");
            assert!(printed(&c, &game).is_some(), "{label}");
        }
    }
}

/// Stopped anywhere (a game starts): either the look-up went and is noted, or neither; the print comes with the next run and
/// one look-up in all.
#[test]
fn a_stop_never_uses_up_a_look_up_that_didnt_go() {
    let (mut before, mut after) = (0, 0);
    for at in 0..60 {
        let c = card("set-stopped");
        let game = left_behind(&c, "Two Discs (USA) (Disc 2).bin", Left::V101);
        limits_known(&c);
        let line = std::fs::read_to_string(index_file(&c.data, "psx")).unwrap();
        let calls = std::sync::atomic::AtomicUsize::new(0);
        let stop = || calls.fetch_add(1, std::sync::atomic::Ordering::Relaxed) >= at;
        let server = two_disc_server(57, "Two Discs");
        let games = std::slice::from_ref(&game);
        run(&server, &FakeClock::default(), &c, games, &LABELS, &stop);
        let went = lookups(&server).len();
        assert_eq!(std::fs::read_to_string(index_file(&c.data, "psx")).unwrap() != line, went == 1, "stopped at {at}");
        if went == 1 { after += 1 } else { before += 1 }
        let next = two_disc_server(57, "Two Discs");
        run(&next, &FakeClock::default(), &c, games, &LABELS, &never);
        assert_eq!(went + lookups(&next).len(), 1, "stopped at {at}");
        assert!(is_disc_2(printed(&c, &game)), "stopped at {at}");
    }
    assert!(before > 3 && after > 3, "stopped before it went {before} times, after it {after} times");
}

/// The spines come first, on a handheld whose day's limit no answer has said yet. An account's own numbers say it and the
/// known game is not asked for at all; a guest's question goes by the game's id, and a miss takes nothing away.
#[test]
fn a_known_game_survives_the_spines_pass_while_the_days_limit_is_unknown() {
    for (file, left) in LEFT {
        for (guest, answer) in [(false, 404), (true, 404), (true, 400), (true, 200)] {
            let label = format!("{file} {left:?} guest {guest} {answer}");
            let c = card("set-spines-first");
            let game = left_behind(&c, file, left);
            let server = Server::new(move |a, _| match a.endpoint.as_str() {
                "ssuserInfos.php" => Say::Json(200, USER.into()),
                "jeuInfos.php" if answer == 200 => Say::Json(200, "<html>".into()),
                "jeuInfos.php" => Say::Status(answer),
                _ => Say::Png,
            });
            let games = std::slice::from_ref(&game);
            if guest {
                guest_run(&server, &FakeClock::default(), &c, games, &[Face::BoxSide]);
            } else {
                run(&server, &FakeClock::default(), &c, games, &[Face::BoxSide], &never);
                assert_eq!(server.media(), ["box-2D-side(us)"], "{label}: the spine comes at once");
            }
            let asked = lookups(&server);
            assert_eq!(asked.len(), usize::from(guest), "{label}: {asked:?}");
            assert!(asked.iter().all(|a| a.query["gameid"] == "19260"), "{label}: {asked:?}");
            nothing_lost(&c, &game, &label);
        }
    }
}

/// A guest whose day's limit no answer has said: an old line costs one question by its id in all, over the spines' and the
/// labels' pass, a new start and the next days, whatever came back. It doesn't hold the games behind it back, and once
/// another game's answer says the limit its pictures come without a question of their own.
#[test]
fn a_guests_old_line_costs_one_look_up_while_the_days_limit_stays_unknown() {
    let set_without_limits = |a: &Asked| {
        let mut body: Value = serde_json::from_str(&by_id(two_discs(57, "Two Discs"), a)).unwrap();
        body["response"].as_object_mut().unwrap().remove("ssuser");
        Say::Json(200, body.to_string())
    };
    type Reply = fn(&Asked) -> Say;
    let answers: [(&str, Reply); 6] = [
        ("404", |_| Say::Status(404)),
        ("400", |_| Say::Status(400)),
        ("429", |_| Say::Status(429)),
        ("a page", |_| Say::Json(200, "<html>busy</html>".into())),
        ("silence", |_| Say::Silent),
        ("the set, no limits", set_without_limits),
    ];
    let passes: [&[Face]; 2] = [&[Face::BoxSide], &LABELS];
    for (answer, reply) in answers {
        for (file, left) in LEFT {
            let label = format!("{answer}, {file} {left:?}");
            let c = card("set-guest-once");
            let game = left_behind(&c, file, left);
            let games = std::slice::from_ref(&game);
            let mut sent = Vec::new();
            // The first start, a second one the same day, and one on each of the next two days.
            for day in [0, 0, 1, 2] {
                let server = Server::new(move |a, _| if a.endpoint == "jeuInfos.php" { reply(a) } else { panic!("{} on a guess at the limit", a.endpoint) });
                let clock = days_on(day);
                let mut client = Client::new(&server, &clock, BASE, test_dev(), None).unwrap();
                for want in passes {
                    let before = lookups(&server).len();
                    run_until(&mut client, &c.data, games, want, &|_| {}, &never);
                    sent.push(lookups(&server).len() - before);
                }
                assert!(!client.limit_known(), "{label}");
                assert!(lookups(&server).iter().all(|a| a.query["gameid"] == "19260"), "{label}");
                nothing_lost(&c, &game, &label);
            }
            assert_eq!(sent, [1, 0, 0, 0, 0, 0, 0, 0], "{label}");

            // A new game behind it is still asked for, and its answer says the limit.
            let both = [game.clone(), c.game("gba", "Test Quest (Europe).gba", &[7; 64])];
            let server = Server::usual();
            for want in passes {
                guest_run(&server, &days_on(2), &c, &both, want);
            }
            guest_run(&server, &days_on(2), &c, &both, passes[0]);
            assert!(lookups(&server).iter().all(|a| !a.query.contains_key("gameid")), "{label}: {:?}", lookups(&server));
            assert_eq!(lookups(&server).len(), 1, "{label}: only the new game");
            assert!(path(&c.data, Face::BoxSide, "psx", &game.1).exists(), "{label}: its spine came");
            assert_eq!(existing(&c.data, Face::Support, "psx", &game.1).is_some(), answer == "the set, no limits", "{label}: its print");
        }
    }
}

/// Without a network a guest's old line keeps its one question, also while the limit is unknown.
#[test]
fn a_guests_one_look_up_waits_for_the_network() {
    let c = card("set-guest-offline");
    let game = left_behind(&c, "Two Discs (USA).m3u", Left::V100);
    let games = std::slice::from_ref(&game);
    let mut server = two_disc_server(57, "Two Discs");
    server.offline = true;
    for want in [&[Face::BoxSide][..], &LABELS] {
        guest_run(&server, &FakeClock::default(), &c, games, want);
    }
    assert!(server.endpoints().is_empty(), "{:?}", server.endpoints());
    server.offline = false;
    guest_run(&server, &FakeClock::default(), &c, games, &LABELS);
    guest_run(&server, &FakeClock::default(), &c, games, &LABELS);
    assert_eq!(lookups(&server).len(), 1);
    assert!(is_disc_1(printed(&c, &game)));
}

/// The day's file counts what went and nothing else: a stop between a booking and its request takes the booking back, for a
/// new game, a known one's question and a picture, and so does a card that refuses the note of a one-time question.
#[test]
fn a_request_that_didnt_go_is_not_counted() {
    for case in ["new game", "one look-up", "pictures"] {
        let mut stopped_before_it_went = 0;
        for at in 0..40 {
            let c = card("unbooked");
            let game = match case {
                "new game" => c.game("gba", "A (USA).gba", &[1; 32]),
                "one look-up" => left_behind(&c, "Two Discs (USA).m3u", Left::V100),
                _ => known_game(&c, 0, now_unix()),
            };
            let server = Server::new(|a, _| if a.endpoint == "jeuInfos.php" { Say::Status(404) } else { Say::Png });
            let calls = std::sync::atomic::AtomicUsize::new(0);
            let stop = || calls.fetch_add(1, std::sync::atomic::Ordering::Relaxed) >= at;
            let clock = FakeClock::default();
            let mut client = Client::new(&server, &clock, BASE, test_dev(), None).unwrap();
            run_until(&mut client, &c.data, std::slice::from_ref(&game), &[Face::BoxSide, Face::BoxBack], &|_| {}, &stop);
            let went = server.asked().len() as u32;
            let day = Ledger::load(&c.data, "guest", now_unix()).unwrap();
            assert_eq!(day.requests, went, "{case}, stopped at {at}");
            assert_eq!(day.probes, if case == "pictures" { 0 } else { went }, "{case}, stopped at {at}");
            assert_eq!(day.games, if case == "new game" { went } else { 0 }, "{case}, stopped at {at}");
            assert_eq!(client.ledger, day, "{case}, stopped at {at}: the client counts the same");
            stopped_before_it_went += usize::from(went == 0);
        }
        assert!((3..40).contains(&stopped_before_it_went), "{case}: {stopped_before_it_went}");
    }

    let c = card("unnoted");
    let server = Server::new(|a, _| panic!("{} without its note", a.endpoint));
    let clock = FakeClock::default();
    let mut client = Client::new(&server, &clock, BASE, test_dev(), None).unwrap();
    client.keep_day(&c.data);
    assert_eq!(client.game_by_id(57, OLD_GAME, Some(&mut || false), &never), Ok(Some(Reply::Held)));
    assert_eq!(Ledger::load(&c.data, "guest", now_unix()).unwrap().requests, 0);
}

/// An answer by the id in English, for the USA and with one series adds to a German game's facts and its two series; the
/// other languages and regions stay, read from the card again.
#[test]
fn an_answer_in_one_language_and_region_adds_to_what_was_known() {
    let pairs = |list: &[(&str, &str)]| -> Vec<(String, String)> { list.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect() };
    for (family, series) in [("Side Series", vec!["Test Series", "Side Series"]), ("New Series", vec!["Test Series", "Side Series", "New Series"])] {
        let c = card("set-partial");
        let game = left_behind(&c, "Two Discs (USA).m3u", Left::V100);
        let file = index_file(&c.data, "psx");
        let text = std::fs::read_to_string(&file).unwrap().replace("Test Series", "Test Series;Side Series");
        std::fs::write(&file, text).unwrap();
        crate::screenscraper_facts::save(&c.data, "psx", &game.1, &crate::screenscraper_facts::Facts {
            synopsis: pairs(&[("de", "Ein Spiel."), ("en", "An old text.")]),
            genre: pairs(&[("de", "Rollenspiel")]),
            released: vec![("eu".into(), 1999), ("us".into(), 1990)],
            ..Default::default()
        });
        limits_known(&c);
        let mut body: Value = serde_json::from_str(&two_discs(57, "Two Discs")).unwrap();
        let jeu = body["response"]["jeu"].as_object_mut().unwrap();
        jeu.insert("synopsis".into(), serde_json::json!([{ "langue": "en", "text": "A new text." }]));
        jeu.insert("genres".into(), serde_json::json!([{ "principale": "1", "noms": [{ "langue": "en", "text": "Role playing" }] }]));
        jeu.insert("dates".into(), serde_json::json!([{ "region": "us", "text": "1998-10-21" }]));
        jeu.insert("familles".into(), serde_json::json!([{ "principale": "1", "noms": [{ "langue": "en", "text": family }] }]));
        let pictures = two_disc_server(57, "Two Discs");
        let server = Server::new(move |a, n| if a.endpoint == "jeuInfos.php" { Say::Json(200, by_id(body.to_string(), a)) } else { (pictures.answer)(a, n) });
        run(&server, &FakeClock::default(), &c, std::slice::from_ref(&game), &LABELS, &never);
        assert_eq!(lookups(&server).len(), 1);
        let f = crate::screenscraper_facts::load(&c.data, "psx", &game.1).unwrap();
        assert_eq!((f.text_in("de"), f.text_in("en")), (Some("Ein Spiel."), Some("A new text.")));
        assert_eq!((f.genre_in("de"), f.genre_in("en")), (Some("Rollenspiel"), Some("Role playing")));
        assert_eq!((f.year_for("Two Discs (Europe)"), f.year_for("Two Discs (USA)")), (Some(1999), Some(1998)));
        assert_eq!((f.synopsis.len(), f.genre.len(), f.released.len()), (2, 2, 2), "nothing twice: {f:?}");
        assert_eq!(series_of(&c.data, "psx")["Two Discs (USA)"], (series.iter().map(|s| s.to_string()).collect(), Some(2)));
    }
}

/// A game starts, or an update takes the card, while the answer to an id is on its way: the job may not read the card any
/// more, so the facts that are there stay as they are, read from the card again, and the question is not sent twice.
/// Either has let go again at once, which stops the job for good all the same: a pause held longer would stop the runs of
/// the tests beside this one too.
#[test]
fn an_answer_that_comes_after_the_card_was_taken_leaves_the_facts_alone() {
    use crate::background_io::{cancelled, job, pause_for_update, set_game_on};
    let _lock = crate::covers::READER_TEST.lock().unwrap_or_else(|e| e.into_inner());
    type Take = fn();
    let takes: [(&str, Take); 2] = [
        ("a game", || {
            set_game_on(true);
            set_game_on(false);
        }),
        ("an update", || drop(pause_for_update())),
    ];
    for (label, take) in takes {
        let c = card("set-card-taken");
        let game = left_behind(&c, "Two Discs (USA).m3u", Left::V100);
        let known = crate::screenscraper_facts::Facts {
            synopsis: vec![("de".into(), "Ein Spiel.".into()), ("en".into(), "An old text.".into())],
            genre: vec![("de".into(), "Rollenspiel".into())],
            released: vec![("eu".into(), 1999), ("us".into(), 1990)],
            ..Default::default()
        };
        crate::screenscraper_facts::save(&c.data, "psx", &game.1, &known);
        limits_known(&c);
        let mut body: Value = serde_json::from_str(&two_discs(57, "Two Discs")).unwrap();
        let jeu = body["response"]["jeu"].as_object_mut().unwrap();
        jeu.insert("synopsis".into(), serde_json::json!([{ "langue": "en", "text": "A new text." }]));
        jeu.insert("dates".into(), serde_json::json!([{ "region": "us", "text": "1998-10-21" }]));
        let server = Server::new(move |a, _| match a.endpoint.as_str() {
            "ssuserInfos.php" => Say::Json(200, USER.into()),
            "jeuInfos.php" => {
                take();
                Say::Json(200, by_id(body.to_string(), a))
            }
            other => panic!("{other} after the card was taken"),
        });
        let games = std::slice::from_ref(&game);
        let mut ended = None;
        let whole = job(|| ended = Some(run(&server, &FakeClock::default(), &c, games, &LABELS, &cancelled).ended));
        assert_eq!((whole, ended), (None, Some(Ended::Stopped)), "{label}");
        assert_eq!(lookups(&server).len(), 1, "{label}: the question had gone");
        assert_eq!(crate::screenscraper_facts::load(&c.data, "psx", &game.1), Some(known), "{label}");

        // The next run fetches the pictures that answer named, and asks nothing again.
        let server = two_disc_server(57, "Two Discs");
        run(&server, &FakeClock::default(), &c, games, &LABELS, &never);
        assert!(lookups(&server).is_empty(), "{label}: {:?}", lookups(&server));
        assert!(is_disc_1(printed(&c, &game)), "{label}");
    }
}

/// A series an answer or an older line names twice is on the line once.
#[test]
fn a_series_named_twice_is_kept_once() {
    let series = |names: &[&str]| Series { families: names.iter().map(|n| n.to_string()).collect(), number: None };
    let old = Entry::Found { game: 7, system: 57, medias: Vec::new(), rom_regions: Vec::new(), rom_support: RomSupport::Unnumbered, series: series(&["A", "B", "A"]) };
    let families = |e: &Entry| match e {
        Entry::Found { series, .. } => series.families.clone(),
        Entry::Missing => panic!("known"),
    };
    let new = Game { id: 7, series: series(&["C", "B", "C"]), ..Game::default() };
    assert_eq!(families(&refreshed(&old, new, Vec::new())), ["A", "B", "C"]);

    let family = |name: &str| serde_json::json!({ "principale": "0", "noms": [{ "langue": "en", "text": name }] });
    let list = serde_json::json!([family("A"), family("B"), family("A")]);
    assert_eq!(named(Some(&list)), ["A", "B"], "an answer");

    let c = card("series-twice");
    let mut index = Index::default();
    index.set("Game", &Identity { crc: 1, size: 2, alt: None, name: "Game.bin".into() }, old);
    index.save(&c.data, "psx").unwrap();
    assert_eq!(series_of(&c.data, "psx")["Game"].0, ["A", "B"], "a line on the card");
}

/// 1.0.0's line stands for a playlist only as long as its disc has the same serial and size.
#[test]
fn an_old_playlists_line_is_not_taken_for_another_disc() {
    let c = card("playlist-changed");
    let game = left_behind(&c, "Two Discs (USA).m3u", Left::V100);
    limits_known(&c);
    disc(&c, "psx", "Two Discs (USA) (Disc 1).bin", &crate::disc_serial::test_image(PS1_CNF, 2352));
    let server = Server::new(|a, _| match a.endpoint.as_str() {
        "ssuserInfos.php" => Say::Json(200, USER.into()),
        "jeuInfos.php" => Say::Status(404),
        other => panic!("{other} of another disc"),
    });
    run(&server, &FakeClock::default(), &c, std::slice::from_ref(&game), &[Face::BoxSide], &never);
    assert_eq!(lookups(&server)[0].query["serialnum"], "SLES-55673", "looked up as the disc it is now");
}

/// Found by its name while its serial couldn't be read, and not found with it later: what was known stays.
#[test]
fn a_serial_read_later_that_finds_nothing_takes_nothing_away() {
    for (file, mark) in [("Two Discs (USA).m3u", 0u32), ("Two Discs (USA).m3u", 0x4D33_5531), ("Two Discs (USA).bin", 0)] {
        let label = format!("{file} {mark:08X}");
        let c = card("serial-later");
        let game = left_behind(&c, file, Left::V101);
        let index = index_file(&c.data, "psx");
        let text = std::fs::read_to_string(&index).unwrap();
        let mut columns: Vec<String> = text.split('\t').map(str::to_string).collect();
        columns[1] = format!("{mark:08X}");
        std::fs::write(&index, columns.join("\t")).unwrap();
        limits_known(&c);
        let server = Server::new(|a, _| match a.endpoint.as_str() {
            "ssuserInfos.php" => Say::Json(200, USER.into()),
            "jeuInfos.php" => Say::Status(404),
            _ => Say::Png,
        });
        run(&server, &FakeClock::default(), &c, std::slice::from_ref(&game), &[Face::BoxSide], &never);
        assert!(!lookups(&server).is_empty(), "{label}: asked for by its serial");
        nothing_lost(&c, &game, &label);
        let again = Server::new(|a, _| panic!("{} asked again", a.endpoint));
        run(&again, &days_on(1), &c, std::slice::from_ref(&game), &[Face::BoxSide], &never);
    }
}

/// A title alone may find another region's ROM: the region the file names itself decides then, in its name, a playlist's
/// first disc's or the list's. A file that names none goes by the answer.
#[test]
fn a_title_alone_doesnt_change_the_files_region() {
    let set = |rom_region: &str| {
        let mut body: Value = serde_json::from_str(&two_discs(57, "Two Discs")).unwrap();
        let jeu = &mut body["response"]["jeu"];
        jeu["rom"]["romregions"] = rom_region.into();
        jeu["medias"] = ["jp", "us", "eu"].iter().flat_map(|r| [1, 2].map(|n| numbered("support-2D", r, n))).collect();
        body.to_string()
    };
    for (file, said, want) in [
        ("Two Discs (USA) (Disc 2).chd", "jp", "support-2D(us)[2]"),
        ("Two Discs (Japan) (Disc 2).chd", "us", "support-2D(jp)[2]"),
        ("Two Discs (Europe) (Disc 1).chd", "us,jp", "support-2D(eu)[1]"),
        ("Two Discs (Disc 2).chd", "jp", "support-2D(jp)[2]"),
        ("Two Discs.m3u", "jp", "support-2D(us)[1]"),
    ] {
        let c = card("title-region");
        let game = disc(&c, "psx", file, if file.ends_with(".m3u") { b"Two Discs (USA) (Disc 1).chd\n" } else { &[0; 4096] });
        let body = set(said);
        let server = Server::new(move |a, _| match a.endpoint.as_str() {
            "ssuserInfos.php" => Say::Json(200, USER.into()),
            "jeuInfos.php" => Say::Json(200, body.clone()),
            _ => Say::Png,
        });
        run(&server, &FakeClock::default(), &c, std::slice::from_ref(&game), &[Face::Support], &never);
        assert_eq!(server.media(), [want], "{file}, a ROM of {said}");
    }
}

/// A file named by its serial is the disc the Redump list says; one that says nothing is the disc ScreenScraper says, but
/// only when the answer is about the very file (name and size), not about a game of the same title.
#[test]
fn a_disc_that_doesnt_say_its_number_goes_by_the_list_or_the_very_file() {
    let image = crate::disc_serial::test_image(SET_SERIAL_CNF, 2352);
    let c = card("disc-2-list");
    let game = disc(&c, "psx", "SLUS_005.94.bin", &image);
    let list = c.data.join("identify").join(format!("{}.serials.tsv", crate::disc_serial::dat("psx").unwrap()));
    std::fs::create_dir_all(list.parent().unwrap()).unwrap();
    std::fs::write(&list, "SLUS00594\tTwo Discs (USA) (Disc 2)\n").unwrap();
    let server = two_disc_server(57, "Two Discs");
    run(&server, &FakeClock::default(), &c, std::slice::from_ref(&game), &LABELS, &never);
    assert!(is_disc_2(printed(&c, &game)), "the list: {:?}", server.media());

    for (label, size, second) in [("the very file", 4096, true), ("only its title", 1000, false)] {
        let c = card("disc-2-rom");
        let game = disc(&c, "psx", "Two Discs (USA).bin", &[0; 4096]);
        let mut body: Value = serde_json::from_str(&two_discs(57, "Two Discs")).unwrap();
        let rom = &mut body["response"]["jeu"]["rom"];
        rom["romfilename"] = "Two Discs (USA).bin".into();
        rom["romsize"] = size.to_string().into();
        rom["romnumsupport"] = "2".into();
        let pictures = two_disc_server(57, "Two Discs");
        let server = Server::new(move |a, n| if a.endpoint == "jeuInfos.php" { Say::Json(200, body.to_string()) } else { (pictures.answer)(a, n) });
        run(&server, &FakeClock::default(), &c, std::slice::from_ref(&game), &LABELS, &never);
        let print = printed(&c, &game);
        assert!(if second { is_disc_2(print) } else { is_disc_1(print) }, "{label}: {:?}", server.media());
        // The same from the index.
        std::fs::remove_file(path(&c.data, Face::Support, "psx", &game.1)).unwrap();
        run(&two_disc_server(57, "Two Discs"), &FakeClock::default(), &c, std::slice::from_ref(&game), &LABELS, &never);
        assert_eq!(is_disc_2(printed(&c, &game)), second, "{label}, from the index");
    }
}

/// A cartridge's or an arcade set's number in a set comes from ScreenScraper only when its ROM has the file's checksum: a
/// set found by its name alone, or an answer about another ROM, doesn't say it.
#[test]
fn a_roms_number_in_its_set_needs_the_files_checksum() {
    let crc = crc32fast::hash(b"Game.gbabytes");
    for (system, file, romcrc, want) in [
        ("gba", "Game.gba", crc, "support-texture(us)[2]"),
        ("gba", "Game.gba", crc ^ 1, "support-texture(us)[1]"),
        ("cps2", "sf2ce.zip", 0, "support-texture(us)[1]"),
    ] {
        let c = card("rom-number");
        let game = c.game(system, file, b"bytes");
        let mut body: Value = serde_json::from_str(&two_discs(system_id(system).unwrap(), "Game")).unwrap();
        body["response"]["jeu"]["rom"]["romcrc"] = format!("{romcrc:08X}").into();
        body["response"]["jeu"]["rom"]["romnumsupport"] = "2".into();
        let server = Server::new(move |a, _| match a.endpoint.as_str() {
            "ssuserInfos.php" => Say::Json(200, USER.into()),
            "jeuInfos.php" => Say::Json(200, body.to_string()),
            _ => Say::Png,
        });
        run(&server, &FakeClock::default(), &c, std::slice::from_ref(&game), &[Face::SupportTexture], &never);
        assert_eq!(server.media(), [want], "{system} {file} {romcrc:08X}");
    }
}

/// "(CD-i)" in a name is the console, not a ninth disc.
#[test]
fn a_cd_i_game_is_its_first_disc() {
    let c = card("cd-i");
    let game = disc(&c, "cdi", "Two Discs (CD-i).chd", &[0; 4096]);
    let mut body: Value = serde_json::from_str(&two_discs(system_id("cdi").unwrap(), "Two Discs")).unwrap();
    body["response"]["jeu"]["medias"] = [9, 2, 1].map(|n| numbered("support-2D", "us", n)).into_iter().collect();
    let server = Server::new(move |a, _| match a.endpoint.as_str() {
        "ssuserInfos.php" => Say::Json(200, USER.into()),
        "jeuInfos.php" => Say::Json(200, body.to_string()),
        _ => Say::Png,
    });
    run(&server, &FakeClock::default(), &c, std::slice::from_ref(&game), &[Face::Support], &never);
    assert_eq!(server.media(), ["support-2D(us)[1]"]);
}

/// The discs of a set in a folder picked on Android (nothing of them can be read here, only their names and sizes): each
/// gets its own print, a playlist the first one's; a line an older version left there is asked for once by its id.
#[test]
fn a_sets_discs_in_a_picked_folder_get_their_own_prints() {
    let docs = [
        ("psx/Two Discs (USA) (Disc 1).chd", 400_000_000, true),
        ("psx/Two Discs (USA) (Disc 2).chd", 410_000_000, false),
        ("psx/Two Discs (USA) (Disc 2).bin", 420_000_000, false),
        ("psx/Two Discs (USA).m3u", 80, true),
    ];
    for old in [false, true] {
        let (c, _guard, mirror) = saf_card("saf-set", &docs.map(|(p, size, _)| (p, size)));
        for (doc, size, first) in docs {
            let game = ("psx".to_string(), mirror.join(doc));
            let _ = std::fs::remove_dir_all(c.data.join("supports"));
            let _ = std::fs::remove_file(index_file(&c.data, "psx"));
            if old {
                limits_known(&c);
                let stem = game.1.file_stem().unwrap().to_str().unwrap();
                std::fs::write(index_file(&c.data, "psx"), format!("{stem}\t00000000\t{size}\t{OLD_GAME}@57 us box-2D-side(us).png,manuel(us).pdf\n")).unwrap();
            }
            let server = two_disc_server(57, "Two Discs");
            let r = run(&server, &FakeClock::default(), &c, std::slice::from_ref(&game), &LABELS, &never);
            assert_eq!((r.found, r.pictures, lookups(&server).len()), (1, 1, 1), "{doc}, old {old}: {r:?}");
            assert_eq!(lookups(&server)[0].query.contains_key("gameid"), old, "{doc}");
            let print = printed(&c, &game);
            assert!(if first { is_disc_1(print) } else { is_disc_2(print) }, "{doc}, old {old}: {:?}", server.media());
            assert_eq!(manual::listed(&c.data, "psx").len(), usize::from(old), "{doc}: its manual stays listed");
        }
    }
}

/// The right disc's picture counts before the type it is listed under, and the plain type before a numbered one.
#[test]
fn a_disc_listed_only_under_a_numbered_type_gets_that_one() {
    let m = |kind: &str, region: &str| Media { kind: kind.into(), region: region.into(), support: None, format: "png".into() };
    let medias = [m("support-2D", "jp"), m("support-2D-1", "us"), m("support-2D-2", "us")];
    let pick = |disc: u32| pick_media(&medias, Face::Support, &["us".to_string()], disc).map(Media::asked_as).unwrap();
    assert_eq!([1, 2, 3].map(pick), ["support-2D(jp)", "support-2D-2(us)", "support-2D(jp)"]);
}

/// Which medium a picture is of comes from `support`, else from its address, for every type of picture.
#[test]
fn a_pictures_number_is_read_from_its_field_or_its_address() {
    let read = |media: Value| {
        let mut body: Value = serde_json::from_str(FOUND).unwrap();
        body["response"]["jeu"]["medias"] = Value::Array(vec![media]);
        parse_game(body.to_string().as_bytes()).unwrap().0.medias[0].asked_as()
    };
    let with = |support: Value, url: &str| serde_json::json!({ "type": "support-2D", "parent": "jeu", "region": "us", "support": support, "url": url, "format": "png" });
    assert_eq!(read(numbered("support-2D", "us", 2)), "support-2D(us)[2]");
    assert_eq!(read(with(3.into(), "")), "support-2D(us)[3]", "a plain number");
    assert_eq!(read(with("".into(), "https://x/mediaJeu.php?media=support-2D(us)[2]&jeuid=1")), "support-2D(us)[2]");
    assert_eq!(read(with(Value::Null, "https://x/mediaJeu.php?jeuid=1&media=support-2D(us)%5B2%5D")), "support-2D(us)[2]");
    for single in ["", "https://x/mediaJeu.php?media=support-2D(us)"] {
        assert_eq!(read(with("".into(), single)), "support-2D(us)");
        assert_eq!(read(with("0".into(), single)), "support-2D(us)");
    }
    assert_eq!(read(numbered("box-2D", "eu", 1)), "box-2D(eu)[1]", "not only the disc's own");
    assert_eq!(read(numbered("support-texture", "", 1)), "support-texture[1]", "no region");
}

/// The disc's own picture first, then the player's region, then the one without a number, then the lowest.
#[test]
fn the_picture_of_the_right_disc_is_taken_before_the_right_region() {
    let m = |region: &str, support: Option<u32>| Media { kind: "support-2D".into(), region: region.into(), support, format: "png".into() };
    let order = ["us".to_string(), "eu".to_string()];
    let pick = |medias: &[Media], disc: u32| pick_media(medias, Face::Support, &order, disc).map(Media::asked_as).unwrap();
    let set = [m("eu", Some(1)), m("us", Some(3)), m("us", Some(2)), m("us", Some(1)), m("eu", Some(4))];
    assert_eq!([1, 2, 3, 4].map(|d| pick(&set, d)), ["support-2D(us)[1]", "support-2D(us)[2]", "support-2D(us)[3]", "support-2D(eu)[4]"]);
    assert_eq!(pick(&set, 5), "support-2D(us)[1]", "no picture of that disc: the first one's");
    let mixed = [m("us", Some(1)), m("us", None), m("us", Some(2))];
    assert_eq!([1, 2, 3].map(|d| pick(&mixed, d)), ["support-2D(us)", "support-2D(us)[2]", "support-2D(us)"]);
    assert_eq!(pick(&[m("jp", None), m("us", Some(1))], 1), "support-2D(us)[1]", "the player's region before another's");
}

// ---- the consoles' logos (`mediaSysteme.php`) ----------------------------------------------------------------------

use crate::media::system_spine::{self as spine, Limits, Source};

/// Other tests play a game for a moment, which stops every request of the program.
fn no_game_meanwhile() -> std::sync::MutexGuard<'static, ()> {
    crate::covers::READER_TEST.lock().unwrap_or_else(|e| e.into_inner())
}

/// A one-colour logo as ScreenScraper sends it: a black shape on nothing, a bar along the top and one down the left.
fn logo_png() -> Vec<u8> {
    let mut out = Vec::new();
    let mut enc = png::Encoder::new(&mut out, 60, 30);
    enc.set_color(png::ColorType::Rgba);
    enc.set_depth(png::BitDepth::Eight);
    let px: Vec<u8> = (0..60 * 30).flat_map(|i| [0, 0, 0, if i < 60 || i % 60 < 20 { 255 } else { 0 }]).collect();
    enc.write_header().unwrap().write_image_data(&px).unwrap();
    out
}

/// A server that has the logos named (`"1 logo-monochrome(us)"`: the console's id and `media`) and no other.
fn logo_server(has: &[&str]) -> Server {
    let has: Vec<String> = has.iter().map(|s| s.to_string()).collect();
    Server::new(move |a, _| match a.endpoint.as_str() {
        "mediaSysteme.php" if has.contains(&format!("{} {}", a.query["systemeid"], a.query["media"])) => Say::Bytes(logo_png()),
        "mediaSysteme.php" => Say::Text("NOMEDIA"),
        "ssuserInfos.php" => Say::Json(200, USER.into()),
        "jeuInfos.php" => Say::Json(200, FOUND.into()),
        _ => Say::Png,
    })
}

fn logos_asked(server: &Server) -> Vec<String> {
    server.asked().into_iter().filter(|a| a.endpoint == "mediaSysteme.php").map(|a| format!("{} {}", a.query["systemeid"], a.query["media"])).collect()
}

/// One question as `login` (None: a guest), in a client of its own as each run has.
fn logo_as(server: &Server, clock: &FakeClock, c: &Card, login: Option<Login>, key: &str) -> Result<SystemSpineFetch, Refusal> {
    Client::new(server, clock, BASE, test_dev(), login).unwrap().download_system_spine(&c.data, key, Limits::Main, &never)
}

/// The day's limit is in the day's file, for guests and for the player.
fn logo_card(label: &str) -> Card {
    let c = card(label);
    for who in [None, Some(player())] {
        let day = Ledger { day: french_day(now_unix()), per_day: 20_000, ko_per_day: 2_000, ..Ledger::default() };
        assert!(day.save(&c.data, &quota_of(who.as_ref())));
    }
    c
}

fn guest_logo(server: &Server, c: &Card, key: &str) -> Result<SystemSpineFetch, Refusal> {
    logo_as(server, &FakeClock::default(), c, None, key)
}

fn shown(c: &Card, key: &str) -> Option<Source> {
    spine::load(&c.data, key, true, Limits::Main).map(|l| l.source)
}

#[test]
fn each_consoles_logo_comes_in_the_region_of_its_own_name() {
    let _still = no_game_meanwhile();
    let c = logo_card("logo-regions");
    let server = logo_server(&["1 logo-monochrome(us)", "1 logo-monochrome(wor)", "4 logo-monochrome(jp)", "4 logo-monochrome(us)", "4 logo-monochrome(wor)"]);
    for (key, id) in [("megadrive", "1 logo-monochrome(wor)"), ("genesis", "1 logo-monochrome(us)"), ("snes", "4 logo-monochrome(wor)"), ("snes-us", "4 logo-monochrome(us)"), ("sfc", "4 logo-monochrome(jp)")] {
        assert_eq!(guest_logo(&server, &c, key), Ok(SystemSpineFetch::Saved), "{key}");
        assert_eq!(logos_asked(&server).last().unwrap(), id, "{key}");
        assert_eq!(shown(&c, key), Some(Source::Monochrome), "{key}");
    }
    assert_eq!(server.asked().len(), 5, "one question each");
    // What a question carries: the console and the picture, no game.
    let asked = &server.asked()[0].query;
    assert_eq!(asked["outputformat"], "png");
    assert!(!asked.contains_key("jeuid") && !asked.contains_key("ssid"), "{asked:?}");
    // The next run finds them on the card.
    for key in ["megadrive", "genesis", "snes", "snes-us", "sfc"] {
        assert_eq!(guest_logo(&server, &c, key), Ok(SystemSpineFetch::Present), "{key}");
    }
    assert_eq!(server.asked().len(), 5);
    assert!(!c.data.join("system-spines/snes.png").exists(), "the player's place stays free");
}

#[test]
fn msx2_and_msx2_plus_are_two_consoles_with_two_files() {
    let _still = no_game_meanwhile();
    let c = logo_card("logo-msx");
    let server = logo_server(&["116 logo-monochrome(wor)", "117 logo-monochrome(wor)"]);
    assert_eq!(guest_logo(&server, &c, "msx2"), Ok(SystemSpineFetch::Saved));
    assert_eq!(shown(&c, "msx2+"), None, "the MSX2's logo is not the MSX2+'s");
    assert_eq!(guest_logo(&server, &c, "msx2+"), Ok(SystemSpineFetch::Saved));
    assert_eq!(logos_asked(&server), ["116 logo-monochrome(wor)", "117 logo-monochrome(wor)"]);
    assert!(shown(&c, "msx2").is_some() && shown(&c, "msx2+").is_some());
    assert!(c.data.join("system-spines/cache/msx2.png").is_file() && c.data.join("system-spines/cache/msx2+.png").is_file());
}

#[test]
fn only_mame_gets_mames_logo() {
    let _still = no_game_meanwhile();
    let c = logo_card("logo-arcade");
    let server = logo_server(&["75 logo-monochrome(wor)", "75 wheel(wor)"]);
    // Nor a console it has no id for, nor a name that is no file name.
    for key in ["fbneo", "fbn", "arcade", "FBNEO", "ports", "../snes", ""] {
        assert_eq!(guest_logo(&server, &c, key), Ok(SystemSpineFetch::Unsupported), "{key}");
        assert_eq!(shown(&c, key), None, "{key}");
    }
    assert!(server.asked().is_empty(), "nothing is asked for them");
    assert_eq!(guest_logo(&server, &c, "mame"), Ok(SystemSpineFetch::Saved));
    assert_eq!(logos_asked(&server), ["75 logo-monochrome(wor)"]);
}

#[test]
fn the_coloured_logo_comes_only_when_no_region_has_the_one_colour_one() {
    let _still = no_game_meanwhile();
    let c = logo_card("logo-wheel");
    let server = logo_server(&["1 wheel(wor)", "1 wheel(us)", "12 logo-monochrome(jp)", "12 wheel(wor)"]);
    assert_eq!(guest_logo(&server, &c, "genesis"), Ok(SystemSpineFetch::Saved));
    assert_eq!(
        logos_asked(&server),
        ["1 logo-monochrome(us)", "1 logo-monochrome(wor)", "1 logo-monochrome(eu)", "1 logo-monochrome(jp)", "1 wheel(us)"]
    );
    assert_eq!(shown(&c, "genesis"), Some(Source::Wheel));
    assert_eq!(guest_logo(&server, &c, "gba"), Ok(SystemSpineFetch::Saved));
    assert_eq!(shown(&c, "gba"), Some(Source::Monochrome), "Japan's one-colour logo before the world's coloured one");
    // Without an answer for the best region neither another region nor the coloured one takes its place.
    let silent = Server::new(|_, _| Say::Silent);
    assert_eq!(guest_logo(&silent, &c, "n64"), Ok(SystemSpineFetch::Unreachable));
    assert_eq!(logos_asked(&silent), ["14 logo-monochrome(wor)"]);
}

#[test]
fn a_logo_screenscraper_doesnt_have_is_not_asked_for_again_for_a_day() {
    let _still = no_game_meanwhile();
    use std::sync::atomic::Ordering::SeqCst;
    let c = logo_card("logo-none");
    let server = logo_server(&[]);
    let clock = FakeClock::default();
    let start = now_unix();
    clock.unix.store(start, SeqCst);
    let ask = |login, key| logo_as(&server, &clock, &c, login, key);
    assert_eq!(ask(None, "gba"), Ok(SystemSpineFetch::Missing));
    assert_eq!(server.asked().len(), 8, "four regions, two kinds");
    assert_eq!(ask(None, "gba"), Ok(SystemSpineFetch::Missing));
    assert_eq!(server.asked().len(), 8, "a second run asks nothing");
    // Another console, and the player's account (whose rights may differ), are questions of their own.
    assert_eq!(ask(None, "gbc"), Ok(SystemSpineFetch::Missing));
    assert_eq!(ask(Some(player()), "gba"), Ok(SystemSpineFetch::Missing));
    assert_eq!(server.asked().len(), 24);
    let kept = std::fs::read_to_string(c.data.join("screenscraper/system-spines-missing.tsv")).unwrap();
    assert!(!kept.contains("player"), "the account's name stays out of the list");
    clock.unix.store(start + SPINE_MISS_TTL - 1, SeqCst);
    assert_eq!(ask(None, "gba"), Ok(SystemSpineFetch::Missing));
    assert_eq!(server.asked().len(), 24, "a second short of a day");
    clock.unix.store(start + SPINE_MISS_TTL, SeqCst);
    assert_eq!(ask(None, "gba"), Ok(SystemSpineFetch::Missing));
    assert_eq!(server.asked().len(), 32, "a day later it is asked again");
    // A clock set back: what was noted "tomorrow" holds nothing off.
    clock.unix.store(start - 10, SeqCst);
    assert_eq!(ask(None, "gba"), Ok(SystemSpineFetch::Missing));
    assert_eq!(server.asked().len(), 40);
}

/// Only ScreenScraper's own "none" is noted: whatever else went wrong, the next run asks again.
#[test]
fn an_answer_that_is_no_no_is_asked_again() {
    let _still = no_game_meanwhile();
    let broken: [(&str, Say, Result<SystemSpineFetch, Refusal>); 7] = [
        ("cut off", Say::BrokenPng, Ok(SystemSpineFetch::Skipped)),
        ("an error page", Say::Text("<html>"), Ok(SystemSpineFetch::Skipped)),
        ("too large", Say::Bytes(vec![0; spine::MAX_FILE as usize + 1]), Ok(SystemSpineFetch::Skipped)),
        ("no answer", Say::Silent, Ok(SystemSpineFetch::Unreachable)),
        ("403", Say::Status(403), Err(Refusal::PicturesRefused)),
        ("429", Say::Status(429), Err(Refusal::Busy)),
        ("431", Say::Status(431), Err(Refusal::UnknownToday)),
    ];
    for (i, (label, say, want)) in broken.into_iter().enumerate() {
        let c = logo_card(&format!("logo-broken-{i}"));
        let server = Server::new(move |_, _| say.clone());
        assert_eq!(guest_logo(&server, &c, "gba"), want, "{label}");
        assert!(!c.data.join("screenscraper/system-spines-missing.tsv").exists(), "{label}: nothing noted");
        assert_eq!(shown(&c, "gba"), None, "{label}");
        let left: Vec<_> = std::fs::read_dir(c.data.join("system-spines/cache")).unwrap().collect();
        assert!(left.is_empty(), "{label}: {left:?}");
        if want.is_ok() {
            let server = logo_server(&["12 logo-monochrome(wor)"]);
            assert_eq!(guest_logo(&server, &c, "gba"), Ok(SystemSpineFetch::Saved), "{label}: asked again");
        }
    }
}

/// A whole picture that can't be a logo is no "none": nothing is noted, no other region or coloured logo is tried for it,
/// and it says nothing against the server however many come.
#[test]
fn a_picture_that_shows_no_logo_is_no_none() {
    let _still = no_game_meanwhile();
    let mut large = Vec::new();
    let mut enc = png::Encoder::new(&mut large, 1200, 10);
    enc.set_color(png::ColorType::GrayscaleAlpha);
    enc.set_depth(png::BitDepth::Eight);
    let px: Vec<u8> = (0..12_000).flat_map(|i| [0, if i % 3 == 0 { 255 } else { 0 }]).collect();
    enc.write_header().unwrap().write_image_data(&px).unwrap();
    let cases = [("nothing to see", Say::Bytes(transparent_png_bytes())), ("a plain block", Say::Png), ("too large for mini", Say::Bytes(large))];
    for (i, (label, say)) in cases.into_iter().enumerate() {
        let c = logo_card(&format!("logo-unusable-{i}"));
        let clock = FakeClock::default();
        let server = Server::new(move |_, _| say.clone());
        let mut client = Client::new(&server, &clock, BASE, test_dev(), None).unwrap();
        for key in ["gba", "gb", "gbc", "n64", "snes"] {
            assert_eq!(client.download_system_spine(&c.data, key, Limits::Mini, &never), Ok(SystemSpineFetch::Skipped), "{label}: {key}");
        }
        assert_eq!(logos_asked(&server), ["12", "9", "10", "14", "4"].map(|id| format!("{id} logo-monochrome(wor)")), "{label}: one question each");
        assert!(!c.data.join("screenscraper/system-spines-missing.tsv").exists(), "{label}: nothing noted");
        assert_eq!(shown(&c, "gba"), None, "{label}");
        let server = logo_server(&["12 logo-monochrome(wor)"]);
        assert_eq!(guest_logo(&server, &c, "gba"), Ok(SystemSpineFetch::Saved), "{label}: the next run asks again");
    }
}

#[test]
fn a_guest_without_a_known_limit_asks_nothing_and_an_account_is_read_once() {
    let _still = no_game_meanwhile();
    let c = card("logo-limit");
    let server = logo_server(&["12 logo-monochrome(wor)", "9 logo-monochrome(wor)"]);
    assert_eq!(guest_logo(&server, &c, "gba"), Ok(SystemSpineFetch::LimitUnknown));
    assert_eq!(guest_logo(&server, &c, "fbneo"), Ok(SystemSpineFetch::Unsupported), "known without the limit");
    assert!(server.asked().is_empty(), "no request, not even for the account a guest doesn't have");
    // A game's answer says the limit: from then on the logos come.
    let game = c.game("gba", "A (USA).gba", &[1; 32]);
    let clock = FakeClock::default();
    let mut client = Client::new(&server, &clock, BASE, test_dev(), None).unwrap();
    run_until(&mut client, &c.data, &[game], &[Face::BoxSide], &|_| {}, &never);
    assert_eq!(client.download_system_spine(&c.data, "gba", Limits::Main, &never), Ok(SystemSpineFetch::Saved));

    let c = card("logo-account");
    let server = logo_server(&["12 logo-monochrome(wor)", "9 logo-monochrome(wor)"]);
    let mut client = Client::new(&server, &clock, BASE, test_dev(), Some(player())).unwrap();
    for key in ["gba", "gb"] {
        assert_eq!(client.download_system_spine(&c.data, key, Limits::Main, &never), Ok(SystemSpineFetch::Saved), "{key}");
    }
    assert_eq!(server.endpoints(), ["ssuserInfos.php", "mediaSysteme.php", "mediaSysteme.php"]);
    // An account that doesn't answer isn't asked once per console.
    let c = card("logo-account-silent");
    let server = Server::new(|_, _| Say::Silent);
    let mut client = Client::new(&server, &clock, BASE, test_dev(), Some(player())).unwrap();
    for key in ["gba", "gb", "gbc"] {
        assert_eq!(client.download_system_spine(&c.data, key, Limits::Main, &never), Ok(SystemSpineFetch::LimitUnknown), "{key}");
    }
    assert_eq!(server.endpoints(), ["ssuserInfos.php"]);
}

#[test]
fn a_logo_counts_for_the_day_and_none_goes_when_it_is_over() {
    let _still = no_game_meanwhile();
    let c = logo_card("logo-day");
    let server = logo_server(&["12 logo-monochrome(us)", "9 logo-monochrome(wor)"]);
    assert_eq!(guest_logo(&server, &c, "gba"), Ok(SystemSpineFetch::Saved));
    let day = || Ledger::load(&c.data, "guest", now_unix()).unwrap();
    assert_eq!((server.asked().len(), day().requests), (2, 2), "each request is booked");
    let mut over = day();
    over.over = Some(Refusal::QuotaToday);
    over.save(&c.data, "guest");
    assert_eq!(guest_logo(&server, &c, "gb"), Err(Refusal::QuotaToday));
    assert_eq!(server.asked().len(), 2);
    // A stop before it goes: no request, and nothing counted.
    let c = logo_card("logo-stop");
    let clock = FakeClock::default();
    let mut client = Client::new(&server, &clock, BASE, test_dev(), None).unwrap();
    assert_eq!(client.download_system_spine(&c.data, "gb", Limits::Main, &|| true), Ok(SystemSpineFetch::Skipped));
    assert_eq!((server.asked().len(), Ledger::load(&c.data, "guest", now_unix()).unwrap().requests), (2, 0));
}

#[test]
fn a_players_own_logo_costs_no_request_and_is_never_touched() {
    let _still = no_game_meanwhile();
    let c = logo_card("logo-own");
    let own = c.data.join("system-spines/gba.png");
    std::fs::create_dir_all(own.parent().unwrap()).unwrap();
    // Readable or not: it is the player's.
    for bytes in [&logo_png()[..], b"my own file"] {
        std::fs::write(&own, bytes).unwrap();
        let server = logo_server(&["12 logo-monochrome(wor)"]);
        assert_eq!(guest_logo(&server, &c, "gba"), Ok(SystemSpineFetch::Present));
        assert!(server.asked().is_empty());
        assert_eq!(std::fs::read(&own).unwrap(), bytes);
    }
    // One put there while ScreenScraper's is on its way: it stays, and the other one is let go.
    let c = logo_card("logo-own-late");
    let own = c.data.join("system-spines/gba.png");
    let put = own.clone();
    let server = Server::new(move |_, _| {
        std::fs::write(&put, b"mine").unwrap();
        Say::Bytes(logo_png())
    });
    assert_eq!(guest_logo(&server, &c, "gba"), Ok(SystemSpineFetch::Present));
    assert_eq!(std::fs::read(&own).unwrap(), b"mine");
    assert!(!c.data.join("system-spines/cache/gba.png").exists());
}

/// The card goes out, or the artwork moves, while a logo is on its way: nothing lands in internal storage instead.
#[test]
fn a_logo_never_falls_back_to_internal_storage() {
    let _still = no_game_meanwhile();
    use crate::media_place as place;
    let c = logo_card("logo-card-out");
    let sd = c.roms.join("1A2B-3C4D");
    std::fs::create_dir_all(&sd).unwrap();
    place::use_card(&c.data, &sd);
    let (data, away, out) = (c.data.clone(), sd.with_extension("away"), sd.clone());
    let server = Server::new(move |_, _| {
        if out.exists() {
            std::fs::rename(&out, &away).unwrap();
            place::recheck(&data);
        }
        Say::Silent
    });
    assert_eq!(guest_logo(&server, &c, "gba"), Ok(SystemSpineFetch::Unreachable));
    assert_eq!(server.asked().len(), 1);
    assert_eq!(guest_logo(&server, &c, "gb"), Ok(SystemSpineFetch::Skipped));
    assert_eq!(server.asked().len(), 1, "the card is out: nothing is asked");
    assert!(!c.data.join("system-spines").exists());
    // Back in: the logo goes to the card.
    std::fs::rename(sd.with_extension("away"), &sd).unwrap();
    place::recheck(&c.data);
    // The place changes under a download: what came is dropped, not written to where the artwork no longer is.
    let data = c.data.clone();
    let moving = Server::new(move |_, _| {
        place::use_internal(&data);
        Say::Bytes(logo_png())
    });
    assert_eq!(guest_logo(&moving, &c, "gba"), Ok(SystemSpineFetch::Skipped));
    assert!(!sd.join("pocket-ui-media/system-spines/cache/gba.png").exists() && !c.data.join("system-spines").exists());
    place::use_card(&c.data, &sd);
    let server = logo_server(&["12 logo-monochrome(wor)"]);
    assert_eq!(guest_logo(&server, &c, "gba"), Ok(SystemSpineFetch::Saved));
    assert!(sd.join("pocket-ui-media/system-spines/cache/gba.png").is_file() && !c.data.join("system-spines").exists());
    place::use_internal(&c.data);
}
