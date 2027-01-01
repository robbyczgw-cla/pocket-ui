//! A new player's first minute, played on the real program: the last setup page names the key that pauses a game, Android
//! says hello before it asks for file access and lets the player put that off, an empty shelf without a network never leads
//! to a Wi-Fi page that can't work, and a download that B ends says so.
//!
//! Needs python3 for the made-up library and, on Linux without a compositor, for scripts/wayland-stub.py. The device has a
//! network when its Wi-Fi interface has an address (`POCKETUI_WIFI_IFACE`): `lo` always has one, `ONLINE`; `OFFLINE` has none.
#![cfg(target_os = "linux")]

use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

include!("common/root.rs");

const ANDROID: (&str, &str) = ("POCKETUI_ANDROID_PROFILE", "1");
const NO_ACCESS: (&str, &str) = ("POCKETUI_ANDROID_FILES_DENIED", "1");
const ONLINE: (&str, &str) = ("POCKETUI_WIFI_IFACE", "lo");
const OFFLINE: (&str, &str) = ("POCKETUI_WIFI_IFACE", "pui-none0");
const WAIT: Duration = Duration::from_secs(20);

struct Child(std::process::Child);

impl Drop for Child {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

struct Card {
    dir: tempfile::TempDir,
    _stub: Option<Child>,
}

impl Card {
    /// A card with a made-up library.
    fn new() -> Card {
        let card = Card::empty();
        let ok = Command::new("python3").env("POCKETUI_MOCK_NOW", FIXTURE_NOW).args(["-I", &format!("{ROOT}/scripts/curator-fake-library.py"), card.path().to_str().unwrap(), "dark"]).stdout(std::process::Stdio::null()).status().unwrap();
        assert!(ok.success());
        card
    }

    /// A card with one system and no game.
    fn empty() -> Card {
        let dir = tempfile::Builder::new().prefix("pui-f60-").tempdir().unwrap();
        let roms = dir.path().join("roms/gb");
        std::fs::create_dir_all(&roms).unwrap();
        std::fs::create_dir_all(dir.path().join("data")).unwrap();
        std::fs::write(dir.path().join("es_systems.cfg"), format!("<systemList><system><name>gb</name><fullname>Game Boy</fullname><path>{}</path><extension>.gb</extension><command>x</command></system></systemList>\n", roms.display())).unwrap();
        let stub = std::env::var_os("WAYLAND_DISPLAY").is_none_or(|w| w.is_empty()).then(|| {
            let child = Command::new("python3").args(["-I", &format!("{ROOT}/scripts/wayland-stub.py"), dir.path().join("wl").to_str().unwrap()]).spawn().unwrap();
            test_clock::wait_for(|| dir.path().join("wl").exists(), Duration::from_secs(5), "Wayland stub listening");
            Child(child)
        });
        Card { dir, _stub: stub }
    }

    fn path(&self) -> &Path {
        self.dir.path()
    }

    fn command(&self) -> Command {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_pocket-ui"));
        if self.path().join("wl").exists() {
            cmd.env("WAYLAND_DISPLAY", self.path().join("wl"));
        }
        for key in ["POCKETUI_LANG", "POCKETUI_DEVICE", "POCKETUI_WIFI_IFACE", "SWAYSOCK", ANDROID.0, NO_ACCESS.0] {
            cmd.env_remove(key);
        }
        cmd.env("POCKETUI_MOCK", "1").env("POCKETUI_MOCK_NOW", FIXTURE_NOW).env("LANG", "en_US.UTF-8")
            .env("POCKETUI_ES_SYSTEMS", self.path().join("es_systems.cfg"));
        cmd
    }

    /// The words of `state`, one string a line. Fails when text runs into other text or off its room.
    fn shot(&self, state: &str, size: &str, env: &[(&str, &str)]) -> String {
        let (words, bad) = self.shot_and_faults(state, size, env);
        assert!(bad.trim().is_empty(), "{state} {size} {env:?}: text clipped or overlapping: {bad}");
        words
    }

