//! File sharing is named, and X offered for it, only where the device has it (`wifi::has_file_sharing`). BaseOS and the
//! TrimUI Brick's card ship no SMB server: the tile was gone there, but Add games, Copy your game files, the BIOS help, an
//! empty card, the quick settings, the Settings row and the Tour still sent players to a switch that fell back to off.
//! Read from what the screen paints (`POCKETUI_VISIBLE_TEXT`), with and without a server, connected or not, Normal and
//! Large text, in English and German; ROCKNIX and Android keep their words.
//!
//! A made-up `ip` and `systemctl` first in PATH stand in for the network and the server. Needs python3 for
//! scripts/wayland-stub.py on Linux without a compositor (as tests/fanless_pages.rs).
#![cfg(target_os = "linux")]

use std::path::{Path, PathBuf};
use std::process::Command;

include!("common/root.rs");

struct Stub {
    path: PathBuf,
    child: std::process::Child,
}

impl Drop for Stub {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// The handhelds: the card's start script says which (`POCKETUI_HOST`, `POCKETUI_DEVICE`).
#[derive(Clone, Copy, Debug, PartialEq)]
#[allow(dead_code)]
enum Host {
    BaseOs,
    Brick,
    Rocknix,
    Android,
}

/// One run of pocket-ui: where, with a server on the card, that server running, with an address, language, Large text.
#[derive(Clone, Copy, Debug)]
struct Run {
    host: Host,
    server: bool,
    on: bool,
    online: bool,
    lang: &'static str,
    large: bool,
}

struct Machine {
    dir: tempfile::TempDir,
    stub: Option<Stub>,
}

impl Machine {
    fn new() -> Machine {
        let dir = tempfile::tempdir().unwrap();
        let tmp = dir.path();
        for (name, body) in [
            ("online/ip", "#!/bin/sh\necho '3: wlan0    inet 192.0.2.23/24 brd 192.0.2.255 scope global wlan0'\n"),
            ("offline/ip", "#!/bin/sh\nexit 1\n"),
            ("on/systemctl", "#!/bin/sh\nexit 0\n"),
            ("off/systemctl", "#!/bin/sh\nexit 3\n"),
            ("server/usr/bin/smbd", "#!/bin/sh\n"),
        ] {
            let path = tmp.join(name);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(&path, body).unwrap();
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        std::fs::create_dir_all(tmp.join("no-server")).unwrap();
        // One Sega CD game without its BIOS, for the BIOS help.
        let roms = tmp.join("roms");
        std::fs::create_dir_all(roms.join("segacd")).unwrap();
        std::fs::write(roms.join("segacd/Made-up Quest.cue"), "FILE \"Made-up Quest.bin\" BINARY\n").unwrap();
        std::fs::write(roms.join("segacd/Made-up Quest.bin"), "x").unwrap();
        std::fs::write(
            tmp.join("es_systems.cfg"),
            format!("<systemList>\n  <system><name>segacd</name><fullname>Sega CD</fullname><path>{}</path><extension>.cue .chd</extension></system>\n</systemList>\n", roms.join("segacd").display()),
        )
        .unwrap();
        let stub = std::env::var_os("WAYLAND_DISPLAY").is_none_or(|w| w.is_empty()).then(|| {
            let path = tmp.join("wl");
            let child = Command::new("python3").args(["-I", &format!("{ROOT}/scripts/wayland-stub.py"), path.to_str().unwrap()]).spawn().expect("python3 for scripts/wayland-stub.py");
            let stub = Stub { path, child };
            test_clock::wait_for(|| stub.path.exists(), std::time::Duration::from_secs(2), "Wayland stub listening");
            stub
        });
        Machine { dir, stub }
    }

    /// The strings painted on `state`, in the order they were painted.
    fn painted(&self, run: Run, state: &str) -> Vec<String> {
        self.painted_with(run, state, &[])
    }

    /// `painted`, with more settings on top.
    fn painted_with(&self, run: Run, state: &str, more: &[(&str, &str)]) -> Vec<String> {
        static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let tmp = self.dir.path();
        let own = tmp.join(format!("run-{}", NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)));
        std::fs::create_dir_all(own.join("data")).unwrap();
        let (device, size) = match run.host {
            Host::BaseOs | Host::Rocknix => ("rg35xx-plus", "640x480"),
            Host::Brick => ("brick", "1024x768"),
            Host::Android => ("rp5", "1920x1080"),
        };
        let path = std::env::join_paths(
            [tmp.join(if run.online { "online" } else { "offline" }), tmp.join(if run.on { "on" } else { "off" })]
                .into_iter()
                .chain(std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default())),
        )
        .unwrap();
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_pocket-ui"));
        if let Some(s) = &self.stub {
            cmd.env("WAYLAND_DISPLAY", &s.path);
        }
        let out = cmd
            .args(["--snapshot", state, own.join("shot.png").to_str().unwrap()])
            .env("PATH", path)
            .env("POCKETUI_MOCK", "1")
            .env("POCKETUI_MOCK_NOW", FIXTURE_NOW)
            .env("POCKETUI_HOST", if run.host == Host::BaseOs { "baseos" } else { "" })
            .env("POCKETUI_BRICK_STANDALONE", if run.host == Host::Brick { "1" } else { "" })
            .env("POCKETUI_ANDROID_PROFILE", if run.host == Host::Android { "1" } else { "" })
            .env("POCKETUI_DEVICE", device)
            .env("POCKETUI_HW_ROOT", tmp.join(if run.server { "server" } else { "no-server" }))
            .env("POCKETUI_LANG", run.lang)
            .env("POCKETUI_TEXT_SIZE", if run.large { "large" } else { "normal" })
            .env("POCKETUI_SNAPSHOT_SIZE", size)
            .env("POCKETUI_VISIBLE_TEXT", own.join("seen.txt"))
            .env("POCKETUI_ES_SYSTEMS", tmp.join("es_systems.cfg"))
            .env("POCKETUI_DATA", own.join("data"))
            .envs(more.iter().copied())
            .output()
            .expect("run pocket-ui");
        assert!(out.status.success(), "{run:?} {state}: {}", String::from_utf8_lossy(&out.stderr));
        std::fs::read_to_string(own.join("seen.txt")).unwrap_or_default().lines().map(|l| l.trim().to_string()).collect()
    }
}

/// The pages that name file sharing where there is one, and what each says without (English, German; the words a player
/// needs to get on). `X`: the page has the X hint for it. The Settings row is one of the first five of Games.
struct Page {
    name: &'static str,
    states: &'static [&'static str],
    x: bool,
    without: [&'static [&'static str]; 2],
}

const PAGES: &[Page] = &[
    Page {
        name: "Add games",
        states: &["setup:games"],
        x: true,
        without: [
            &["One folder per system in roms.", "Copy games over Wi-Fi", "Press Y for From your phone. It also works in a computer's browser.", "Or copy them into Roms on the SD card."],
            &["Ein Ordner pro System in roms.", "Spiele per WLAN", "Y öffnet „Vom Handy“. Das geht auch im Browser am Computer.", "Oder kopiere sie in den Ordner Roms auf der SD-Karte."],
        ],
    },
    Page {
        name: "Copy your game files, from the browser",
        states: &["setup:ports:rx"],
        x: true,
        without: [
            &["into Roms/ports/", "on the SD card.", "Or send them over Wi-Fi with Settings › Connections › Web companion."],
            &["in Roms/ports/", "auf der SD-Karte.", "Oder schick sie über WLAN: Einstellungen › Verbindungen › Web-Begleiter."],
        ],
    },
    Page {
        name: "Copy your game files, instead of a start",
        states: &["port-files:off:sprout.zip", "port-files:on:sprout.zip"],
        x: false,
        without: [&["into Roms/ports/", "Web companion."], &["in Roms/ports/", "Web-Begleiter."]],
    },
    Page {
        name: "BIOS help",
        states: &["game-check:real:0:open"],
        x: false,
        without: [&["Copy them into Roms/bios on the SD card in your computer.", "Web companion."], &["Kopiere sie am Computer in Roms/bios auf der SD-Karte.", "Web-Begleiter."]],
    },
    Page {
        name: "Storage without games",
        states: &["storage:systems-empty"],
        x: false,
        without: [&["Add some in Settings › Games › Add games."], &["Füg welche hinzu: Einstellungen › Spiele › Spiele hinzufügen."]],
    },
    Page {
        name: "Quick settings, Wi-Fi",
        states: &["sys:quick:3"],
        x: false,
        without: [&["Press A to toggle Wi-Fi. Updates need Wi-Fi on."], &["A schaltet das WLAN. Updates brauchen WLAN."]],
    },
    Page {
        name: "Settings, the Add games row",
        states: &["settings:5:0", "settings:5:1", "settings:5:2", "settings:5:3", "settings:5:4"],
        x: false,
        without: [&["Where each system's games and BIOS files go."], &["Wohin die Spiele und BIOS-Dateien jedes Systems gehören."]],
    },
    Page {
        name: "Tour, Add games",
        states: &["tour:add_games"],
        x: false,
        without: [&["Add games lists the folders and BIOS files."], &["„Spiele hinzufügen“ zeigt die Ordner und BIOS-Dateien."]],
    },
];