    /// The words of `state`, and `POCKETUI_TEXT_BOXES`'s lines about text that runs into other text or off its room.
    fn shot_and_faults(&self, state: &str, size: &str, env: &[(&str, &str)]) -> (String, String) {
        let (png, words, boxes) = (self.path().join("shot.png"), self.path().join("words.tsv"), self.path().join("boxes.tsv"));
        for f in [&png, &words, &boxes] {
            let _ = std::fs::remove_file(f);
        }
        let out = self.command().args(["--snapshot", state, png.to_str().unwrap()])
            .env("POCKETUI_SNAPSHOT_SIZE", size).env("POCKETUI_VISIBLE_TEXT", &words).env("POCKETUI_TEXT_BOXES", &boxes)
            .env("POCKETUI_DATA", self.path().join("data")).envs(env.iter().copied()).output().unwrap();
        assert!(out.status.success() && png.exists(), "{state}: {}", String::from_utf8_lossy(&out.stderr));
        (std::fs::read_to_string(words).unwrap_or_default(), std::fs::read_to_string(&boxes).unwrap_or_default())
    }

    /// The program itself, started on this card with `settings`, played through its test driver.
    fn play(&self, settings: Option<&str>, env: &[(&str, &str)]) -> Play {
        let run = tempfile::Builder::new().prefix("run-").tempdir_in(self.path()).unwrap().keep();
        let data = run.join("data");
        std::fs::create_dir_all(&data).unwrap();
        if let Some(json) = settings {
            std::fs::write(data.join("settings.json"), json).unwrap();
        }
        std::fs::write(run.join("wakealarm"), "+3600").unwrap();
        let log = std::fs::File::create(run.join("ui.log")).unwrap();
        let child = self.command().args(["--test-driver", run.to_str().unwrap()])
            .env("POCKETUI_NAV_PROBE", run.join("nav.txt")).env("POCKETUI_DATA", &data)
            .env("POCKETUI_RTC_ALARM", run.join("wakealarm")).env("POCKETUI_SUSPEND_CMD", "false").env("POCKETUI_POWEROFF_CMD", "true")
            .env("POCKETUI_NO_AUTOSUSPEND", "1").env("POCKETUI_NO_HISTORY", "1").envs(env.iter().copied())
            .stdout(log.try_clone().unwrap()).stderr(log).spawn().unwrap();
        let mut play = Play { child: Child(child), run };
        let fifo = play.run.join("ui.in");
        test_clock::wait_for(|| { play.alive(); fifo.exists() }, WAIT, "the command FIFO");
        play
    }
}

struct Play {
    child: Child,
    run: PathBuf,
}

/// One frame: where the program is, and the strings painted.
struct Frame {
    at: String,
    text: String,
}

impl Frame {
    fn has(&self, what: &str) -> bool {
        self.text.contains(what)
    }

    /// The hint bar as "A Play", left to right (on every page B first and A last, next to the face buttons).
    fn hints(&self) -> Vec<String> {
        let mut found: Vec<(i32, String)> = self.text.lines().filter_map(|l| {
            let mut p = l.splitn(5, '\t');
            let x = p.next()?.parse().ok()?;
            let label = p.nth(3)?.strip_prefix("‹nav:hint›")?;
            Some((x, label.replace('\t', " ")))
        }).collect();
        found.sort();
        found.into_iter().map(|(_, l)| l).collect()
    }

    /// The strings inside the focus mark, each with its place.
    fn focused(&self) -> Vec<([i32; 4], String)> {
        let boxes: Vec<([i32; 4], &str)> = self.text.lines().filter_map(|l| {
            let mut p = l.splitn(5, '\t');
            let mut n = || p.next()?.parse::<i32>().ok();
            Some(([n()?, n()?, n()?, n()?], p.next()?))
        }).collect();
        let Some(&(at, _)) = boxes.iter().find(|(_, s)| *s == "‹nav:focus›") else { return Vec::new() };
        let inside = |r: &[i32; 4]| r[0] >= at[0] && r[2] <= at[2] && (at[1]..at[3]).contains(&((r[1] + r[3]) / 2));
        boxes.iter().filter(|(r, s)| inside(r) && !s.starts_with('‹')).map(|(r, s)| (*r, s.trim().to_string())).collect()
    }

    /// What A does, by the hint bar.
    fn a(&self) -> String {
        self.hints().into_iter().find_map(|h| h.strip_prefix("A ").map(str::to_string)).unwrap_or_default()
    }
}

impl Play {
    fn alive(&mut self) {
        if let Some(status) = self.child.0.try_wait().unwrap() {
            panic!("pocket-ui ended ({status}): {}", std::fs::read_to_string(self.run.join("ui.log")).unwrap_or_default());
        }
    }