/// Whether `text` names file sharing or an address of it, in English or German.
fn names_sharing(text: &str) -> bool {
    let text = text.to_lowercase();
    ["file sharing", "wi-fi sharing", "games-roms", "smb://", "dateifreigabe", "per wlan freigeben"].iter().any(|w| text.contains(w))
}

/// Every page of `runs`, eight at a time, `check(page, run, words, lines)` on each.
fn walk(machine: &Machine, runs: &[Run], check: impl Fn(&Page, Run, &str, &[String]) + Sync) {
    let jobs: Vec<(Run, &Page)> = runs.iter().flat_map(|r| PAGES.iter().map(move |p| (*r, p))).collect();
    let next = std::sync::atomic::AtomicUsize::new(0);
    std::thread::scope(|s| {
        for _ in 0..8 {
            s.spawn(|| {
                while let Some((run, page)) = jobs.get(next.fetch_add(1, std::sync::atomic::Ordering::Relaxed)) {
                    let lines: Vec<String> = page.states.iter().flat_map(|state| machine.painted(*run, state)).collect();
                    check(page, *run, &lines.join(" "), &lines);
                }
            });
        }
    });
}

/// Every combination of address, text size and language on `host`.
#[allow(dead_code)]
fn runs(host: Host, server: bool, on: bool) -> Vec<Run> {
    let mut out = Vec::new();
    for online in [true, false] {
        for large in [false, true] {
            for lang in ["en", "de"] {
                out.push(Run { host, server, on, online, lang, large });
            }
        }
    }
    out
}

#[cfg(feature = "brick")]
#[test]
fn cards_without_a_server_never_name_file_sharing() {
    let machine = Machine::new();
    let absent: Vec<Run> = [Host::BaseOs, Host::Brick].into_iter().flat_map(|h| runs(h, false, false)).collect();
    walk(&machine, &absent, |page, run, words, lines| {
        assert!(!names_sharing(words), "{} {run:?} names file sharing: {lines:?}", page.name);
        assert!(!lines.iter().any(|l| l == "X") || !page.x, "{} {run:?} has an X hint: {lines:?}", page.name);
        // What it says instead, whole: in the other language it would be a missing translation.
        for part in page.without[usize::from(run.lang == "de")] {
            assert!(words.contains(part), "{} {run:?} lacks {part:?}: {lines:?}", page.name);
        }
    });
    // The same pages with a server name it, and X switches it: the check above can see it.
    let present: Vec<Run> = [Host::BaseOs, Host::Brick].into_iter().flat_map(|h| runs(h, true, false)).filter(|r| r.online && !r.large).collect();
    walk(&machine, &present, |page, run, words, lines| {
        assert!(names_sharing(words), "{} {run:?} with a server: {lines:?}", page.name);
        assert!(!page.x || lines.iter().any(|l| l == "X"), "{} {run:?} with a server has X: {lines:?}", page.name);
    });
    for host in [Host::BaseOs, Host::Brick] {
        let on = machine.painted(Run { host, server: true, on: true, online: true, lang: "en", large: false }, "setup:games").join(" ");
        assert!(on.contains("smb://192.0.2.23/games-roms") && on.contains("Turn off file sharing"), "{host:?}: {on}");
    }
}

/// The right side of Add games is never empty: a way that works, connected or not, with the row of ways focused or not.
#[cfg(feature = "brick")]
#[test]
fn add_games_always_shows_a_way() {
    let machine = Machine::new();
    for host in [Host::BaseOs, Host::Brick] {
        for run in runs(host, false, false) {
            for state in ["setup:games", "setup:games:dddddddddddd"] {
                let words = machine.painted(run, state).join(" ");
                let (phone, card) = if run.lang == "de" { ("Vom Handy", "Roms auf der SD-Karte.") } else { ("From your phone", "Roms on the SD card.") };
                assert!(words.contains(phone) && words.contains(card), "{run:?} {state}: {words}");
            }
        }
    }
}