    fn send(&mut self, command: &str) -> Frame {
        let nav = self.run.join("nav.txt");
        let _ = std::fs::remove_file(&nav);
        let fifo = self.run.join("ui.in");
        let mut pipe = None;
        test_clock::wait_for(|| {
            self.alive();
            pipe = std::fs::OpenOptions::new().write(true).custom_flags(libc::O_NONBLOCK).open(&fifo).ok();
            pipe.is_some()
        }, WAIT, "a reader on the FIFO");
        writeln!(pipe.unwrap(), "{command}").unwrap();
        let mut text = String::new();
        test_clock::wait_for(|| {
            self.alive();
            text = std::fs::read_to_string(&nav).unwrap_or_default();
            text.ends_with("@end\n")
        }, WAIT, "the frame's record");
        let at = text.lines().find_map(|l| l.strip_prefix("@where\t")).unwrap_or_default().to_lowercase();
        Frame { at, text }
    }

    fn press(&mut self, button: &str) -> Frame {
        self.send(&format!("nav-after {button}"))
    }

    /// The first frame `ok` accepts (a page fills in from its threads).
    fn until(&mut self, what: &str, ok: impl Fn(&Frame) -> bool) -> Frame {
        let end = std::time::Instant::now() + WAIT;
        loop {
            let f = self.send("nav");
            if ok(&f) {
                return f;
            }
            assert!(std::time::Instant::now() < end, "never {what}: {}\n{}", f.at, f.text);
            std::thread::sleep(Duration::from_millis(50));
        }
    }
}

/// The words painted, in one line.
fn words(f: &Frame) -> String {
    f.text.lines().filter(|l| !l.starts_with('@')).filter_map(|l| l.splitn(5, '\t').nth(4)).filter(|s| !s.starts_with("‹nav:")).map(str::trim).collect::<Vec<_>>().join(" ")
}

impl Play {
    /// Android's word about the folder picker (`PocketBase.folderTrouble`), and the view's look at it.
    fn picker_says(&mut self, word: &str) -> Frame {
        std::fs::write(self.run.join("folder-trouble"), word).unwrap();
        self.send("folders-read\nnav")
    }

    /// The strings of the row in focus, once the highlight and the list stand still.
    fn focused(&mut self) -> Vec<String> {
        let mut last = None;
        for _ in 0..200 {
            let now = self.send("nav").focused();
            if last.as_ref() == Some(&now) {
                return now.into_iter().map(|(_, s)| s).collect();
            }
            last = Some(now);
        }
        panic!("the list never stands still: {last:?}");
    }