/// The panel's title, both sentences and the phone tile's line are whole in every language, text size and font: none ends
/// in "…" and no line is left out over the hint bar.
#[cfg(feature = "brick")]
#[test]
fn the_way_without_a_server_is_whole_in_every_language() {
    const LINES: [&str; 4] =
        ["Copy games over Wi-Fi", "Press Y for From your phone. It also works in a computer's browser.", "Or copy them into Roms on the SD card.", "Or a computer's browser, same Wi-Fi"];
    const LANGS: [&str; 10] = ["en", "de", "es", "fr", "it", "ja", "ko", "pt", "vi", "zh"];
    // Lines are broken where they fit, in Japanese and Chinese inside a sentence: compared without spaces.
    let tight = |s: &str| s.split_whitespace().collect::<String>();
    let machine = Machine::new();
    let mut jobs = Vec::new();
    for lang in LANGS {
        let table = std::fs::read_to_string(format!("{ROOT}/assets/i18n/{lang}.tsv")).unwrap_or_default();
        let wanted = LINES.map(|l| match table.lines().find_map(|row| row.strip_prefix(l)?.strip_prefix('\t')) {
            Some(own) => tight(own),
            None => {
                assert_eq!(lang, "en", "{l:?} has a {lang} line");
                tight(l)
            }
        });
        for (host, size) in [(Host::BaseOs, "640x480"), (Host::BaseOs, "720x720"), (Host::Brick, "1024x768")] {
            for large in [false, true] {
                for font in ["barlow", "retro"] {
                    jobs.push((Run { host, server: false, on: false, online: true, lang, large }, size, font, wanted.clone()));
                }
            }
        }
    }
    let next = std::sync::atomic::AtomicUsize::new(0);
    let cut = std::sync::Mutex::new(Vec::new());
    std::thread::scope(|s| {
        for _ in 0..8 {
            s.spawn(|| {
                while let Some((run, size, font, wanted)) = jobs.get(next.fetch_add(1, std::sync::atomic::Ordering::Relaxed)) {
                    let device = match *size {
                        "720x720" => "rgcubexx",
                        "640x480" => "rg35xx-plus",
                        _ => "brick",
                    };
                    let lines = machine.painted_with(*run, "setup:games", &[("POCKETUI_FONT", *font), ("POCKETUI_SNAPSHOT_SIZE", *size), ("POCKETUI_DEVICE", device)]);
                    let words = tight(&lines.concat());
                    let missing: Vec<&String> = wanted.iter().filter(|w| !words.contains(w.as_str())).collect();
                    if !missing.is_empty() {
                        cut.lock().unwrap().push(format!("{} {size} {font} large={}: {missing:?} in {lines:?}", run.lang, run.large));
                    }
                }
            });
        }
    });
    let cut = cut.into_inner().unwrap();
    assert!(cut.is_empty(), "{} of {} cut:\n{}", cut.len(), jobs.len(), cut.join("\n"));
}

/// ROCKNIX has its SMB server: every page keeps naming it, and X its hint.
#[test]
fn rocknix_keeps_file_sharing() {
    let machine = Machine::new();
    let runs: Vec<Run> = runs(Host::Rocknix, false, false).into_iter().filter(|r| r.online && !r.large).collect();
    walk(&machine, &runs, |page, run, words, lines| {
        assert!(names_sharing(words), "{} {run:?}: {lines:?}", page.name);
        assert!(!page.x || lines.iter().any(|l| l == "X"), "{} {run:?} has X: {lines:?}", page.name);
    });
    let off = machine.painted(runs[0], "setup:games").join(" ");
    for line in ["One folder per system in roms, or copy over Wi-Fi via file sharing.", "File sharing is off", "Press X to enable.", "Turn on file sharing", "From your phone"] {
        assert!(off.contains(line), "{line:?}: {off}");
    }
}

/// Android has no file sharing of ours and no phone page: its Add games names the ROMs folder and the folder picker.
#[test]
fn android_keeps_its_own_ways() {
    let machine = Machine::new();
    let run = Run { host: Host::Android, server: false, on: false, online: true, lang: "en", large: false };
    let lines = machine.painted(run, "setup:games");
    let words = lines.join(" ");
    for line in ["One folder per system in roms.", "Your games", "Drop your games in this device's ROMs folder", "Pick a folder…"] {
        assert!(words.contains(line), "{line:?}: {words}");
    }
    assert!(!names_sharing(&words) && !words.contains("Copy games over Wi-Fi") && !lines.iter().any(|l| l == "X" || l == "Y"), "{lines:?}");
}