    /// Down to the row `name` of a list, and A on it.
    fn open_row(&mut self, name: &str) -> Frame {
        let mut seen = Vec::new();
        for _ in 0..60 {
            let here = self.focused();
            if here.iter().any(|s| s == name) {
                return self.press("a");
            }
            seen.push(here);
            self.press("down");
        }
        panic!("no row {name:?}: {seen:#?}");
    }
}

const SETTLED: &str = r#"{"onboarded":true,"seen_version":"9.9.9","theme":"shelf"}"#;
const SHEET: &str = "Read your games";

/// The first start's last page says how to get out of a game, with the key as this handheld has it.
#[test]
fn the_last_setup_page_names_the_pause_key_of_this_device() {
    let card = Card::new();
    let line = |key: &str| format!("In a game, {key} opens the menu: save, load, quit.");
    let page = |state: &str, size: &str, env: &[(&str, &str)]| card.shot(state, size, env).lines().map(str::trim).collect::<Vec<_>>().join(" ");
    for text_size in ["normal", "large"] {
        let text = ("POCKETUI_TEXT_SIZE", text_size);
        for size in ["640x480", "720x720", "1280x720"] {
            for (device, key) in [("rg35xx-plus", "MENU"), ("r36s", "FN"), ("rp5", "HOME")] {
                let said = page(&format!("setup:first-cozy:device={device}"), size, &[text]);
                assert!(said.contains(&line(key)), "{device} {size} {text_size}: {said}");
            }
            let said = page("setup:first-cozy", size, &[text, ANDROID]);
            assert!(said.contains(&line("BACK")) && !said.contains("HOME opens"), "Android {size} {text_size}: {said}");
        }
    }
    // Settings' own "How cozy" is no last page of a setup.
    let settings = page("cozy:0", "640x480", &[]);
    assert!(!settings.contains("opens the menu"), "{settings}");
}

/// Android: the welcome and its language come first, whole and with their own buttons; then the file access, once, with a
/// way past it that reaches the shelf.
#[test]
fn android_says_hello_before_it_asks_for_file_access_and_takes_later() {
    let card = Card::empty();
    let mut p = card.play(None, &[ANDROID, NO_ACCESS, ONLINE]);
    let hello = p.until("the welcome", |f| f.has("Welcome to pocket-ui"));
    assert!(!hello.has(SHEET), "the welcome comes first: {}", hello.text);
    // Its own rows answer: Down moves, and comes back.
    let focus = |f: &Frame| f.text.lines().find(|l| l.ends_with("‹nav:focus›")).map(str::to_string);
    let down = p.press("down");
    assert_ne!(focus(&hello), focus(&down), "Down moves on the welcome");
    let up = p.press("up");
    assert_eq!(focus(&hello), focus(&up));
    p.press("a");
    let sheet = p.until("the file access after the welcome", |f| f.has(SHEET));
    assert_eq!(sheet.hints(), ["B Later", "X Pick a folder", "A Allow access"], "three ways: {}", sheet.text);
    // "Don't allow" on Android 8 to 10: the sheet says so, with the way on once Android stops asking.
    let denied = p.picker_says("denied");
    assert!(denied.has(SHEET) && words(&denied).contains("Storage access denied."), "{}", denied.text);
    assert_eq!(denied.hints(), sheet.hints());
    let games = p.press("b");
    assert!(!games.has(SHEET), "Later puts it away: {}", games.text);
    assert!(games.at == "setup:your games" && games.has("Allow all files access"), "the way stays on the page: {}", games.text);
    // Coming back to the front looks again; Later still counts.
    p.send("page android-files-check\nnav");
    assert!(!p.send("nav").has(SHEET), "not asked twice");
    p.press("start");
    let home = p.until("the shelf", |f| f.at.starts_with("shelf:"));
    assert!(!home.has(SHEET), "{}", home.text);
}

/// Past the welcome already (an update, a restart): the sheet stands at once, and B leaves it for the shelf.
#[test]
fn android_asks_at_once_when_the_setup_is_done() {
    let card = Card::empty();
    let mut p = card.play(Some(SETTLED), &[ANDROID, NO_ACCESS, ONLINE]);
    p.until("the sheet", |f| f.has(SHEET));
    // What waits behind it gets no press.
    assert!(p.press("start").has(SHEET), "START stays with the sheet");
    let home = p.press("b");
    assert!(!home.has(SHEET) && home.at.starts_with("shelf:home"), "{}\n{}", home.at, home.text);
}

/// Android without a network: Home offers the player's own games and says where Wi-Fi is set. No button leads to a list of
/// networks nobody can join.
#[test]
fn androids_empty_home_offline_never_opens_a_wifi_page() {
    let card = Card::empty();
    let mut p = card.play(Some(SETTLED), &[ANDROID, OFFLINE]);
    let home = p.until("the empty Home", |f| f.at.starts_with("shelf:home") && f.has("No games yet"));
    assert!(!home.has("Connect to Wi-Fi\n") && home.has("Android's settings"), "{}", home.text);
    assert_eq!(home.a(), "Add games", "{}", home.text);
    for keys in [&["a"][..], &["x"], &["right", "a"], &["left", "a"]] {
        for k in keys {
            p.press(k);
        }
        let page = p.send("nav");
        assert!(!page.at.starts_with("shelf:") && !page.at.contains("wifi"), "{keys:?} opens a page, and not Wi-Fi: {}", page.at);
        assert!(!page.has("Networks") && !page.has("Searching"), "{keys:?}: {}", page.text);
        p.press("b");
        p.until("Home again", |f| f.at.starts_with("shelf:home"));
        p.press("left");
    }
    // The pack's page says the same about the network.
    let said = card.shot("starter:1:offline", "640x480", &[ANDROID]).replace('\n', " ");
    assert!(said.contains("Android's settings"), "{said}");
}

/// Linux with a chip keeps its own Wi-Fi page as the first button.
#[test]
fn a_pocket_with_wifi_still_leads_to_its_wifi_page() {
    let card = Card::empty();
    let mut p = card.play(Some(SETTLED), &[OFFLINE, ("POCKETUI_DEVICE", "rg35xx-plus")]);
    let home = p.until("the empty Home", |f| f.at.starts_with("shelf:home") && f.has("No games yet"));
    assert_eq!(home.a(), "Connect to Wi-Fi", "{}", home.text);
    assert_eq!(p.press("a").at, "setup:wifi");
}

/// No Wi-Fi chip: the free games can't come, so the first button is the one that works, Add games.
#[test]
fn a_handheld_without_wifi_offers_add_games_first() {
    let card = Card::empty();
    for device in ["rg28xx", "rg35xx-2024"] {
        let mut p = card.play(Some(SETTLED), &[OFFLINE, ("POCKETUI_DEVICE", device)]);
        let home = p.until("the empty Home", |f| f.at.starts_with("shelf:home") && f.has("No games yet"));
        assert_eq!(home.a(), "Add games", "{device}: {}", home.text);
        assert_eq!(p.press("a").at, "setup:games", "{device}");
        p.press("b");
        // The pack stays in reach beside it.
        p.press("right");
        assert_eq!(p.press("a").at, "settings:starter", "{device}");
    }
    for size in ["640x480", "720x720"] {
        for lang in ["en", "de", "vi"] {
            for text in ["normal", "large"] {
                card.shot("starter-home:wifi-off:device=rg28xx", size, &[("POCKETUI_LANG", lang), ("POCKETUI_TEXT_SIZE", text)]);
                card.shot("starter-home:wifi-off", size, &[ANDROID, ("POCKETUI_LANG", lang), ("POCKETUI_TEXT_SIZE", text)]);
            }
        }
    }
}

/// B ends a running download of the starter pack: the bar says Cancel, not Back.
#[test]
fn a_running_starter_download_names_b_as_cancel() {
    let card = Card::new();
    let hints = |state: &str| {
        let probe = card.path().join("probe.txt");
        let _ = std::fs::remove_file(&probe);
        card.shot(state, "640x480", &[("POCKETUI_NAV_PROBE", probe.to_str().unwrap())]);
        Frame { at: String::new(), text: std::fs::read_to_string(&probe).unwrap() }.hints()
    };
    assert_eq!(hints("starter:1:busy"), ["B Cancel"]);
    assert!(hints("starter:1").contains(&"B Back".to_string()), "nothing runs: B goes back");
}

/// The last page's line in all nine languages and English, with the key as this device names it: `HOME`, on the Brick `MENU`.
#[test]
fn the_pause_key_is_named_in_every_language() {
    let card = Card::new();
    let fonts = format!("{ROOT}/assets/fonts");
    let line = "In a game, HOME opens the menu: save, load, quit.";
    // No spaces: Japanese and Chinese break lines without one.
    let tight = |s: &str| s.chars().filter(|c| !c.is_whitespace()).collect::<String>();
    let mut devices = vec![("generic", "640x480", "HOME"), ("rg35xx-plus", "640x480", "MENU")];
    if cfg!(feature = "brick") {
        devices.push(("brick", "1024x768", "MENU"));
    }
    for lang in pocket_ui::i18n::Lang::ALL {
        let own = pocket_ui::i18n::tr_in(lang, line);
        assert!(lang == pocket_ui::i18n::Lang::En || own != line, "{lang:?} has the line");
        for (device, size, key) in &devices {
            for text in ["normal", "large"] {
                let mut env = vec![("POCKETUI_LANG", lang.code()), ("POCKETUI_FONTS_DIR", fonts.as_str()), ("POCKETUI_TEXT_SIZE", text)];
                if *device != "generic" {
                    env.push(("POCKETUI_DEVICE", device));
                }
                let (said, faults) = card.shot_and_faults("setup:first-cozy", size, &env);
                let line = tight(&own.replace("HOME", key));
                assert!(tight(&said).contains(&line), "{lang:?} {device} {size} {text}: {own}\n{said}");
                // The line stands clear of everything else on the page.
                let hit = faults.lines().find(|l| l.split('\t').skip(1).map(tight).any(|s| !s.is_empty() && line.contains(&s)));
                assert!(hit.is_none(), "{lang:?} {device} {size} {text}: {hit:?}");
            }
        }
    }
}

/// Android's folder picker that gave no games (none on the device, left with Back, a folder without access, a folder with
/// too many files) says so where the player is looking: on the file-access sheet, and over the page once that is gone.
#[test]
fn a_folder_picker_that_gave_no_games_says_why() {
    const SAYS: [(&str, &str); 5] = [
        ("no-picker", "This device has no folder picker. Allow all files access instead"),
        ("cancelled", "No folder was picked. Nothing changed."),
        ("refused", "pocket-ui can't read this folder. Pick one"),
        ("big", "This folder has more than 50,000 files and folders. Pick a smaller one"),
        ("denied", "Storage access denied."),
    ];
    let card = Card::empty();
    let mut p = card.play(Some(SETTLED), &[ANDROID, NO_ACCESS, ONLINE]);
    p.until("the sheet", |f| f.has(SHEET));
    for (word, line) in SAYS {
        let f = p.picker_says(word);
        assert!(words(&f).contains(line), "{word}: {}", words(&f));
        assert_eq!(f.hints(), ["B Later", "X Pick a folder", "A Allow access"], "{word}: the ways stay");
    }
    // Asked again: the old word goes.
    assert!(!words(&p.press("x")).contains("50,000"));
    // The sheet put off: over the shelf, until it is closed; a picker the player left is a short word that goes by itself.
    p.press("b");
    p.until("the shelf", |f| !f.has(SHEET));
    for (word, line) in SAYS {
        let f = p.picker_says(word);
        assert!(words(&f).contains(line), "{word}: {}", words(&f));
        assert!(!f.has(SHEET), "{word}");
        if word != "cancelled" {
            assert!(!words(&p.press("b")).contains(line), "{word}: B closes it");
        }
    }
    // On the first start's "Your games" too.
    let mut p = card.play(None, &[ANDROID, NO_ACCESS, ONLINE]);
    p.until("the welcome", |f| f.has("Welcome to pocket-ui"));
    p.press("a");
    p.until("the sheet", |f| f.has(SHEET));
    assert_eq!(p.press("b").at, "setup:your games");
    for (word, line) in SAYS {
        let f = p.picker_says(word);
        assert!(f.at.starts_with("setup:your games") && words(&f).contains(line), "{word}: {} {}", f.at, words(&f));
        if word != "cancelled" {
            p.press("b");
        }
    }
    // Whole in every language, in large type on the smallest screen.
    let fonts = format!("{ROOT}/assets/fonts");
    let squash = |s: &str| s.split_whitespace().collect::<String>();
    for lang in pocket_ui::i18n::Lang::ALL {
        for (word, _) in SAYS {
            let shot = card.shot(&format!("android-files:trouble={word}"), "640x480", &[ANDROID, ("POCKETUI_LANG", lang.code()), ("POCKETUI_FONTS_DIR", &fonts), ("POCKETUI_TEXT_SIZE", "large")]);
            let title = pocket_ui::i18n::tr_in(lang, SHEET);
            assert!(squash(&shot).contains(&squash(&title)), "{lang:?} {word}: the sheet is drawn: {shot}");
        }
    }
}

/// Settings' import on a system that has no thread left: it says so and the page stays usable; A tries again.
#[test]
fn an_import_from_settings_that_cannot_start_says_so_and_can_be_tried_again() {
    let card = Card::empty();
    std::fs::write(card.path().join("roms/gb/Goodboy.gb"), vec![0u8; 32768]).unwrap();
    std::fs::write(card.path().join("roms/favourites.txt"), "gb/Goodboy.gb\n").unwrap();
    let mut p = card.play(Some(r#"{"onboarded":true,"seen_version":"9.9.9","theme":"shelf","motion":"off"}"#), &[ONLINE]);
    p.until("the shelf", |f| f.at.starts_with("shelf:"));
    std::fs::write(p.run.join("no-threads"), "").unwrap();
    let mut at = p.press("start").at;
    for _ in 0..8 {
        if at == "settings:list system" {
            break;
        }
        at = p.press("r1").at;
    }
    assert_eq!(at, "settings:list system");
    for row in ["Advanced", "Import existing library"] {
        p.open_row(row);
    }
    p.until("the import's rows", |f| f.has("Favourites (1)"));
    let f = p.press("a");
    assert!(words(&f).contains("The import couldn't start."), "{}", words(&f));
    let f = p.press("a");
    assert!(f.has("Favourites (1)") && !words(&f).contains("couldn't start"), "the page is back: {}", words(&f));
    std::fs::remove_file(p.run.join("no-threads")).unwrap();
    p.press("a");
    p.until("the import's result", |f| words(f).contains("Imported 1 favourite"));
}
