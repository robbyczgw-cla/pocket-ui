//! Small player-facing render journeys with a messy throwaway card, using the real application binary.
//! Assertions read the text recorded during rendering and the layout diagnostics, rather than private App fields.
//! No device, user library or external service is used.

#[path = "common/executable.rs"]
mod fixture_executable;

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

fn wayland(tmp: &Path) -> Option<Stub> {
    if !cfg!(target_os = "linux") || std::env::var_os("WAYLAND_DISPLAY").is_some_and(|w| !w.is_empty()) {
        return None;
    }
    let path = tmp.join("wayland-stub");
    let child = Command::new("python3")
        .args(["-I", &format!("{ROOT}/scripts/wayland-stub.py"), path.to_str().unwrap()])
        .spawn()
        .expect("python3 for scripts/wayland-stub.py");
    let stub = Stub { path, child };
    test_clock::wait_for(|| stub.path.exists(), std::time::Duration::from_secs(2), "Wayland stub listening");
    Some(stub)
}

/// Two systems: Game Boy and Sega CD, one game each.
fn library(dir: &Path) {
    let mut cfg = String::from("<?xml version=\"1.0\"?>\n<systemList>\n");
    for (id, name, exts, files) in [
        ("gb", "Game Boy", ".gb .zip", &["Tobu Tobu Girl (World).gb"][..]),
        (
            "segacd",
            "Sega CD",
            ".chd .cue .iso .m3u",
            &["Pocket CD Demo (USA).cue", "Pocket CD Demo (USA).bin"][..],
        ),
    ] {
        let folder = dir.join(id);
        std::fs::create_dir_all(&folder).unwrap();
        for f in files {
            let body = if f.ends_with(".cue") {
                "FILE \"Pocket CD Demo (USA).bin\" BINARY\n  TRACK 01 MODE1/2352\n    INDEX 01 00:00:00\n"
            } else {
                // Not empty: pocket-ui refuses to start a game file with nothing in it (`library_cache::empty_game`).
                "x"
            };
            std::fs::write(folder.join(f), body).unwrap();
        }
        cfg += &format!(
            "  <system><name>{id}</name><fullname>{name}</fullname><path>{}</path><extension>{exts}</extension><command>true</command></system>\n",
            folder.display()
        );
    }
    cfg += "</systemList>\n";
    std::fs::write(dir.join("es_systems.cfg"), cfg).unwrap();
}

/// One real application render, with a throwaway card and a transcript of painted text.
fn shot(tmp: &Path, stub: Option<&Stub>, state: &str, size: &str) -> String {
    let name = state.replace(':', "-");
    let data = tmp.join("data");
    std::fs::create_dir_all(&data).unwrap();
    let transcript = tmp.join(format!("{name}.tsv"));
    let png = tmp.join(format!("{name}.png"));
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_pocket-ui"));
    if let Some(stub) = stub {
        cmd.env("WAYLAND_DISPLAY", &stub.path);
    }
    let out = cmd
        .args(["--snapshot", state, png.to_str().unwrap()])
        .env("POCKETUI_MOCK", "1")
        .env("POCKETUI_LANG", "en")
        .env("POCKETUI_TEXT_SIZE", size)
        .env("POCKETUI_VISIBLE_TEXT", &transcript)
        .env("POCKETUI_TEXT_BOXES", tmp.join(format!("{name}.boxes")))
        .env("POCKETUI_DATA", data)
        .env("POCKETUI_ES_SYSTEMS", tmp.join("es_systems.cfg"))
        .output()
        .unwrap();
    assert!(out.status.success() && png.exists(), "{state}: status={}, png={}\nstderr: {}\nstdout: {}", out.status, png.exists(), String::from_utf8_lossy(&out.stderr), String::from_utf8_lossy(&out.stdout));
    std::fs::read_to_string(transcript).expect("the render must record its text")
}

struct Card {
    tmp: PathBuf,
    stub: Option<Stub>,
    _dir: tempfile::TempDir,
}
impl Card {
    fn new(name: &str) -> Self {
        let dir = tempfile::Builder::new().prefix(&format!("pocketui-journey-{name}-")).tempdir().unwrap();
        let tmp = dir.path().to_path_buf();
        library(&tmp);
        // Junk beside the ROMs must never become games.
        std::fs::write(tmp.join("gb/README.txt"), "not a game").unwrap();
        std::fs::write(tmp.join("gb/._Ghost.gb"), "Apple metadata").unwrap();
        let stub = wayland(&tmp);
        Self { tmp, stub, _dir: dir }
    }
    fn shot(&self, state: &str, size: &str) -> String {
        shot(&self.tmp, self.stub.as_ref(), state, size)
    }
}
impl Drop for Card {
    fn drop(&mut self) {
        self.stub.take();
        // The TempDir field removes everything after the Wayland child is stopped, also on panic.
    }
}

/// RG35XX Plus check 02.12.2026: an FBNeo rompack got its covers, but the shelf, its spines and the game card still
/// said "sf2ce", "kof98" and "Mslug". With the FBNeo list on the card (as the first online run leaves it), the shelf
/// and the card name each set by its title; the zip keeps its name.
#[test]
fn an_arcade_shelf_shows_street_fighter_not_sf2ce() {
    let dir = tempfile::Builder::new().prefix("pocketui-journey-arcade-").tempdir().unwrap();
    let tmp = dir.path().to_path_buf();
    let roms = tmp.join("fbneo");
    std::fs::create_dir_all(&roms).unwrap();
    for f in ["sf2ce.zip", "kof98.zip", "mslug.zip", "dino.zip", "mvsc.zip"] {
        std::fs::write(roms.join(f), "x").unwrap();
    }
    std::fs::write(
        tmp.join("es_systems.cfg"),
        format!(
            "<?xml version=\"1.0\"?>\n<systemList>\n  <system><name>fbneo</name><fullname>Final Burn Neo</fullname><path>{}</path><extension>.zip</extension><command>true</command></system>\n</systemList>\n",
            roms.display()
        ),
    )
    .unwrap();
    std::fs::create_dir_all(tmp.join("data/identify")).unwrap();
    std::fs::write(
        tmp.join("data/identify/FBNeo - Arcade Games.sets.tsv"),
        "dino\tCadillacs and Dinosaurs (World 930201)\n\
         kof98\tThe King of Fighters '98 - The Slugfest / King of Fighters '98 - Dream Match Never Ends (NGM-2420)\n\
         mslug\tMetal Slug - Super Vehicle-001\n\
         mvsc\tMarvel Vs. Capcom: Clash of Super Heroes (Euro 980123)\n\
         sf2ce\tStreet Fighter II': Champion Edition (World 920513)\n",
    )
    .unwrap();
    let stub = wayland(&tmp);
    // `shot` at a screen size (the H700 handhelds' 640x480 and 1280x720), Normal text.
    let render = |state: &str, size: &str| {
        let name = format!("{}-{size}", state.replace([':', ' '], "-"));
        let (transcript, png) = (tmp.join(format!("{name}.txt")), tmp.join(format!("{name}.png")));
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_pocket-ui"));
        if let Some(stub) = stub.as_ref() {
            cmd.env("WAYLAND_DISPLAY", &stub.path);
        }
        let out = cmd
            .args(["--snapshot", state, png.to_str().unwrap()])
            .env("POCKETUI_MOCK", "1")
            .env("POCKETUI_LANG", "en")
            .env("POCKETUI_SNAPSHOT_SIZE", size)
            .env("POCKETUI_VISIBLE_TEXT", &transcript)
            .env("POCKETUI_DATA", tmp.join("data"))
            .env("POCKETUI_ES_SYSTEMS", tmp.join("es_systems.cfg"))
            .output()
            .unwrap();
        assert!(out.status.success() && png.exists(), "{state} at {size}: {}", String::from_utf8_lossy(&out.stderr));
        std::fs::read_to_string(transcript).expect("the render must record its text")
    };
    for size in ["640x480", "1280x720"] {
        // In the order of the titles: Cadillacs, Marvel, Metal Slug, Street Fighter (selected), The King of Fighters.
        let shelf = render("shelf:fbneo:shelf:games:3", size);
        // The title may stand on two lines, the subtitle under it.
        let titled = |text: &str| text.lines().any(|l| l.starts_with("Street Fighter II'")) && text.contains("Champion Edition");
        assert!(titled(&shelf), "{size}: the shelf names the selected set:\n{shelf}");
        let card = render("curator:card:fbneo:street fighter", size);
        assert!(titled(&card), "{size}: the card's title:\n{card}");
        for text in [&shelf, &card] {
            for set in ["sf2ce", "Sf2ce", "kof98", "Mslug", "Dino"] {
                assert!(!text.lines().any(|l| l.trim() == set), "{size}: \"{set}\" still shown:\n{text}");
            }
        }
    }
    assert!(roms.join("sf2ce.zip").is_file(), "the file keeps its name");
}

/// A bench on the RG35XX Plus (14.11.2026) lit the owner's sleeping screen: every start, `--snapshot` too, turned a dark
/// backlight on and deleted its note (`Sleep::new` → `recover`). A snapshot or bench runs beside the real pocket-ui and
/// must leave the screen, its note and the device's sleep exactly as they were. Missed before because no snapshot test
/// had a backlight to touch: they all ran without one.
#[test]
fn a_snapshot_leaves_a_dark_screen_dark_and_its_note_in_place() {
    let card = Card::new("dark-screen");
    let light = card.tmp.join("backlight");
    std::fs::create_dir_all(&light).unwrap();
    std::fs::write(light.join("brightness"), "0").unwrap();
    std::fs::write(light.join("max_brightness"), "2047").unwrap();
    let note = card.tmp.join("brightness-note");
    std::fs::write(&note, "1124").unwrap();
    let png = card.tmp.join("home.png");
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_pocket-ui"));
    if let Some(stub) = card.stub.as_ref() {
        cmd.env("WAYLAND_DISPLAY", &stub.path);
    }
    let data = card.tmp.join("data");
    std::fs::create_dir_all(&data).unwrap();
    let out = cmd
        .args(["--snapshot", "home", png.to_str().unwrap()])
        .env("POCKETUI_MOCK", "1")
        .env("POCKETUI_DATA", &data)
        .env("POCKETUI_ES_SYSTEMS", card.tmp.join("es_systems.cfg"))
        .env("POCKETUI_BACKLIGHT", &light)
        .env("POCKETUI_DARK_FILE", &note)
        .output()
        .unwrap();
    assert!(out.status.success() && png.exists(), "stderr: {}", String::from_utf8_lossy(&out.stderr));
    assert_eq!(std::fs::read_to_string(light.join("brightness")).unwrap(), "0", "the screen stays dark: {}", String::from_utf8_lossy(&out.stdout));
    assert_eq!(std::fs::read_to_string(&note).ok().as_deref(), Some("1124"), "the dark screen's note stays");
}

/// Package 5 of native painting compared every state twice and found the Load page saying slot 1 in one run and 3 in the
/// next, the Cheats page one cheat or two: all snapshots kept their made-up states and cheat files in one shared
/// `pocketui-snapshot` folder, and four running side by side deleted each other's. Each snapshot has its own folder now,
/// gone when it is done. Missed before because the checks ran one snapshot at a time.
#[test]
fn snapshots_side_by_side_each_keep_their_own_made_up_saves() {
    let card = Card::new("snapshot-tmp");
    let tmpdir = card.tmp.join("tmpdir");
    std::fs::create_dir_all(&tmpdir).unwrap();
    let run = |i: usize, state: &str| {
        let data = card.tmp.join(format!("data-{i}"));
        std::fs::create_dir_all(&data).unwrap();
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_pocket-ui"));
        if let Some(stub) = card.stub.as_ref() {
            cmd.env("WAYLAND_DISPLAY", &stub.path);
        }
        cmd.args(["--snapshot", state, card.tmp.join(format!("{i}.png")).to_str().unwrap()])
            .env("POCKETUI_MOCK", "1")
            .env("POCKETUI_LANG", "en")
            .env("TMPDIR", &tmpdir)
            .env("POCKETUI_VISIBLE_TEXT", card.tmp.join(format!("{i}.txt")))
            .env("POCKETUI_DATA", &data)
            .env("POCKETUI_ES_SYSTEMS", card.tmp.join("es_systems.cfg"))
            .spawn()
            .unwrap()
    };
    let states = ["slot-empty", "slot-save", "cheats-more", "slot-undo"];
    let children: Vec<_> = (0..12).map(|i| run(i, states[i % states.len()])).collect();
    for mut child in children {
        assert!(child.wait().unwrap().success());
    }
    for i in 0..12 {
        let text = std::fs::read_to_string(card.tmp.join(format!("{i}.txt"))).unwrap();
        let first = std::fs::read_to_string(card.tmp.join(format!("{}.txt", i % states.len()))).unwrap();
        assert_eq!(text, first, "{}: the same page every time", states[i % states.len()]);
    }
    let slot_empty = std::fs::read_to_string(card.tmp.join("0.txt")).unwrap();
    assert!(slot_empty.contains("No save in slot 4 yet"), "slot-empty is slot 4: {slot_empty}");
    let left: Vec<_> = std::fs::read_dir(&tmpdir).unwrap().flatten().map(|e| e.file_name()).filter(|n| n.to_string_lossy().starts_with("pocketui-snapshot")).collect();
    assert!(left.is_empty(), "each snapshot removes its own folder: {left:?}");
}

/// New-player walk 2026-11-02: the list of recent games had five names. The button, the screen and the pause menu's hint say
/// one: Recent games.
#[test]
fn the_list_of_recent_games_has_one_name() {
    let card = Card::new("recent-games");
    for size in ["normal", "large"] {
        let switcher = card.shot("switcher", size);
        assert!(switcher.contains("Recent games"), "{size}: {switcher}");
        assert!(!switcher.contains("Recently played") && !switcher.contains("Switch game"), "{size}: {switcher}");
        // The pause menu's SELECT hint is the first to go where the bar is full (Large text: START stays, `kit::top_hints`).
        let pause = card.shot("menu:pocket-core", size);
        assert!(size == "large" || pause.contains("Recent games"), "{size}: the pause menu's SELECT hint: {pause}");
        assert!(!pause.contains("Games\n") || pause.contains("Recent games"), "{size}: {pause}");
    }
}

/// New-player walk 2026-11-02: the pause menu had two ways to the quick settings (a row and START), and its Options pages
/// did not say where you were.
#[test]
fn the_pause_menu_has_one_way_to_the_quick_settings_and_its_options_pages_have_titles() {
    let card = Card::new("pause-options");
    for size in ["normal", "large"] {
        let main = card.shot("menu:pocket-core", size);
        assert_eq!(main.matches("Quick settings").count(), 1, "{size}: START's hint is the one way: {main}");
        for (state, title) in [
            ("options", "Options"),
            ("picture", "Options \u{203a} Picture"),
            ("extras", "Options \u{203a} Speed, rumble, fan"),
            ("shortcuts", "Options \u{203a} Shortcuts"),
        ] {
            let page = card.shot(state, size);
            assert!(page.lines().any(|l| l.trim() == title), "{size} {state}: the title {title:?}: {page}");
        }
    }
}

/// Taste pass 2026-11-04: Zoom is a niche help and sat right above Save & quit in every pocket-core game. The pause menu's main
/// page lists it only for a player who asked (Big text, or Settings → Playing → Zoom in the pause menu); everyone can
/// reach it under Options.
#[test]
fn zoom_is_under_options_and_on_the_main_page_only_for_whoever_asked() {
    let card = Card::new("zoom-place");
    let data = card.tmp.join("data");
    std::fs::create_dir_all(&data).unwrap();
    let rows = |text: &str| text.lines().any(|l| l.trim() == "Zoom");
    // (settings.json, text size, whether the main page lists Zoom)
    for (json, size, listed) in [
        (r#"{"onboarded":true}"#, "normal", false),
        (r#"{"onboarded":true,"zoom_in_pause":true}"#, "normal", true),
        // Big text is Large text and a Motion that isn't Full: either half alone is not it.
        (r#"{"onboarded":true,"motion":"reduced"}"#, "normal", false),
        (r#"{"onboarded":true}"#, "large", false),
        (r#"{"onboarded":true,"motion":"reduced"}"#, "large", true),
    ] {
        std::fs::write(data.join("settings.json"), json).unwrap();
        let main = card.shot("menu:pocket-core", size);
        assert_eq!(rows(&main), listed, "{json} at {size}: the main page: {main}");
        let options = card.shot("options", size);
        assert!(rows(&options), "{json} at {size}: Zoom is always a row of Options: {options}");
    }
    // Its shortcut is a row of Options → Shortcuts, off until chosen.
    let shortcuts = card.shot("shortcuts", "normal");
    assert!(shortcuts.contains("Zoom") && shortcuts.contains("Off"), "{shortcuts}");
}

/// The first start's profile "Simple" was neither simple nor the same as skipping once changed later: it is The shelf, with a
/// line of what it gets, and from Help & tools it says what it sets back.
#[test]
fn the_default_profile_is_the_shelf_and_says_what_picking_it_later_does() {
    let card = Card::new("profile-shelf");
    for size in ["normal", "large"] {
        let first = card.shot("setup:play", size);
        assert!(first.contains("The shelf") && first.contains("Clean shelf, ready out of the box."), "{size}: {first}");
        assert!(!first.contains("Simple") && !first.contains("Resets every extra"), "{size}: the first start: nothing to set back yet: {first}");
        let later = card.shot("setup:play-later", size);
        assert!(later.contains("The shelf") && later.contains("Resets every extra") && later.contains("On start"), "{size}: {later}");
        assert!(!later.contains("Simple"), "{size}: {later}");
    }
}

#[test]
fn a_typo_still_finds_the_game() {
    let card = Card::new("typo");
    let text = card.shot("search:results:tobu tobu gril", "normal");
    assert!(text.contains("Tobu Tobu Girl"), "{text}");
}

/// The Remote access page's second explanation line wraps at Large text: as one line it ran off
/// the right edge (Mini V2, English; monkey run 2026-10-31 seed 102, TEXT E).
#[test]
fn remote_access_explains_itself_inside_the_screen_at_large_text() {
    let card = Card::new("remote-large");
    let text = card.shot("setup:remote", "large");
    let one_line = text.split_whitespace().collect::<Vec<_>>().join(" ");
    assert!(one_line.contains("until you turn it off or the Pocket restarts"), "{text}");
    let boxes = std::fs::read_to_string(card.tmp.join("setup-remote.boxes")).unwrap();
    assert!(boxes.is_empty(), "remote access text clipped or overlapping: {boxes}");
}

/// A notice card and the small toast at the same time: the toast goes below the card instead of
/// garbling its first line (monkey run 2026-10-30, TEXT O on nearly every long run).
#[test]
fn a_toast_under_a_notice_does_not_overlap_it() {
    let card = Card::new("notice-toast");
    let text = card.shot("notice:empty:toast", "large");
    assert!(text.contains("Added to Favourites"), "{text}");
    let boxes = std::fs::read_to_string(card.tmp.join("notice-empty-toast.boxes")).unwrap();
    assert!(boxes.is_empty(), "toast and notice overlap: {boxes}");
}

/// Settings › System › Battery on an R36S (RK817 power chip): X asks before the battery reading is reset, B keeps
/// everything, and a chip that doesn't take the reset (here: none, on the host) is said on the sheet with the Pocket
/// left on. Without the chip the page offers nothing of it. 0.7.0 report: 0% on a full R36S battery, no way out.
#[test]
fn the_battery_reading_reset_asks_first_and_only_where_the_chip_is() {
    let card = Card::new("battery-reset");
    let plain = card.shot("battery:keys=x", "normal");
    assert!(!plain.contains("Reset reading") && !plain.contains("Reset the battery reading?"), "no chip, no reset: {plain}");

    let page = card.shot("battery:reset", "normal");
    assert!(page.contains("Reset reading") && page.contains("Hours"), "the hint on an RK817 device: {page}");
    assert!(!page.contains("Reset the battery reading?"), "{page}");

    let ask = card.shot("battery:reset:keys=x", "normal");
    for words in ["Reset the battery reading?", "0% while the battery", "switches off", "full once", "Reset and switch off", "Keep"] {
        assert!(ask.contains(words), "the question says {words:?}: {ask}");
    }

    let kept = card.shot("battery:reset:keys=xb", "normal");
    assert!(!kept.contains("Reset the battery reading?") && kept.contains("Reset reading"), "B keeps everything: {kept}");

    let failed = card.shot("battery:reset:keys=xa", "normal");
    assert!(failed.contains("The battery reading was not reset") && failed.contains("stays on"), "{failed}");
    assert!(!failed.contains("Switching off"), "no switch-off when the chip did not take it: {failed}");
}

/// The card names the system and that the BIOS comes from the player's console; the files by name are in Game check,
/// where A goes (before the fix, file names made the card four to six lines at 640x480). The notice's own hint
/// bar says it (0.9 A2: "A Check closely", "SELECT More about this", "B Close"), not a sentence on the card.
#[test]
fn missing_bios_names_the_system_and_leads_to_game_check() {
    let card = Card::new("bios");
    let text = card.shot("notice:bios-segacd", "normal");
    let flat = text.split_whitespace().collect::<Vec<_>>().join(" ");
    assert!(flat.contains("Sega CD needs a BIOS file from your own console"), "{text}");
    for key in ["Check closely", "More about this", "Close"] {
        assert!(text.lines().any(|l| l == key), "the notice's bar has {key}: {text}");
    }
    assert!(!flat.contains("Press A to check it"), "the keys are on the bar, not a line of the card: {text}");
}

#[test]
fn large_text_keeps_search_readable() {
    let card = Card::new("large");
    let text = card.shot("search:results:tobu", "large");
    assert!(text.contains("Tobu Tobu Girl"), "{text}");
    let boxes = std::fs::read_to_string(card.tmp.join("search-results-tobu.boxes")).unwrap();
    assert!(boxes.is_empty(), "Large text overlaps or leaves its room: {boxes}");
}

/// Settings → Games → RomM says something plain in every state, never an empty panel: not paired, paired without a list
/// yet, a server with no game for this Pocket, each failure, and the pairing screen with its code.
#[test]
fn romm_says_what_is_going_on_in_every_state() {
    let card = Card::new("romm-states");
    for (state, wanted) in [
        ("romm", &["Not paired", "RomM is a self-hosted game server", "Not set"][..]),
        ("romm:paired", &["Paired as sam", "214 games in 9 systems", "Read 5 min ago", "12 more are for systems", "download on first launch"]),
        ("romm:nolist", &["The list of games hasn't been read yet."]),
        ("romm:empty", &["RomM has no games for the systems this Pocket plays.", "7 more are for systems"]),
        ("romm:error", &["Something went wrong", "Can't reach your RomM server. Check Wi-Fi and that the server is on."]),
        ("romm:notool", &["This system has no secure download tool, so RomM can't connect."]),
        ("romm:noname", &["That name wasn't found on your network. Try the server's IP address."]),
        ("romm:certificate", &["Your server's certificate isn't trusted here. Check the clock, or use a trusted certificate."]),
        ("romm:signedout", &["RomM doesn't accept this Pocket any more"]),
        ("romm:old", &["older than 5.0", "Pair with a code"]),
        ("romm:code", &["M9JXERPY", "Waiting for approval", "Open the camera on your phone."]),
        ("romm:pairing", &["Asking RomM for a code"]),
        ("romm:unpair", &["Press A again to unpair", "Unlinks this server."]),
        ("romm:big", &["Show games", "All (12345)", "Box art for", "Downloaded games", "so box art comes only for the ones on this Pocket", "Delete art of other games", "1.2 GB"]),
        ("romm:free", &["Press A again to delete", "Delete 1.2 GB of pictures?", "10400 RomM games", "Your own covers stay"]),
        ("romm:downloaded", &["Downloaded (87)", "Only games on this Pocket are on the shelf."]),
        ("romm:saves", &["Sync saves", "On", "Saves synced 10 min ago", "sync with every Pocket paired"]),
        ("romm:savesoff", &["Sync saves", "Off"]),
        ("romm:saveswait", &["2 saves will go to RomM with the next sync."]),
        ("romm:savesread", &["Pair again", "Pair again by QR code to sync saves"]),
        ("romm:states", &["Sync Continue states", "On", "Syncs pocket-ui Continue states for the same core only."]),
        ("romm:statesoff", &["Sync Continue states", "Off", "Off: only in-game saves sync."]),
        ("romm:justpaired", &["Saves sync with RomM after you play. Switch it off above anytime."]),
        ("romm:bios", &["Download BIOS files", "Gets missing BIOS files from RomM", "never replaced"]),
        ("romm:biosbusy", &["Downloading BIOS files", "2 / 5"]),
        ("romm:biosdone", &["3 BIOS files downloaded."]),
        ("romm:biosall", &["All BIOS files are already on this Pocket."]),
        ("romm:biosnone", &["RomM has no BIOS files for the systems this Pocket plays."]),
        ("romm:biosread", &["Pair again", "This pairing can't download BIOS files. Pair again by QR code to allow it."]),
    ] {
        let text = card.shot(state, "normal");
        for w in wanted {
            assert!(text.contains(w), "{state}: {w:?} missing in\n{text}");
        }
        assert!(!text.contains("rmm_") && !text.contains("token:"), "{state}: no token on screen: {text}");
    }
}

#[test]
fn offline_tailscale_stays_calm_before_asking_for_credentials() {
    let card = Card::new("tailscale-offline");
    let text = card.shot("tailscale:offline-note", "normal");
    assert!(text.contains("No network yet"), "{text}");
    assert!(text.contains("Connect to Wi-Fi"), "{text}");
    assert!(!text.contains("Timed out") && !text.contains("login.tailscale.com"), "{text}");
}

#[test]
#[ignore = "timing tier: scripts/test-timing.sh (serial)"]
fn timing_offline_achievements_stays_calm_before_asking_for_credentials() {
    let card = Card::new("achievements-offline");
    let text = card.shot("achievements:offline", "normal");
    assert!(text.contains("Connect to Wi-Fi first"), "{text}");
    assert!(!text.contains("Password") && !text.contains("Timed out"), "{text}");
}

#[cfg(target_os = "linux")]
mod fifo {
    use super::*;
    use std::io::Write;
    use std::os::fd::FromRawFd;
    use std::time::{Duration, Instant};

    #[test]
    fn a_bad_system_is_reported_on_home_even_with_continue_and_a_cached_library() {
        for cached in [false, true] {
            let mut ui = Driver::start(&format!("system-list-{cached}"), true, |tmp, _| {
                let cfg = tmp.join("es_systems.cfg");
                let xml = std::fs::read_to_string(&cfg).unwrap().replace("Game Boy</fullname>", "Game & Watch</fullname>")
                    .replace("</systemList>", "<system><name>broken</name><fullname>Broken</wrong></system></systemList>");
                std::fs::write(&cfg, xml).unwrap();
                std::fs::write(tmp.join("data/recents.json"), serde_json::to_vec(&serde_json::json!([
                    {"system":"gb", "name":"Tobu Tobu Girl", "path":tmp.join("gb/Tobu Tobu Girl (World).gb"), "last_played":pocket_ui::recents::now_secs(), "play_secs":50}
                ])).unwrap()).unwrap();
                let systems = pocket_ui::library::load(&cfg).unwrap();
                assert_eq!(systems.len(), 2, "both good systems stay");
                if cached {
                    pocket_ui::library_cache::write(&tmp.join("data"), &pocket_ui::library_cache::Key::now(&cfg).unwrap(), &systems).unwrap();
                }
            });
            let shown = ui.sees("Some systems couldn't be read.");
            assert!(shown.contains("Continue"), "the warning also reaches Home with Continue: {shown}");
            assert!(shown.lines().collect::<Vec<_>>().join(" ").contains("Game check says why."), "{shown}");
            ui.send("b\nstart");
            ui.wait(|d| {
                d.frame();
                std::fs::read_to_string(d.card.tmp.join("ui.status")).unwrap_or_default().contains("place=settings:")
            });
            // Both the 0.4.x categories and the newer tabbed Settings reach the same Game check.
            let groups = std::fs::read_to_string(ui.card.tmp.join("ui.status")).unwrap().contains("place=settings:Groups");
            ui.send(if groups { "down\ndown\ndown\ndown\na" } else { "r1\nr1\nr1\nr1" });
            ui.sees("Add games");
            ui.send("down\ndown\ndown\ndown\na");
            ui.sees("Folders that can't be read");
            ui.send("a");
            ui.sees("broken");
            ui.send("a");
            let detail = ui.sees("One system was left out");
            assert!(detail.contains("es_systems.cfg"), "the detail names the file to repair: {detail}");
        }
    }

    /// A card whose system list can't be read at all (never a gap on Home, never silence): games in the standard folders
    /// still show and a notice says why; with no standard folder the empty page says it, and Game check names the file.
    #[test]
    fn an_unreadable_system_list_is_said_on_home_and_the_standard_folders_still_show() {
        for (broken, standard_folders) in [("<systemList><system><name>gb", true), ("", true), ("<systemList></systemList>", false)] {
            let label = format!("{broken:?} standard={standard_folders}");
            let mut ui = Driver::start("system-list-gone", true, |tmp, cmd| {
                let cfg = tmp.join("es_systems.cfg");
                if broken.is_empty() { std::fs::remove_file(&cfg).unwrap(); } else { std::fs::write(&cfg, broken).unwrap(); }
                let roms = if standard_folders { tmp.to_path_buf() } else { tmp.join("no-standard-folders") };
                std::fs::create_dir_all(&roms).unwrap();
                cmd.env("POCKETUI_BUILT_IN_ROMS", roms);
            });
            let shown = ui.sees("can't be read");
            let flat = shown.lines().collect::<Vec<_>>().join(" ");
            assert!(flat.contains("using defaults") || flat.contains("System list can't be read"), "{label}: Home says the list is the problem: {shown}");
            if standard_folders {
                assert!(flat.contains("Game Boy") || flat.contains("Tobu Tobu Girl"), "{label}: the games in their standard folders are on the shelf: {shown}");
            } else {
                // The note is closed (the press goes on to Home's page: B is "Look around"); the empty page under it, the starter
                // pack's or the look's own, says it again in its own place.
                ui.send("b");
                let shown = ui.wait_frame(|t| !t.lines().any(|l| l == "More about this") && t.contains("using defaults"));
                assert!(shown.lines().collect::<Vec<_>>().join(" ").contains("Settings › Games › Game check"), "{label}: an empty Home names its cause: {shown}");
            }
            ui.send("b\nstart");
            ui.wait(|d| {
                d.frame();
                std::fs::read_to_string(d.card.tmp.join("ui.status")).unwrap_or_default().contains("place=settings:")
            });
            let groups = std::fs::read_to_string(ui.card.tmp.join("ui.status")).unwrap().contains("place=settings:Groups");
            ui.send(if groups { "down\ndown\ndown\ndown\na" } else { "r1\nr1\nr1\nr1" });
            ui.sees("Add games");
            ui.send("down\ndown\ndown\ndown\na");
            let report = ui.sees("Folders that can't be read");
            assert!(!report.contains("All good"), "{label}: Game check must not say All good: {report}");
            // The group lists the file; its detail says what happened and what to do.
            ui.send("a");
            ui.sees("es_systems.cfg");
            ui.send("a");
            let detail = ui.wait_frame(|t| t.contains("built-in list"));
            let flat = detail.lines().collect::<Vec<_>>().join(" ");
            assert!(flat.contains("fix this file"), "{label}: the detail says what to do: {detail}");
        }
    }

    /// A settings file that can't be read (no backup) is said at the start, not a silent reset.
    #[test]
    fn unreadable_settings_are_said_at_the_start() {
        let mut ui = Driver::start("settings-damaged", true, |tmp, _| std::fs::write(tmp.join("data/settings.json"), "{\"theme\": \"ca").unwrap());
        let shown = ui.sees("Couldn't read your settings file");
        assert!(shown.lines().collect::<Vec<_>>().join(" ").contains("loaded defaults"), "{shown}");
    }

    /// With Favourites first on, starring or unstarring a game on a console shelf reorders the shelf
    /// while keeping focus on that same game (not shifting onto its neighbour).
    #[test]
    fn favourites_first_starring_and_unstarring_keeps_focus_on_the_same_game() {
        let mut ui = Driver::start("favourites-first-focus", true, |tmp, _| {
            let folder = tmp.join("gb");
            let _ = std::fs::remove_file(folder.join("Tobu Tobu Girl (World).gb"));
            std::fs::write(folder.join("Alpha Quest.gb"), "x").unwrap();
            std::fs::write(folder.join("Zelda Mock.gb"), "x").unwrap();
            std::fs::write(
                tmp.join("data/settings.json"),
                r#"{"onboarded":true,"seen_version":"9.9.9","motion":"off","art":"off","theme":"split","favourites_first":true}"#,
            )
            .unwrap();
        });
        ui.sees("Game Boy");
        ui.send("a");
        let before = ui.sees("Zelda Mock");
        assert!(before.find("Alpha Quest").unwrap() < before.find("Zelda Mock").unwrap(), "starts A to Z: {before}");

        // Move to Zelda Mock and star it: Zelda moves to the front AND stays selected.
        ui.send("down");
        ui.send("y");
        let starred = ui.sees("Added to Favourites");
        assert!(starred.find("Zelda Mock").unwrap() < starred.find("Alpha Quest").unwrap(), "Zelda moves to front: {starred}");
        ui.wait(|d| {
            let favs = std::fs::read_to_string(d.card.tmp.join("data/favorites.json")).unwrap_or_default();
            favs.contains("Zelda Mock") && !favs.contains("Alpha Quest")
        });

        // Pressing Y again without moving must unstar Zelda Mock (not star Alpha Quest).
        ui.send("y");
        let unstarred = ui.sees("Removed from Favourites");
        assert!(unstarred.find("Alpha Quest").unwrap() < unstarred.find("Zelda Mock").unwrap(), "Zelda returns to A to Z: {unstarred}");
        ui.wait(|d| {
            let favs = std::fs::read_to_string(d.card.tmp.join("data/favorites.json")).unwrap_or_default();
            !favs.contains("Zelda Mock") && !favs.contains("Alpha Quest")
        });

        // Pressing Y a third time proves focus stayed on Zelda Mock after unstarring too.
        ui.send("y");
        ui.sees("Added to Favourites");
        ui.wait(|d| {
            let favs = std::fs::read_to_string(d.card.tmp.join("data/favorites.json")).unwrap_or_default();
            favs.contains("Zelda Mock") && !favs.contains("Alpha Quest")
        });
    }

    const REPLACING: [(bool, &str, &str); 2] =
        [(false, "Restore this backup?", "Backing up now, then restoring"), (true, "Reset pocket-ui's settings?", "Backing up, then resetting")];

    fn starred(ui: &Driver, game: &str) -> bool {
        pocket_ui::favorites::Favorites::load(&ui.card.tmp.join("data")).contains(&ui.card.tmp.join(format!("gb/{game}.gb")))
    }

    /// The star and the note on Zelda Mock and the mono sound: what the player has now, and the older backup doesn't.
    fn has_it_all(ui: &Driver) -> (bool, String, bool) {
        let data = ui.card.tmp.join("data");
        let zelda = pocket_ui::library_meta::LibraryMeta::load(&data).get(&ui.card.tmp.join("gb/Zelda Mock.gb"));
        (starred(ui, "Zelda Mock"), zelda.note, pocket_ui::settings::mono_audio(&data))
    }

    /// Two games, a backup from before the player starred and noted one of them and changed a setting, and the page open on it
    /// (or on Reset).
    fn backup_card(name: &str, reset: bool) -> Driver {
        let mut ui = Driver::start(name, true, |tmp, cmd| {
            let data = tmp.join("data");
            let _ = std::fs::remove_file(tmp.join("gb/Tobu Tobu Girl (World).gb"));
            for game in ["Alpha Quest", "Zelda Mock"] {
                std::fs::write(tmp.join(format!("gb/{game}.gb")), "x").unwrap();
            }
            let settings = |more: &str| std::fs::write(data.join("settings.json"), format!(r#"{{"onboarded":true,"seen_version":"9.9.9","motion":"off","art":"off","theme":"split","favourites_first":true{more}}}"#)).unwrap();
            settings("");
            pocket_ui::backup::create(&data, &tmp.join("backups"), pocket_ui::backup::Reason::Manual, 1_792_487_100, "1.0.0").unwrap();
            settings(r#","mono_audio":true"#);
            let zelda = tmp.join("gb/Zelda Mock.gb");
            assert!(pocket_ui::favorites::Favorites::load(&data).toggle("gb", "Zelda Mock", &zelda).unwrap());
            pocket_ui::library_meta::LibraryMeta::load(&data).set_note(&zelda, "third dungeon").unwrap();
            assert!(pocket_ui::fsutil::settle());
            cmd.env("POCKETUI_NAV_PROBE", tmp.join("nav.txt"));
        });
        assert_eq!(has_it_all(&ui), (true, "third dungeon".into(), true));
        ui.sees("Game Boy");
        backup_page(&mut ui, reset);
        ui
    }

    /// The page opened, on Reset or on the newest backup.
    fn backup_page(ui: &mut Driver, reset: bool) {
        ui.send("page backup");
        ui.sees(" KB");
        ui.send(if reset { "down\ndown" } else { "down\ndown\ndown" });
    }

    /// The next restore or reset stops between the backup it made and its first change.
    fn hold_next(ui: &Driver) {
        let pipe = std::ffi::CString::new(ui.card.tmp.join("backup-hold").to_str().unwrap()).unwrap();
        assert_eq!(unsafe { libc::mkfifo(pipe.as_ptr(), 0o600) }, 0);
    }

    fn held(ui: &Driver) -> usize {
        std::fs::read_to_string(ui.card.tmp.join("backup-held")).unwrap_or_default().lines().count()
    }

    fn let_go(ui: &mut Driver) {
        let path = ui.card.tmp.join("backup-hold");
        let pipe = std::ffi::CString::new(path.to_str().unwrap()).unwrap();
        let mut fd = -1;
        ui.wait(|_| {
            fd = unsafe { libc::open(pipe.as_ptr(), libc::O_WRONLY | libc::O_NONBLOCK | libc::O_CLOEXEC) };
            fd >= 0
        });
        std::fs::remove_file(path).unwrap();
        drop(unsafe { std::fs::File::from_raw_fd(fd) });
    }

    /// pocket-ui ends by itself, asking its launcher for a new start, after exactly one job.
    fn starts_again(ui: &mut Driver, at: &str) {
        let until = Instant::now() + test_clock::timeout(Duration::from_secs(30));
        let ended = loop {
            if let Some(status) = ui.child.try_wait().unwrap() {
                break status;
            }
            assert!(Instant::now() < until, "{at}: no new start: {}", ui.log());
            std::thread::sleep(Duration::from_millis(5));
        };
        let log = ui.log();
        assert_eq!(ended.code(), Some(pocket_ui::update::RESTART_CODE), "{at}: {log}");
        assert_eq!(log.matches("backup: Restored(").count() + log.matches("backup: Reset(").count(), 1, "{at}: {log}");
    }

    fn backups(ui: &Driver) -> usize {
        std::fs::read_dir(ui.card.tmp.join("backups")).unwrap().count()
    }

    /// What a browser hears that stars Alpha Quest now.
    fn web_star(ui: &mut Driver) -> String {
        let answer = ui.card.tmp.join("web-answer");
        let _ = std::fs::remove_file(&answer);
        let game = ui.card.tmp.join("gb/Alpha Quest.gb");
        ui.send(&format!("page web-star:gb:{}", game.display()));
        ui.written("web-answer")
    }

    /// Restore and Reset between the backup they make and their first change, on a slow card: no button and no tap leaves the
    /// page or starts a second one, and no star, from here or a browser, is taken that the new start would lose. Then
    /// pocket-ui starts again by itself with the older state, and the backup made before brings everything back.
    #[test]
    fn restore_guard_holds_the_pocket_until_it_starts_again() {
        for (reset, question, busy) in REPLACING {
            let mut ui = backup_card(&format!("restore-guard-{reset}"), reset);
            ui.send("a");
            ui.sees(question);
            // B takes the question back; the page stays.
            ui.send("b");
            ui.wait_frame(|t| !t.contains(question));
            let (page, back) = (place_of(&ui), text_place(&mut ui, "Back"));
            hold_next(&ui);
            ui.send("a");
            ui.sees(question);
            ui.send("a");
            ui.wait(|d| held(d) == 1);
            let files = ["favorites.json", "library.json", "settings.json"].map(|f| ui.card.tmp.join("data").join(f));
            let was = files.each_ref().map(|f| std::fs::read(f).unwrap());

            let tap = format!("tap {back}");
            for press in ["b", "home", "start", "a", tap.as_str(), "select", "selecthold", "x", "y", "up", "b\nb\nb\na\ny"] {
                ui.send(press);
                let shown = ui.frame();
                assert!(shown.contains(busy), "{press:?} left the page: {shown}");
                assert!(!shown.lines().any(|l| l == "Back"), "a hint for a B that does nothing: {shown}");
                assert_eq!(place_of(&ui), page, "{press:?}");
            }
            // The power key's menu still comes, and goes.
            ui.send("powermenu");
            ui.sees("Power off");
            ui.send("b");
            let shown = ui.wait_frame(|t| !t.contains("Power off"));
            assert!(shown.contains(busy), "{shown}");
            assert!(files.each_ref().map(|f| std::fs::read(f).unwrap()) == was, "something was saved that no backup has");
            let heard = web_star(&mut ui);
            assert_eq!((held(&ui), backups(&ui)), (1, 2), "one job, one backup before it");

            let_go(&mut ui);
            starts_again(&mut ui, busy);
            assert_eq!(has_it_all(&ui), if reset { (true, "third dungeon".into(), false) } else { (false, String::new(), false) });
            let refused = "Err(\"Something is still busy. Please try again in a moment.\")\n";
            assert_eq!((heard.as_str(), starred(&ui, "Alpha Quest")), (refused, false), "what the browser heard, and its star after the new start");
            assert_eq!(backups(&ui), 2);

            // The new start shows it, and takes the way back.
            let probe = |tmp: &Path, cmd: &mut Command| {
                cmd.env("POCKETUI_NAV_PROBE", tmp.join("nav.txt"));
            };
            ui.restart(probe);
            let home = ui.sees("Game Boy");
            assert_eq!(home.contains("Favourites"), reset, "the shelf of the star: {home}");
            backup_page(&mut ui, false);
            ui.sees(if reset { "Before reset" } else { "Before restore" });
            ui.send("a");
            ui.sees("Restore this backup?");
            ui.send("a");
            starts_again(&mut ui, "the way back");
            assert_eq!(has_it_all(&ui), (true, "third dungeon".into(), true));
            ui.restart(probe);
            ui.sees("Favourites");
        }
    }

    /// A restore or a reset the card refuses: the page says so and is free again, pocket-ui doesn't start again, and the same two
    /// presses do it once the card is well.
    #[test]
    fn restore_guard_a_refusal_is_said_and_the_next_try_goes_through() {
        for (reset, question, _) in REPLACING {
            let mut ui = backup_card(&format!("restore-refused-{reset}"), reset);
            let broken = ui.card.tmp.join("data").join(if reset { "settings.json.bak" } else { "sounds.json.bak" });
            let _ = std::fs::remove_file(&broken);
            std::fs::create_dir(&broken).unwrap();
            ui.send("a");
            ui.sees(question);
            ui.send("a");
            let shown = ui.sees("That did not work");
            assert!(shown.lines().any(|l| l == "Back"), "{shown}");
            assert_eq!(has_it_all(&ui), (true, "third dungeon".into(), true), "nothing changed");
            assert!(web_star(&mut ui).starts_with("Ok"), "browsers are heard again");
            assert!(starred(&ui, "Alpha Quest"));
            std::fs::remove_dir(&broken).unwrap();
            ui.send("a");
            ui.sees(question);
            ui.send("a");
            starts_again(&mut ui, question);
            assert_eq!(has_it_all(&ui), if reset { (true, "third dungeon".into(), false) } else { (false, String::new(), false) });
        }
    }

    /// The page is gone while its job runs: the job still holds the Pocket, its end is still the new start, and what went wrong
    /// is said on the shelf.
    #[test]
    fn restore_guard_needs_no_page_for_its_end() {
        for (reset, question, _) in REPLACING {
            for fails in [false, true] {
                let at = format!("reset {reset}, fails {fails}");
                let mut ui = backup_card(&format!("restore-no-page-{reset}-{fails}"), reset);
                hold_next(&ui);
                ui.send("a");
                ui.sees(question);
                ui.send("a");
                ui.wait(|d| held(d) == 1);
                ui.send("page backup-gone");
                ui.sees("Game Boy");
                let home = place_of(&ui);
                for press in ["a", "start", "y"] {
                    ui.send(press);
                    ui.frame();
                    assert_eq!(place_of(&ui), home, "{at}: {press}");
                }
                assert!(web_star(&mut ui).starts_with("Err"), "{at}");
                // Tailscale takes a name that was typed before all this.
                let named = |ui: &Driver| pocket_ui::tailscale::Prefs::load(&ui.card.tmp.join("data")).hostname;
                ui.send("page tailscale-name:den-pocket");
                ui.frame();
                assert_eq!(named(&ui), None, "{at}: saved where no backup has it");
                if fails {
                    // Another program saves a setting, after the backup was made.
                    std::fs::write(ui.card.tmp.join("data/sounds.json"), "{}").unwrap();
                }
                let_go(&mut ui);
                if fails {
                    ui.wait_frame(|t| t.replace('\n', " ").contains("saved again meanwhile"));
                    assert_eq!(has_it_all(&ui), (true, "third dungeon".into(), true), "{at}");
                    // Nothing was replaced, so the name is kept after all.
                    ui.wait(|d| named(d).as_deref() == Some("den-pocket"));
                    ui.send("a");
                    ui.wait_frame(|t| !t.replace('\n', " ").contains("saved again meanwhile"));
                    ui.send("start");
                    ui.sees("Layout");
                    backup_page(&mut ui, reset);
                    if !reset {
                        // Under the backup the first try made.
                        ui.send("down");
                    }
                    ui.send("a");
                    ui.sees(question);
                    ui.send("a");
                }
                starts_again(&mut ui, &at);
                assert_eq!(has_it_all(&ui), if reset { (true, "third dungeon".into(), false) } else { (false, String::new(), false) }, "{at}");
                // The older backup has no name for Tailscale. A reset leaves that one alone.
                assert_eq!(named(&ui).as_deref(), (reset && fails).then_some("den-pocket"), "{at}");
            }
        }
    }

    /// The card gives no answer about the note beside favorites.json (a folder in its place can't be read): Y on the shelf, the
    /// card's Favourite and Y in the search say that it was not saved, never "Added to Favourites". Once the card answers again
    /// the next press adds the star: none was left in memory for it to take off.
    #[test]
    fn a_star_the_card_refuses_is_never_said_to_be_added() {
        const REFUSED: &str = "Could not save: is the SD card full?";
        for from in ["shelf", "card", "search"] {
            let mut ui = Driver::start(&format!("star-refused-{from}"), true, |tmp, _| {
                std::fs::write(tmp.join("data/curator.json"), r#"{"lens":false}"#).unwrap();
                std::fs::write(tmp.join("data/search.json"), r#"{"list":["tobu"]}"#).unwrap();
                std::fs::write(tmp.join("data/favorites.json"), "[]").unwrap();
                std::fs::create_dir(tmp.join("data/favorites.json.partial")).unwrap();
            });
            let star = |ui: &mut Driver| match from {
                "card" => {
                    ui.send("up\na");
                    ui.sees("Pick several games");
                    ui.send("down\na");
                }
                _ => ui.send("y"),
            };
            if from == "search" {
                open_search(&mut ui);
                ui.send("start\na");
                ui.sees("1 game");
            } else {
                ui.sees("Game Boy");
                ui.send("a");
                ui.sees("Tobu Tobu Girl");
            }
            if from == "card" {
                ui.send("x");
                ui.sees("Game details");
            }
            star(&mut ui);
            let shown = ui.sees(REFUSED);
            assert!(!shown.contains("Added to Favourites"), "{from}: {shown}");
            assert_eq!(std::fs::read_to_string(ui.card.tmp.join("data/favorites.json")).unwrap(), "[]", "{from}");
            std::fs::remove_dir(ui.card.tmp.join("data/favorites.json.partial")).unwrap();
            ui.send("b");
            ui.wait_frame(|t| !t.contains(REFUSED));
            if from == "card" {
                // Back to the shelf, and in again: the sheet starts from its first row.
                for _ in 0..3 {
                    if place_of(&ui).starts_with("shelf:") {
                        break;
                    }
                    ui.send("b");
                    std::thread::sleep(Duration::from_millis(300));
                }
                ui.send("x");
                ui.sees("Game details");
            }
            star(&mut ui);
            ui.wait(|d| std::fs::read_to_string(d.card.tmp.join("data/favorites.json")).unwrap_or_default().contains("Tobu Tobu Girl"));
        }
    }

    /// X and R3 on a game on the shelf (`box_key`): a quick X opens the details as always, X held opens the 3D box at
    /// once, R3 too, and B from a box opened that way goes straight back to the shelf (not to the details behind it).
    #[test]
    fn x_held_or_r3_opens_the_box_from_the_shelf_and_b_puts_it_back() {
        let mut ui = Driver::new("shelf-box-shortcut", true);
        let place = |d: &Driver| status_of(d).split('\t').find_map(|f| f.strip_prefix("place=").map(str::to_string)).unwrap_or_default();
        let wait_place = |d: &mut Driver, want: &str| {
            d.wait(|d| place(d) == want);
        };
        ui.sees("Game Boy");
        ui.send("a");
        ui.sees("Tobu Tobu Girl");
        let shelf = place(&ui);
        assert!(shelf.starts_with("shelf:"), "on the console's shelf: {shelf}");

        // A quick X: the game's details, as the hint says.
        ui.send("x");
        ui.sees("Game details");
        assert_eq!(place(&ui), "card", "a quick X opens the details, never the box");
        ui.send("b");
        wait_place(&mut ui, &shelf);

        // X held: the 3D box, and B puts it back on the shelf.
        ui.send("xhold");
        wait_place(&mut ui, "box");
        ui.send("b");
        wait_place(&mut ui, &shelf);
        ui.wait_frame(|f| f.contains("Tobu Tobu Girl") && !f.contains("Game details"));

        // R3: the box without a wait; B back to the shelf again.
        ui.send("r3");
        wait_place(&mut ui, "box");
        ui.send("b");
        wait_place(&mut ui, &shelf);

        // On a console X stays the console page at once.
        ui.send("b");
        ui.sees("Game Boy");
        ui.send("x");
        ui.wait(|d| place(d) == "console");
    }

    /// Four Game Boy games, a label of the player's own and, with `recent`, one recent game (so SELECT held has Recent
    /// games to show), in the look `theme`.
    fn pick_card(name: &str, theme: &str, recent: bool) -> Driver {
        let theme = theme.to_string();
        Driver::start(name, true, move |tmp, _| {
            let folder = tmp.join("gb");
            let _ = std::fs::remove_file(folder.join("Tobu Tobu Girl (World).gb"));
            for game in ["Alpha Quest", "Beta Quest", "Gamma Quest", "Zeta Quest"] {
                std::fs::write(folder.join(format!("{game}.gb")), "x").unwrap();
            }
            let recents = serde_json::json!([
                {"system": "segacd", "name": "Pocket CD Demo", "path": tmp.join("segacd/Pocket CD Demo (USA).cue"), "last_played": 1794000000u64, "play_secs": 60},
            ]);
            if recent {
                std::fs::write(tmp.join("data/recents.json"), recents.to_string()).unwrap();
            }
            std::fs::write(tmp.join("data/library.json"), r#"{"version":2,"games":{},"stickers":[{"id":7,"name":"Couch co-op","pinned":false}]}"#).unwrap();
            std::fs::write(
                tmp.join("data/settings.json"),
                format!(r#"{{"onboarded":true,"seen_version":"9.9.9","motion":"off","art":"off","theme":"{theme}"}}"#),
            )
            .unwrap();
        })
    }

    fn place_of(d: &Driver) -> String {
        status_of(d).split('\t').find_map(|f| f.strip_prefix("place=").map(str::to_string)).unwrap_or_default()
    }

    /// The game in front's card, Cozy extras, "Pick several games" (after Note, Favourite and Stickers): back on the shelf
    /// with that game marked.
    fn start_picking(d: &mut Driver) {
        d.send("x");
        d.sees("Game details");
        d.send("up\na");
        d.sees("Pick several games");
        d.send("down\ndown\ndown\na");
        d.sees("1 selected");
        assert!(place_of(d).starts_with("shelf:"), "back on the shelf: {}", place_of(d));
    }

    fn library_json(d: &Driver) -> serde_json::Value {
        serde_json::from_str(&std::fs::read_to_string(d.card.tmp.join("data/library.json")).unwrap()).unwrap()
    }

    fn game_key(d: &Driver, name: &str) -> String {
        d.card.tmp.join(format!("gb/{name}.gb")).to_string_lossy().into_owned()
    }

    /// Cozy extras → Pick several games: three games marked with A change together. Favourites, a status (no
    /// keepsake card for each) and a label land in the player's files at once, Hide takes two off the shelf with one toast.
    /// B ends picking with nothing changed; X and Y open nothing while picking; SELECT held still opens Recent games and
    /// the marks wait behind it; START opens the actions, never Settings.
    #[test]
    fn three_games_picked_on_the_shelf_change_together_and_b_changes_nothing() {
        let mut ui = pick_card("pick-several", "split", true);
        // Home opens on Continue: down to Game Boy, the one system with four games.
        ui.sees("Game Boy");
        for _ in 0..8 {
            if ui.frame().contains("4 games") {
                break;
            }
            ui.send("down");
            std::thread::sleep(Duration::from_millis(150));
        }
        ui.sees("4 games");
        ui.send("a");
        ui.sees("Alpha Quest");
        let shelf = place_of(&ui);
        start_picking(&mut ui);

        // A marks the next two; A again unmarks and marks; X and Y open no card and star nothing.
        ui.send("down\na\ndown\na");
        ui.sees("3 selected");
        ui.send("a");
        ui.sees("2 selected");
        ui.send("a");
        ui.sees("3 selected");
        ui.send("x\ny");
        std::thread::sleep(Duration::from_millis(300));
        let f = ui.sees("3 selected");
        assert!(!f.contains("Game details") && place_of(&ui) == shelf, "X while picking: {f}");
        assert!(!std::fs::read_to_string(ui.card.tmp.join("data/favorites.json")).unwrap_or_default().contains("Quest"), "Y while picking");

        // SELECT held: Recent games as always; B there comes back to the marks.
        ui.send("selecthold");
        ui.wait(|d| place_of(d) == "recent games");
        ui.send("b");
        ui.wait(|d| place_of(d) == shelf);
        ui.sees("3 selected");

        // START: the actions for all three, over the shelf (its release opens no Settings).
        ui.send("start");
        let sheet = ui.sees("Add to Favourites");
        assert!(sheet.contains("3 games") && sheet.contains("Set status") && sheet.contains("Add a label") && sheet.contains("Hide from the shelf"), "{sheet}");
        assert!(!sheet.contains("Delete"), "no delete for several games: {sheet}");
        assert_eq!(place_of(&ui), "curator:Pick");
        ui.send("down\na");
        let done = ui.sees("Added 3 games to Favourites.");
        assert!(!done.contains("selected"), "picking ends: {done}");
        assert_eq!(place_of(&ui), shelf, "no Settings after START");
        let favs = std::fs::read_to_string(ui.card.tmp.join("data/favorites.json")).unwrap();
        assert!(favs.contains("Alpha Quest") && favs.contains("Beta Quest") && favs.contains("Gamma Quest") && !favs.contains("Zeta Quest"), "{favs}");

        // A status for the same three: one save, no keepsake card coming up for each.
        start_picking(&mut ui);
        ui.send("up\na\nup\na");
        ui.sees("3 selected");
        ui.send("start");
        let sheet = ui.sees("Remove from Favourites");
        assert!(!sheet.contains("Add to Favourites"), "all three are starred: {sheet}");
        ui.send("down\ndown\na");
        ui.sees("Playing now");
        ui.send("down\ndown\ndown\na");
        ui.sees("Status for 3 games: Completed");
        assert_eq!(place_of(&ui), shelf, "no keepsake card");
        let lib = library_json(&ui);
        for game in ["Alpha Quest", "Beta Quest", "Gamma Quest"] {
            assert_eq!(lib["games"][game_key(&ui, game)]["status"], "completed", "{game}: {lib}");
        }
        assert!(lib["games"].get(game_key(&ui, "Zeta Quest")).is_none(), "{lib}");

        // A label of the player's own on the same three.
        start_picking(&mut ui);
        ui.send("down\na\ndown\na");
        ui.sees("3 selected");
        ui.send("start");
        ui.sees("Add a label");
        ui.send("a");
        ui.sees("Couch co-op");
        ui.send("a");
        ui.sees("Label on 3 games: Couch co-op");
        let lib = library_json(&ui);
        for game in ["Alpha Quest", "Beta Quest", "Gamma Quest"] {
            assert_eq!(lib["games"][game_key(&ui, game)]["stickers"], serde_json::json!([7]), "{game}: {lib}");
        }

        // B: picking ends, nothing written, even after the actions were opened and left.
        let before = (std::fs::read(ui.card.tmp.join("data/library.json")).unwrap(), std::fs::read(ui.card.tmp.join("data/favorites.json")).unwrap());
        start_picking(&mut ui);
        // Nothing marked: START says what to do and opens neither the actions nor Settings (its release is picking's).
        ui.send("a");
        ui.sees("0 selected");
        ui.send("start");
        ui.sees("Mark a game with A first.");
        std::thread::sleep(Duration::from_millis(300));
        assert_eq!(place_of(&ui), shelf, "START with nothing marked");
        ui.send("a\ndown\na");
        ui.sees("2 selected");
        ui.send("start");
        ui.sees("Set status");
        ui.send("b");
        ui.sees("2 selected");
        ui.send("b");
        ui.wait_frame(|f| f.contains("Game Boy") && !f.contains("selected"));
        assert_eq!(place_of(&ui), shelf);
        std::thread::sleep(Duration::from_millis(300));
        let after = (std::fs::read(ui.card.tmp.join("data/library.json")).unwrap(), std::fs::read(ui.card.tmp.join("data/favorites.json")).unwrap());
        assert!(before == after, "B changed the player's files");

        // Hide: two games leave the shelf with one toast; the file stays on the card.
        ui.send("up\nup\nup");
        start_picking(&mut ui);
        ui.send("down\na");
        ui.sees("2 selected");
        ui.send("start");
        ui.sees("Hide from the shelf");
        ui.send("down\ndown\ndown\na");
        let hidden = ui.sees("2 games hidden.");
        assert!(!hidden.contains("Alpha Quest") && !hidden.contains("Beta Quest") && hidden.contains("Gamma Quest"), "{hidden}");
        let lib = library_json(&ui);
        assert_eq!(lib["games"][game_key(&ui, "Alpha Quest")]["hidden"], true, "{lib}");
        assert_eq!(lib["games"][game_key(&ui, "Beta Quest")]["hidden"], true, "{lib}");
        assert!(ui.card.tmp.join("gb/Alpha Quest.gb").exists());
    }

    /// Picking works the same in the Shelf look and the Cabinet: A marks along the row, START's Favourites reach the file,
    /// B ends it with nothing changed.
    #[test]
    fn picking_several_games_works_in_the_shelf_and_the_cabinet() {
        for theme in ["shelf", "cabinet"] {
            let mut ui = pick_card(&format!("pick-several-{theme}"), theme, false);
            if theme == "shelf" {
                ui.sees("Game Boy");
                ui.send("a");
            }
            ui.sees("Alpha Quest");
            let shelf = place_of(&ui);
            start_picking(&mut ui);
            ui.send("right\na\nright\na");
            ui.sees("3 selected");
            ui.send("start");
            ui.sees("Add to Favourites");
            ui.send("down\na");
            ui.sees("Added 3 games to Favourites.");
            assert_eq!(place_of(&ui), shelf, "{theme}: no Settings after START");
            let favs = std::fs::read_to_string(ui.card.tmp.join("data/favorites.json")).unwrap();
            assert!(favs.contains("Alpha Quest") && favs.contains("Beta Quest") && favs.contains("Gamma Quest") && !favs.contains("Zeta Quest"), "{theme}: {favs}");
            start_picking(&mut ui);
            ui.send("b");
            ui.wait_frame(|f| !f.contains("selected"));
            assert_eq!(place_of(&ui), shelf, "{theme}: B ends picking on the shelf");
        }
    }

    /// Holding X on game A in the Cabinet and moving to game B cancels the X hold so game B's box never opens;
    /// also R3 -> X (More) -> Details -> SELECT -> B returns to Details rather than jumping back to the shelf.
    #[test]
    fn x_hold_cancels_on_move_and_more_details_clears_shelf_box_return() {
        let mut ui = Driver::start("shelf-box-p1-fixes", true, |tmp, _| {
            let folder = tmp.join("gb");
            let _ = std::fs::remove_file(folder.join("Tobu Tobu Girl (World).gb"));
            std::fs::write(folder.join("Alpha Quest.gb"), "x").unwrap();
            std::fs::write(folder.join("Beta Quest.gb"), "x").unwrap();
            std::fs::write(
                tmp.join("data/settings.json"),
                r#"{"onboarded":true,"seen_version":"9.9.9","motion":"off","art":"off","theme":"cabinet"}"#,
            )
            .unwrap();
        });
        let place = |d: &Driver| status_of(d).split('\t').find_map(|f| f.strip_prefix("place=").map(str::to_string)).unwrap_or_default();
        let wait_place = |d: &mut Driver, want: &str| {
            d.wait(|d| place(d) == want);
        };
        ui.sees("Alpha Quest");
        let shelf = place(&ui);
        assert!(shelf.starts_with("shelf:"), "on cabinet shelf: {shelf}");

        // Hold X on Alpha Quest, move right to Beta Quest, wait past HOLD, release X: must stay on shelf.
        ui.send("tbtn 0 x down");
        ui.send("tbtn 0 right down");
        ui.send("tbtn 0 right up");
        ui.sees("Beta Quest");
        std::thread::sleep(pocket_ui::box_key::HOLD + Duration::from_millis(150));
        ui.send("tbtn 0 x up");
        ui.send("frame");
        std::thread::sleep(Duration::from_millis(80));
        assert_eq!(place(&ui), shelf, "moving to Beta Quest while holding X must cancel the X hold");

        // Same for a stick push while holding X: must cancel the X hold.
        ui.send("tbtn 0 x down");
        ui.send("taxis 0 lx 0.9");
        ui.send("taxis 0 lx 0.0");
        std::thread::sleep(pocket_ui::box_key::HOLD + Duration::from_millis(150));
        ui.send("tbtn 0 x up");
        ui.send("frame");
        std::thread::sleep(Duration::from_millis(80));
        assert_eq!(place(&ui), shelf, "stick input while holding X must cancel the X hold");

        // R3 -> X (More) -> A (Details) -> SELECT (Box) -> B: must return to Details (card), not shelf.
        ui.send("r3");
        wait_place(&mut ui, "box");
        ui.send("x");
        ui.sees("Details");
        ui.send("a");
        wait_place(&mut ui, "card");
        ui.send("select");
        wait_place(&mut ui, "box");
        ui.send("b");
        wait_place(&mut ui, "card");
        assert_eq!(place(&ui), "card", "B after R3 -> X -> More -> Details -> SELECT must return to Details");
    }

    /// Launching a game from a console shelf, starring it in the in-game Recent games switcher,
    /// then quitting returns to the reordered console shelf with focus still on that same game.
    #[test]
    fn favourites_first_starring_in_game_switcher_keeps_focus_on_quit() {
        let mut ui = Driver::start("favourites-first-ingame-star", true, |tmp, _| {
            let folder = tmp.join("gb");
            let _ = std::fs::remove_file(folder.join("Tobu Tobu Girl (World).gb"));
            std::fs::write(folder.join("Alpha Quest.gb"), "x").unwrap();
            std::fs::write(folder.join("Zelda Mock.gb"), "x").unwrap();
            std::fs::write(
                tmp.join("data/settings.json"),
                r#"{"onboarded":true,"seen_version":"9.9.9","motion":"off","art":"off","theme":"split","favourites_first":true}"#,
            )
            .unwrap();
        });
        ui.sees("Game Boy");
        ui.send("a");
        let before = ui.sees("Zelda Mock");
        assert!(before.find("Alpha Quest").unwrap() < before.find("Zelda Mock").unwrap(), "starts A to Z: {before}");

        // Select Zelda Mock (index 1) and launch it.
        ui.send("down\na");
        ui.wait(|d| matches!(std::fs::read_to_string(d.card.tmp.join("run-game.started")).as_deref(), Ok("started\n")));

        // Open pause menu -> Recent games switcher -> star Zelda Mock with Y -> return -> Quit.
        ui.send("home");
        ui.sees("Continue");
        ui.send("select");
        ui.sees("Now playing");
        ui.send("y");
        ui.wait(|d| {
            let favs = std::fs::read_to_string(d.card.tmp.join("data/favorites.json")).unwrap_or_default();
            favs.contains("Zelda Mock") && !favs.contains("Alpha Quest")
        });
        ui.send("b");
        ui.sees("Continue");
        ui.send("up\na");
        ui.wait(|d| matches!(std::fs::read_to_string(d.card.tmp.join("run-game.quit")).as_deref(), Ok("quit\n")));
        ui.wait(|d| d.log().contains("game exited"));

        // Back on Game Boy shelf: Zelda Mock sits first AND is still focused, so Y unstars Zelda Mock.
        ui.wait(|d| {
            let f = d.frame();
            matches!((f.find("Zelda Mock"), f.find("Alpha Quest")), (Some(z), Some(a)) if z < a) && !f.contains("Continue")
        });
        ui.send("y");
        ui.sees("Removed from Favourites");
        ui.wait(|d| {
            let favs = std::fs::read_to_string(d.card.tmp.join("data/favorites.json")).unwrap_or_default();
            !favs.contains("Zelda Mock") && !favs.contains("Alpha Quest")
        });
    }

    /// Noon UTC of a day, as Unix seconds.
    fn utc_noon(y: i32, m: u32, d: u32) -> u64 {
        (pocket_ui::play_history::day_of(y, m, d) * 86_400 + 12 * 3600) as u64
    }

    /// "Your year" on Home (docs/HISTORY.md "Your year"): Play history on (as by default) with a log of the Game Boy
    /// game's sessions (start, seconds), the clock at `now` (UTC), the Lens switch as given.
    fn year_home(name: &str, now: u64, sessions: &[(u64, u64)], lens: bool) -> Driver {
        Driver::start(name, true, |tmp, cmd| {
            use pocket_ui::play_log;
            let game = play_log::Game { path: tmp.join("gb/Tobu Tobu Girl (World).gb").to_string_lossy().into_owned(), name: "Tobu Tobu Girl".into(), system: "gb".into() };
            let sessions = sessions.iter().map(|&(start, secs)| play_log::Session { game: 0, start, tz: 0, secs, ended: true, emulator: "pocket-core".into(), ..Default::default() }).collect();
            std::fs::write(tmp.join("data").join(play_log::FILE), play_log::encode(&play_log::build(vec![game], sessions, Vec::new(), Vec::new()))).unwrap();
            std::fs::write(tmp.join("data/curator.json"), format!(r#"{{"lens":{lens},"just_play":true}}"#)).unwrap();
            // The Split look: a list whose every row says its name (the Shelf look's spines are pictures).
            std::fs::write(tmp.join("data/settings.json"), r#"{"onboarded":true,"seen_version":"9.9.9","motion":"off","art":"off","theme":"split"}"#).unwrap();
            cmd.env_remove("POCKETUI_NO_HISTORY").env("POCKETUI_MOCK_NOW", now.to_string()).env("TZ", "UTC");
        })
    }

    /// The year said once (`year_told` in settings.json), or never.
    fn year_told(ui: &Driver) -> Option<i64> {
        let text = std::fs::read_to_string(ui.card.tmp.join("data/settings.json")).ok()?;
        serde_json::from_str::<serde_json::Value>(&text).ok()?.get("year_told")?.as_i64()
    }

    /// Home after the log came in (its History row stands there) shows no year at all for a while: no row, no toast.
    fn no_year_on_home(ui: &mut Driver) {
        ui.sees("History");
        let until = Instant::now() + Duration::from_millis(1500);
        while Instant::now() < until {
            let text = ui.frame();
            assert!(!text.contains("Your 19") && !text.contains("Your 20") && !text.contains("on pocket-ui is ready"), "no year on Home: {text}");
        }
        assert_eq!(year_told(ui), None, "nothing was said, so nothing is kept");
    }

    /// 15 December with games played that month: the year's row stands on Home and one toast says so; the year it was
    /// said for is kept, so it never comes twice.
    #[test]
    fn your_year_stands_on_home_from_15_december_with_one_toast() {
        let played = [(utc_noon(2026, 12, 10) + 8 * 3600, 1800), (utc_noon(2026, 12, 12) + 8 * 3600, 2400)];
        let mut ui = year_home("year-december", utc_noon(2026, 12, 15), &played, false);
        let text = ui.sees("Your 2026 on pocket-ui is ready");
        assert!(text.contains("History"), "the year's row comes with History: {text}");
        ui.wait(|d| year_told(d) == Some(2026));
        // The toast goes, the row stays, and the toast doesn't come back.
        let text = ui.wait_frame(|t| !t.contains("on pocket-ui is ready"));
        assert!(text.contains("Your 2026") && !text.contains("Your 2025") && !text.contains("Your 2027"), "the year's row: {text}");
        let until = Instant::now() + Duration::from_millis(1500);
        while Instant::now() < until {
            let text = ui.frame();
            assert!(!text.contains("on pocket-ui is ready"), "the toast came twice: {text}");
        }
    }

    /// A player who began on 2 January has no 2026 to look back on: no "Your 2026" row, no toast, no year kept (it
    /// opened on "Not recorded" before).
    #[test]
    fn a_january_newcomer_gets_no_year_before_their_first_game() {
        let played = [(utc_noon(2027, 1, 2) + 8 * 3600, 1800), (utc_noon(2027, 1, 3) + 8 * 3600, 2400)];
        let mut ui = year_home("year-newcomer", utc_noon(2027, 1, 5), &played, false);
        no_year_on_home(&mut ui);
    }

    /// A handheld whose clock was never set wakes on 1 January 1970: the window stays shut ("Your 1969" stood on Home and
    /// was kept as said before), whatever the log holds.
    #[test]
    fn an_unset_clock_never_opens_your_year() {
        let played = [(utc_noon(2026, 12, 10) + 8 * 3600, 1800)];
        let mut ui = year_home("year-unset-clock", 600, &played, false);
        no_year_on_home(&mut ui);
    }

    /// The Curator list (and with it the Cabinet's Curator shelf) of a card with the Lens on: History, and no year's row.
    fn no_year_in_the_curator_list(ui: &mut Driver) {
        ui.sees("Curator");
        // The Curator row is Home's top row: Up as far as it goes, then A.
        for _ in 0..6 {
            ui.send("up");
        }
        ui.send("a");
        ui.wait(|d| std::fs::read_to_string(d.card.tmp.join("ui.status")).unwrap_or_default().contains("place=shelf:Curator"));
        let text = ui.sees("History");
        assert!(!text.contains("Your 19") && !text.contains("Your 20"), "no year's row: {text}");
    }

    /// The same unset clock in the Curator list: History stays, but no year's row ("Your 1969 so far" stood there).
    #[test]
    fn an_unset_clock_leaves_your_year_out_of_the_curator_list() {
        let played = [(utc_noon(2026, 12, 10) + 8 * 3600, 1800)];
        let mut ui = year_home("year-unset-curator", 600, &played, true);
        no_year_in_the_curator_list(&mut ui);
    }

    /// A January newcomer's Curator list offers no "Your 2026" either (it opened on "Not recorded").
    #[test]
    fn a_january_newcomer_has_no_year_in_the_curator_list() {
        let played = [(utc_noon(2027, 1, 2) + 8 * 3600, 1800)];
        let mut ui = year_home("year-newcomer-curator", utc_noon(2027, 1, 5), &played, true);
        no_year_in_the_curator_list(&mut ui);
    }

    /// With the Lens on (every card that ran before Curator had its own settings), the year's row must not push the
    /// Curator row off the top of Home: Curator first, the year below it.
    #[test]
    fn with_the_lens_on_curator_stays_above_your_year() {
        let played = [(utc_noon(2026, 12, 10) + 8 * 3600, 1800)];
        let mut ui = year_home("year-lens", utc_noon(2026, 12, 24), &played, true);
        // The rows alone, once the toast (which names the year too) is gone: Curator first, Search under it, the year below.
        let text = ui.wait_frame(|t| t.contains("Your 2026") && !t.contains("on pocket-ui is ready"));
        let at = |s: &str| text.find(s).unwrap_or_else(|| panic!("{s} on Home: {text}"));
        assert!(at("Curator") < at("Search") && at("Search") < at("Your 2026"), "Curator on top, the year below: {text}");
    }

    /// Longer than Y is held on the Lens to clear every filter (`curator_page::CLEAR_HOLD`).
    const PAST_CLEAR_HOLD: Duration = Duration::from_millis(900);
    const ALL_CLEARED: &str = "All filters cleared";
    const NO_PICKS: &str = "Nothing picked yet: every game";

    /// What the Lens says is picked: the line under its title, painted after the number of games.
    fn lens_picks(frame: &str) -> String {
        let mut lines = frame.lines().skip_while(|l| *l != "Lens");
        lines.find(|l| l.strip_suffix(" games").or(l.strip_suffix(" game")).is_some_and(|n| n.parse::<usize>().is_ok()));
        lines.next().unwrap_or_else(|| panic!("no picks line on the Lens: {frame}")).to_string()
    }

    /// The open Lens over three known games, two controllers (11 the handheld's, 12 one of its own) and the record of sounds.
    fn lens_card(name: &str) -> Driver {
        let mut ui = Driver::start(name, true, |tmp, cmd| {
            for game in ["Super Mario Land (World).gb", "Tetris (World).gb"] {
                std::fs::write(tmp.join("gb").join(game), "x").unwrap();
            }
            std::fs::write(tmp.join("data/curator.json"), r#"{"lens":true}"#).unwrap();
            std::fs::write(tmp.join("data/settings.json"), r#"{"onboarded":true,"seen_version":"9.9.9","motion":"off","art":"off","theme":"split"}"#).unwrap();
            cmd.env("POCKETUI_NAV_PROBE", tmp.join("nav.txt"));
        });
        ui.wait(|d| d.log().contains("curator: "));
        ui.send("tconnect 11 builtin Pocket\ntconnect 12 bt:lens-proof Pro Controller\nup\nup\nup\nup");
        ui.sees("Curator");
        ui.send("a");
        ui.wait(|d| status_of(d).contains("\tplace=shelf:Curator\t"));
        ui.send("a");
        ui.wait(|d| status_of(d).contains("\tplace=curator:Lens\t"));
        ui.sees(NO_PICKS);
        ui
    }

    /// A pick in each of the first two facets, the cursor on the second; what the Lens says with the first alone, and with both.
    fn pick_two(ui: &mut Driver) -> (String, String) {
        ui.send("l1\nright\na\nleft");
        let one = lens_picks(&ui.wait_frame(|f| lens_picks(f) != NO_PICKS));
        ui.send("down\nright\na\nleft");
        let two = lens_picks(&ui.wait_frame(|f| ![NO_PICKS, one.as_str()].contains(&lens_picks(f).as_str())));
        (one, two)
    }

    /// The sounds the inputs since the last record asked for.
    fn sounds(ui: &mut Driver) -> Vec<String> {
        let record = nav_record(ui);
        record.lines().filter_map(|l| l.strip_prefix("@feedback\t")).flat_map(str::split_whitespace).filter(|w| w.starts_with("sound:")).map(str::to_string).collect()
    }

    /// Y on the Lens: let go it clears the highlighted filter, as its hint says; held it clears every filter, also from a filter
    /// with nothing picked, says so once and sounds once. With nothing picked it says nothing.
    #[test]
    fn y_on_the_lens_clears_one_filter_and_held_every_filter() {
        let mut ui = lens_card("lens-y");
        let (one, _) = pick_two(&mut ui);
        sounds(&mut ui);
        ui.send("y");
        let text = ui.wait_frame(|f| lens_picks(f) == one);
        assert!(!text.contains(ALL_CLEARED), "a tap is one filter: {text}");

        // This filter is empty now: another tap changes nothing and is silent, and no hold comes after it.
        sounds(&mut ui);
        ui.send("y");
        std::thread::sleep(PAST_CLEAR_HOLD);
        assert_eq!(sounds(&mut ui), Vec::<String>::new());
        let text = ui.frame();
        assert!(lens_picks(&text) == one && !text.contains(ALL_CLEARED), "{text}");

        // Held here, the pick of the other filter goes too, while Y is still down; its release adds nothing.
        ui.send("tbtn 11 y down");
        let text = ui.sees(ALL_CLEARED);
        assert_eq!(lens_picks(&text), NO_PICKS);
        ui.send("tbtn 11 y up");
        assert_eq!(lens_picks(&ui.frame()), NO_PICKS);
        ui.wait_frame(|f| !f.contains(ALL_CLEARED));

        // Nothing picked: a hold has nothing to clear and claims nothing.
        sounds(&mut ui);
        ui.send("tbtn 11 y down");
        std::thread::sleep(PAST_CLEAR_HOLD);
        assert_eq!(sounds(&mut ui), Vec::<String>::new());
        let text = ui.frame();
        assert!(!text.contains(ALL_CLEARED), "{text}");
        ui.send("tbtn 11 y up");
        assert!(!ui.frame().contains(ALL_CLEARED));

        // From a filter with picks of its own the hold takes both, too.
        pick_two(&mut ui);
        ui.send("tbtn 11 y down");
        assert_eq!(lens_picks(&ui.sees(ALL_CLEARED)), NO_PICKS);
        ui.send("tbtn 11 y up");
    }

    /// The tap and the hold are heard, each once: Y cleared as it went down before and had the press's sound.
    #[test]
    fn y_on_the_lens_sounds_once_for_a_tap_and_once_for_a_hold() {
        let mut ui = lens_card("lens-y-sound");
        let (one, _) = pick_two(&mut ui);
        sounds(&mut ui);
        ui.send("y");
        let mut heard = Vec::new();
        ui.wait(|d| { heard.extend(sounds(d)); !heard.is_empty() });
        assert_eq!(heard, ["sound:Confirm"]);
        assert_eq!(lens_picks(&ui.frame()), one);
        ui.send("tbtn 11 y down");
        let mut heard = Vec::new();
        ui.wait(|d| { heard.extend(sounds(d)); !heard.is_empty() });
        ui.send("tbtn 11 y up");
        heard.extend(sounds(&mut ui));
        assert_eq!(heard, ["sound:Confirm"]);
        assert_eq!(lens_picks(&ui.frame()), NO_PICKS);
    }

    /// Any other input while Y is down ends it: neither the filter nor all of them go, also when Y is let go later. A controller
    /// that disappears with Y down lets go of nothing on purpose.
    #[test]
    fn a_held_y_on_the_lens_ends_with_other_input_or_its_controller() {
        let mut ui = lens_card("lens-y-cancel");
        let (_, two) = pick_two(&mut ui);
        for (meanwhile, after) in [
            ("tbtn 11 l2 down\ntbtn 11 l2 up", "tbtn 11 y up"),
            ("tbtn 12 l2 down\ntbtn 12 l2 up", "tbtn 11 y up"),
            ("taxis 11 lx 0.9\ntaxis 11 lx 0", "tbtn 11 y up"),
            // The empty strip above the page's title.
            ("tap 0.5 0.01", "tbtn 11 y up"),
            ("tdisconnect 11", "tconnect 11 builtin Pocket"),
        ] {
            ui.send(&format!("tbtn 11 y down\n{meanwhile}"));
            std::thread::sleep(PAST_CLEAR_HOLD);
            let text = ui.frame();
            assert!(lens_picks(&text) == two && !text.contains(ALL_CLEARED), "{meanwhile}: {text}");
            ui.send(after);
            let text = ui.frame();
            assert!(lens_picks(&text) == two && !text.contains(ALL_CLEARED), "{meanwhile}, then {after}: {text}");
        }
        // A second controller's Y neither ends the hold of the first nor lets go for it.
        ui.send("tbtn 11 y down\ntbtn 12 y down\ntbtn 12 y up");
        assert_eq!(lens_picks(&ui.sees(ALL_CLEARED)), NO_PICKS);
        ui.send("tbtn 11 y up");
        // Leaving the Lens with Y down keeps its picks for the next visit.
        let (_, two) = pick_two(&mut ui);
        ui.send("tbtn 11 y down\nb");
        ui.wait(|d| status_of(d).contains("\tplace=shelf:Curator\t"));
        std::thread::sleep(PAST_CLEAR_HOLD);
        ui.send("tbtn 11 y up\na");
        ui.wait(|d| status_of(d).contains("\tplace=curator:Lens\t"));
        assert_eq!(lens_picks(&ui.frame()), two);
    }

    /// Two controllers tap Y one over the other: the first one's tap clears its filter as it is let go, once, however long the
    /// second one stays down. Let go the other way round, the first one's hold runs on.
    #[test]
    fn two_taps_of_y_on_two_controllers_are_not_one_hold_on_the_lens() {
        let mut ui = lens_card("lens-y-two-pads");
        let (one, _) = pick_two(&mut ui);
        sounds(&mut ui);
        ui.send("tbtn 11 y down\ntbtn 12 y down\ntbtn 11 y up");
        let mut heard = Vec::new();
        ui.wait(|d| { heard.extend(sounds(d)); !heard.is_empty() });
        std::thread::sleep(PAST_CLEAR_HOLD);
        let text = ui.frame();
        assert!(lens_picks(&text) == one && !text.contains(ALL_CLEARED), "the second one still down: {text}");
        ui.send("tbtn 12 y up");
        let text = ui.frame();
        assert!(lens_picks(&text) == one && !text.contains(ALL_CLEARED), "both up: {text}");
        heard.extend(sounds(&mut ui));
        assert_eq!(heard, ["sound:Confirm"], "one tap, one sound");
        // Both let go: the next hold is one of its own.
        ui.send("tbtn 12 y down\ntbtn 11 y down\ntbtn 11 y up");
        assert_eq!(lens_picks(&ui.sees(ALL_CLEARED)), NO_PICKS);
        ui.send("tbtn 12 y up");
    }

    /// A controller pulled with Y down, in the order its reader tells it (`pad::Held::disconnect`) and in both button layouts:
    /// no filter goes, nothing is said and nothing sounds. Another controller that goes away leaves the Y that is down alone.
    #[test]
    fn a_pulled_controller_clears_nothing_on_the_lens_and_ends_only_its_own_y() {
        use pocket_ui::button_layout::{ButtonLayout, Remap};
        use pocket_ui::pad::{Button, Held, PadEvent};
        let mut ui = lens_card("lens-y-pulled");
        let (one, two) = pick_two(&mut ui);
        sounds(&mut ui);
        for (layout, physical) in [(ButtonLayout::Nintendo, Button::West), (ButtonLayout::Xbox, Button::North)] {
            let (mut held, mut remap) = (Held::default(), Remap::default());
            let down = PadEvent::Button { source: 11, button: physical, pressed: true };
            held.observe(&down);
            let mut events = vec![down];
            events.extend(held.disconnect(11));
            let lines: Vec<String> = events
                .into_iter()
                .map(|e| match remap.event_with(layout, e) {
                    PadEvent::Button { source, button: Button::West, pressed } => format!("tbtn {source} y {}", if pressed { "down" } else { "up" }),
                    PadEvent::Disconnected { source } => format!("tdisconnect {source}"),
                    other => panic!("{layout:?}: {other:?}"),
                })
                .collect();
            ui.send(&lines.join("\n"));
            std::thread::sleep(PAST_CLEAR_HOLD);
            assert_eq!(sounds(&mut ui), Vec::<String>::new(), "{layout:?}");
            let text = ui.frame();
            assert!(lens_picks(&text) == two && !text.contains(ALL_CLEARED), "{layout:?}: {text}");
            ui.send("tconnect 11 builtin Pocket");
        }
        // The other controller goes: the tap here is still a tap, the hold still a hold.
        ui.send("tbtn 11 y down\ntdisconnect 12\ntbtn 11 y up");
        ui.wait_frame(|f| lens_picks(f) == one);
        ui.send("tconnect 12 bt:lens-proof Pro Controller\ntbtn 11 y down\ntdisconnect 12");
        assert_eq!(lens_picks(&ui.sees(ALL_CLEARED)), NO_PICKS);
        ui.send("tbtn 11 y up");
    }

    /// A tap on the lower screen that touches nothing there, and a remote's sheet opening over the page, end a held Y too:
    /// both reach the App past the upper screen's touches and the pads.
    #[test]
    fn a_held_y_on_the_lens_ends_with_a_lower_screen_tap_and_under_the_tv_sheet() {
        let mut ui = lens_card("lens-y-covered");
        let (_, two) = pick_two(&mut ui);
        ui.send("tbtn 11 y down\npage lower-tap");
        std::thread::sleep(PAST_CLEAR_HOLD);
        let text = ui.frame();
        assert!(lens_picks(&text) == two && !text.contains(ALL_CLEARED), "Y still down: {text}");
        ui.send("tbtn 11 y up");
        assert_eq!(lens_picks(&ui.frame()), two, "Y let go");

        ui.send("tbtn 11 y down\npage tv-sheet");
        ui.sees("More actions");
        std::thread::sleep(PAST_CLEAR_HOLD);
        assert!(!ui.frame().contains(ALL_CLEARED), "Y still down under the sheet");
        ui.send("tbtn 11 y up\nb");
        let text = ui.wait_frame(|f| !f.contains("More actions"));
        assert!(lens_picks(&text) == two && !text.contains(ALL_CLEARED), "the sheet closed: {text}");
    }

    /// A finger on the bar's "Y Clear" does what the word says: the highlighted filter, never all of them.
    #[test]
    fn a_tap_on_the_lens_s_clear_hint_clears_the_highlighted_filter() {
        let mut ui = lens_card("lens-y-touch");
        let (one, _) = pick_two(&mut ui);
        let record = nav_record(&mut ui);
        let hint = |record: &str| -> Option<(f32, f32)> {
            record.lines().find_map(|l| {
                let v: Vec<&str> = l.splitn(6, '\t').collect();
                let n = |i: usize| v[i].parse::<f32>().unwrap();
                (v.get(4..6) == Some(&["‹nav:hint›Y", "Clear"][..])).then(|| ((n(0) + n(2)) / 2.0 / 1240.0, (n(1) + n(3)) / 2.0 / 1080.0))
            })
        };
        let (x, y) = hint(&record).unwrap_or_else(|| panic!("no Y Clear in the bar:\n{record}"));
        ui.send(&format!("tap {x:.4} {y:.4}"));
        ui.wait_frame(|f| lens_picks(f) == one);
        std::thread::sleep(PAST_CLEAR_HOLD);
        let text = ui.frame();
        assert!(lens_picks(&text) == one && !text.contains(ALL_CLEARED), "{text}");
        // This filter has nothing to clear now: no Y in the bar that a finger would press for nothing.
        assert_eq!(hint(&nav_record(&mut ui)), None);
    }

    /// A string on the Lens: its middle in pixels, and what it says.
    type LensRow = ((f32, f32), String);

    /// The strings of one of the Lens's columns, top to bottom; and the string on the focus mark, empty when it is in the other.
    fn lens_rows(record: &str, left: bool) -> (Vec<LensRow>, String) {
        let (mut rows, mut focus) = (Vec::<LensRow>::new(), None);
        for l in record.lines().filter(|l| !l.starts_with('@')) {
            let v: Vec<&str> = l.splitn(5, '\t').collect();
            let n: Vec<f32> = v.iter().take(4).filter_map(|x| x.parse().ok()).collect();
            let (&[x0, y0, x1, y1], Some(&text)) = (&n[..], v.get(4)) else { continue };
            if text == pocket_ui::nav_probe::FOCUS {
                focus = Some((y0, y1, x0, x1));
            } else if !text.starts_with('‹') && y0 > 230.0 && y1 < 1000.0 && (x0 < 400.0) == left && text.parse::<u32>().is_err() {
                rows.push((((x0 + x1) / 2.0, (y0 + y1) / 2.0), text.to_string()));
            }
        }
        rows.sort_by(|a, b| a.0 .1.total_cmp(&b.0 .1));
        let on = focus.and_then(|(y0, y1, x0, x1)| rows.iter().find(|((x, y), _)| (y0..y1).contains(y) && (x0..x1).contains(x)));
        let on = on.map_or(String::new(), |r| r.1.clone());
        (rows, on)
    }

    /// The Lens lists what has no games last, and a finger selects the row it touches there, not the one that stood in its
    /// place before: Sega CD's one unknown game leaves Family without any.
    #[test]
    fn a_tap_on_a_lens_row_selects_what_is_listed_there_after_a_pick_moved_it() {
        let mut ui = lens_card("lens-rows-touch");
        let read = lens_rows;
        let names = |rows: &[LensRow]| rows.iter().map(|r| r.1.clone()).collect::<Vec<_>>();
        let (before, on) = read(&nav_record(&mut ui), true);
        assert_eq!((names(&before)[..2].join(" ").as_str(), on.as_str()), ("System Family", "System"));
        ui.send("right\ndown\na\nleft");
        ui.wait_frame(|f| lens_picks(f) != NO_PICKS);
        let (after, on) = read(&nav_record(&mut ui), true);
        assert_eq!((names(&after)[0].as_str(), on.as_str()), ("System", "System"));
        let family = names(&after).iter().position(|n| n == "Family").unwrap_or_else(|| panic!("no Family: {after:?}"));
        let status = names(&after).iter().position(|n| n == "Status").unwrap_or_else(|| panic!("no Status: {after:?}"));
        assert!(status < family, "what has games comes first: {after:?}");
        // A finger where the frame shows `name` now (a list scrolls with its selection), then the row the focus is on.
        let tap = |ui: &mut Driver, name: &str, left: bool| {
            let (rows, _) = read(&nav_record(ui), left);
            let ((x, y), _) = rows.iter().find(|r| r.1 == name).unwrap_or_else(|| panic!("no {name}: {rows:?}"));
            ui.send(&format!("tap {:.4} {:.4}", x / 1240.0, y / 1080.0));
        };
        for name in ["Family", "Status", "System", "Status"] {
            tap(&mut ui, name, true);
            ui.wait(|d| read(&nav_record(d), true).1 == name);
        }
        // A second tap opens its values, a tap on one of them ticks the one listed there.
        tap(&mut ui, "Status", true);
        ui.wait(|d| read(&nav_record(d), false).1 == "Not started");
        let one = lens_picks(&ui.frame());
        tap(&mut ui, "Not started", false);
        ui.wait_frame(|f| lens_picks(f) == format!("{one} · not started"));
    }

    /// The Lens of `lens_card` with a status on every game and the system of the one Sega CD game picked: Status lists
    /// "Not started" (that game), then "Playing now" and "Completed", which only the Game Boy has.
    fn lens_on_sega_cd(name: &str) -> Driver {
        let mut ui = lens_card(name);
        set_status(&mut ui, "playing", "gb/Super Mario Land (World).gb");
        set_status(&mut ui, "completed", "gb/Tetris (World).gb");
        ui.send("right\ndown\na\nleft");
        ui.wait_frame(|f| lens_picks(f) == "Mega-CD");
        ui
    }

    /// The driver's line for a status set in the browser, with the index made anew.
    fn status_line(ui: &Driver, status: &str, file: &str) -> String {
        format!("page status:{status}:{}", ui.card.tmp.join(file).display())
    }

    fn set_status(ui: &mut Driver, status: &str, file: &str) {
        let line = status_line(ui, status, file);
        ui.send(&line);
    }

    /// A finger and a new index: the index comes while the finger is down, and it goes up before the new rows are painted or
    /// after; or the whole tap comes before they are.
    const FINGER_AND_INDEX: [&str; 3] = ["down index up", "down index paint up", "index down up"];

    /// Sends the steps in one go: the finger's halves at `at`, "paint", and what the others stand for. The finger is down for
    /// 200 ms of its own clock (`UserEvent::TestFinger`), so it is a tap however long the host takes for what comes between.
    fn finger_steps(ui: &mut Driver, steps: &str, at: &str, others: &[(&str, &str)]) {
        let line = |step| match step {
            "paint" => "present".to_string(),
            "down" => format!("finger down {at} 0"),
            "up" => format!("finger up {at} 200"),
            other => others.iter().find(|o| o.0 == other).unwrap_or_else(|| panic!("{steps}: what is {other}?")).1.to_string(),
        };
        let lines = steps.split(' ').map(line).collect::<Vec<_>>().join("\n");
        ui.send(&lines);
    }

    /// The same steps without the new index have to be a tap that counts: else the finger that picks nothing proves nothing.
    fn finger_without_index(ui: &mut Driver, order: &str, at: &str) {
        let steps = order.split(' ').filter(|s| *s != "index").collect::<Vec<_>>().join(" ");
        finger_steps(ui, &steps, at, &[]);
    }

    const CD: &str = "segacd/Pocket CD Demo (USA).cue";

    /// What the Lens shows once everything sent so far is done: its picks, the facet or value the selection is on, and
    /// whether that is one of the values.
    fn lens_stands(ui: &mut Driver) -> (String, String, bool) {
        let record = nav_record(ui);
        let text: Vec<&str> = record.lines().filter(|l| !l.starts_with('@')).filter_map(|l| l.split('\t').nth(4)).collect();
        let picks = lens_picks(&text.join("\n"));
        let (facet, value) = (lens_rows(&record, true).1, lens_rows(&record, false).1);
        let in_values = !value.is_empty();
        (picks, if in_values { value } else { facet }, in_values)
    }

    /// The driver's place of a row of the Lens as it is painted now.
    fn lens_place(ui: &mut Driver, name: &str, left: bool) -> String {
        let (rows, _) = lens_rows(&nav_record(ui), left);
        let ((x, y), _) = rows.iter().find(|r| r.1 == name).unwrap_or_else(|| panic!("no {name}: {rows:?}"));
        format!("{:.4} {:.4}", x / 1240.0, y / 1080.0)
    }

    /// Down on the Lens's facets until the selection is on `facet`.
    fn lens_walk_to(ui: &mut Driver, facet: &str) {
        for _ in 0..22 {
            if lens_stands(ui).1 == facet {
                return;
            }
            ui.send("down");
        }
        panic!("no {facet} on the Lens");
    }

    /// A finger is on a value while the index changes (a status set in the browser) and the values change places under it: it
    /// picks nothing (`FINGER_AND_INDEX`). The next tap counts again.
    #[test]
    fn a_finger_on_a_lens_value_picks_nothing_when_the_list_changes_under_it() {
        let mut ui = lens_on_sega_cd("lens-finger-value");
        lens_walk_to(&mut ui, "Status");
        ui.send("right");
        for order in FINGER_AND_INDEX {
            set_status(&mut ui, "not_started", CD);
            let at = lens_place(&mut ui, "Playing now", false);
            finger_without_index(&mut ui, order, &at);
            assert_eq!(lens_stands(&mut ui), ("Mega-CD".into(), "Playing now".into(), true), "{order}: a tap");
            ui.send("up");
            assert_eq!(lens_stands(&mut ui), ("Mega-CD".into(), "Not started".into(), true));
            // "Playing now" goes to the top; "Not started", selected, takes the row under the finger.
            let change = status_line(&ui, "playing", CD);
            finger_steps(&mut ui, order, &at, &[("index", &change)]);
            assert_eq!(lens_stands(&mut ui), ("Mega-CD".into(), "Not started".into(), true), "{order}");
            let names: Vec<String> = lens_rows(&nav_record(&mut ui), false).0.into_iter().map(|r| r.1).collect();
            assert_eq!(names, ["Playing now", "Not started", "Completed"]);
        }
        // The next tap goes where it says, and a second one there ticks it.
        let at = lens_place(&mut ui, "Playing now", false);
        ui.send(&format!("tap {at}"));
        assert_eq!(lens_stands(&mut ui), ("Mega-CD".into(), "Playing now".into(), true));
        ui.send(&format!("tap {at}"));
        assert_eq!(lens_stands(&mut ui), ("Mega-CD · playing now".into(), "Playing now".into(), true));
    }

    /// The value under the finger goes with the index, and another one takes the selection: the finger does not tick that one.
    #[test]
    fn a_finger_on_a_lens_value_that_goes_does_not_pick_its_neighbour() {
        let mut ui = lens_on_sega_cd("lens-finger-gone");
        lens_walk_to(&mut ui, "Status");
        ui.send("right\ndown");
        assert_eq!(lens_stands(&mut ui).1, "Playing now");
        for order in FINGER_AND_INDEX {
            set_status(&mut ui, "playing", "gb/Super Mario Land (World).gb");
            ui.send("up\nup\ndown");
            let at = lens_place(&mut ui, "Playing now", false);
            finger_without_index(&mut ui, order, &at);
            assert_eq!(lens_stands(&mut ui).0, "Mega-CD · playing now", "{order}: a tap");
            ui.send("a");
            assert_eq!(lens_stands(&mut ui), ("Mega-CD".into(), "Playing now".into(), true));
            let change = status_line(&ui, "completed", "gb/Super Mario Land (World).gb");
            finger_steps(&mut ui, order, &at, &[("index", &change)]);
            assert_eq!(lens_stands(&mut ui), ("Mega-CD".into(), "Completed".into(), true), "{order}");
        }
        let at = lens_place(&mut ui, "Completed", false);
        ui.send(&format!("tap {at}"));
        assert_eq!(lens_stands(&mut ui).0, "Mega-CD · completed");
    }

    /// The same on the left: a facet that gets games again moves the ones below it while a finger is on one of them.
    #[test]
    fn a_finger_on_a_lens_facet_moves_nothing_when_the_facets_change_places() {
        let mut ui = lens_card("lens-finger-facet");
        set_status(&mut ui, "playing", CD);
        set_status(&mut ui, "completed", "gb/Tetris (World).gb");
        lens_walk_to(&mut ui, "Status");
        // Playing now: only the Sega CD game, which has no family.
        ui.send("right\ndown\na\nleft");
        ui.wait_frame(|f| lens_picks(f) == "Playing now");
        let names = |ui: &mut Driver| lens_rows(&nav_record(ui), true).0.into_iter().map(|r| r.1).collect::<Vec<_>>();
        let before = names(&mut ui);
        let row = |names: &[String], name: &str| names.iter().position(|n| n == name);
        let status = row(&before, "Status").unwrap();
        assert!(row(&before, "Family").is_none_or(|f| f > status), "{before:?}");
        let below = before[status + 1].clone();
        for order in FINGER_AND_INDEX {
            set_status(&mut ui, "not_started", "gb/Tetris (World).gb");
            assert_eq!(names(&mut ui), before);
            let at = lens_place(&mut ui, &below, true);
            finger_without_index(&mut ui, order, &at);
            assert_eq!(lens_stands(&mut ui), ("Playing now".into(), below.clone(), false), "{order}: a tap");
            ui.send("up");
            assert_eq!(lens_stands(&mut ui), ("Playing now".into(), "Status".into(), false));
            let change = status_line(&ui, "playing", "gb/Tetris (World).gb");
            finger_steps(&mut ui, order, &at, &[("index", &change)]);
            assert_eq!(lens_stands(&mut ui), ("Playing now".into(), "Status".into(), false), "{order}");
            // (The list scrolls with its selection: what came above it may be out of sight.)
            let after = names(&mut ui);
            assert_ne!(after, before, "the facets changed places");
            assert_ne!(after.get(status + 1), Some(&below), "another one under the finger");
        }
        let at = lens_place(&mut ui, &below, true);
        ui.send(&format!("tap {at}"));
        assert_eq!(lens_stands(&mut ui), ("Playing now".into(), below, false));
    }

    /// The index changes while SELECT's orders or X's keyboard is over the Lens: back on it, the selection stands where it
    /// shows, and a button that does nothing there is silent.
    #[test]
    fn the_lens_stands_where_it_shows_after_an_index_made_under_its_sheet() {
        // From the values, and from the filters, where X saves; then a button that does nothing there.
        for (name, open, back, at, nothing) in
            [("order", "select", "b", "Not started", "right"), ("chosen", "select", "down\na", "Not started", "right"), ("saved", "x", "start", "Status", "left")]
        {
            let mut ui = lens_on_sega_cd(&format!("lens-back-{name}"));
            lens_walk_to(&mut ui, "Status");
            if at != "Status" {
                ui.send("right");
            }
            assert_eq!(lens_stands(&mut ui).1, at);
            ui.send(open);
            ui.wait(|d| !status_of(d).contains("\tplace=curator:Lens\t"));
            // "Not started" goes from the first row to the second.
            set_status(&mut ui, "playing", CD);
            ui.send(back);
            ui.wait(|d| status_of(d).contains("\tplace=curator:Lens\t"));
            assert_eq!(lens_stands(&mut ui).1, at, "{name}");
            sounds(&mut ui);
            ui.send(nothing);
            assert_eq!(sounds(&mut ui), Vec::<String>::new(), "{name}");
            assert_eq!(lens_stands(&mut ui).1, at, "{name}");
            ui.send("up");
            assert_eq!(sounds(&mut ui), ["sound:Nav"], "{name}");
            let above = lens_stands(&mut ui).1;
            assert!(if at == "Status" { above != at } else { above == "Playing now" }, "{name}: {above}");
        }
    }

    /// The driver's finger keeps its own time: with the host slower than a tap may last (`TAP_MAX`) it is still a tap, and one
    /// that stays longer by its clock is none.
    #[test]
    fn the_driver_s_finger_is_a_tap_by_its_own_clock() {
        let mut ui = lens_on_sega_cd("lens-finger-clock");
        lens_walk_to(&mut ui, "Status");
        ui.send("right");
        let at = lens_place(&mut ui, "Playing now", false);
        assert_eq!(lens_stands(&mut ui).1, "Not started");
        let long = pocket_ui::touch::TAP_MAX + Duration::from_millis(1);
        ui.send(&format!("finger down {at} 0\nfinger up {at} {}", long.as_millis()));
        assert_eq!(lens_stands(&mut ui).1, "Not started", "a finger that rests");
        finger_steps(&mut ui, "down paint", &at, &[]);
        std::thread::sleep(long * 2);
        finger_steps(&mut ui, "up", &at, &[]);
        assert_eq!(lens_stands(&mut ui).1, "Playing now", "a tap on a slow host");
    }

    /// The middle of `text` where the frame shows it now, for the driver's finger.
    fn text_place(ui: &mut Driver, text: &str) -> String {
        let record = nav_record(ui);
        let place = record.lines().filter(|l| !l.starts_with('@')).find_map(|l| {
            let v: Vec<&str> = l.splitn(5, '\t').collect();
            let n: Vec<f32> = v.iter().take(4).filter_map(|x| x.parse().ok()).collect();
            let &[x0, y0, x1, y1] = &n[..] else { return None };
            (v.get(4) == Some(&text)).then(|| format!("{:.4} {:.4}", (x0 + x1) / 2.0 / 1240.0, (y0 + y1) / 2.0 / 1080.0))
        });
        place.unwrap_or_else(|| panic!("no {text}:\n{record}"))
    }

    /// What the sheet or the keyboard over the Lens shows, with its focus; not the notices over it, which come and go by
    /// themselves (a tip in the strip at the top, the shelf saved just before).
    fn sheet_stands(ui: &mut Driver) -> Vec<String> {
        let notice = |l: &str| l.contains("Saved “") || l.split('\t').nth(3).and_then(|y1| y1.parse::<f32>().ok()).is_some_and(|y1| y1 < 100.0);
        nav_record(ui).lines().filter(|l| !l.starts_with('@') && !notice(l)).map(String::from).collect()
    }

    /// A finger goes down on the Lens or on what SELECT and X open over it, buttons change between the two, and it goes up on
    /// the other one: it picks nothing on either, also when a new index moved the Lens's rows meanwhile, and also when the
    /// whole tap comes before the other one is painted. The next tap counts again on both.
    #[test]
    fn a_finger_picks_nothing_when_the_lens_and_its_sheet_change_places_under_it() {
        // What opens it, what leaves it, a place on it that a tap changes something at.
        for (name, open, back, on_it) in [("order", "select", "b", "Most played first"), ("name", "x", "start", "g")] {
            let mut ui = lens_on_sega_cd(&format!("lens-finger-{name}"));
            lens_walk_to(&mut ui, "Status");
            // X saves from the filters; on a value it excludes.
            let filters = name == "name";
            let stands = || if filters { ("Mega-CD".to_string(), "Status".to_string(), false) } else { ("Mega-CD".into(), "Not started".into(), true) };
            if !filters {
                ui.send("right");
            }
            let here = |ui: &Driver| status_of(ui).contains("\tplace=curator:Lens\t");
            if filters {
                // Save shelf turns into Exclude under a finger that is down on it: it does neither.
                let save = text_place(&mut ui, "‹nav:hint›X\tSave shelf");
                finger_steps(&mut ui, "down values paint up", &save, &[("values", "right")]);
                assert_eq!(lens_stands(&mut ui), ("Mega-CD".into(), "Not started".into(), true), "nothing excluded");
                assert!(here(&ui), "nothing saved");
                ui.send("left");
            }
            // Once there and back: X saves the shelf, and the Lens goes on as that shelf's from here on.
            ui.send(open);
            ui.wait(|d| !here(d));
            let sheet_at = text_place(&mut ui, on_it);
            ui.send(back);
            ui.wait(|d| here(d));

            let playing = status_line(&ui, "playing", CD);
            let others = [("open", open), ("back", back), ("index", playing.as_str())];
            // Up again on the Lens.
            for steps in [
                "down open index back paint up",
                "down open paint index back paint up",
                "down open index paint back up",
                "open down index back paint up",
                "open paint down index back paint up",
                "open paint index back down up",
            ] {
                set_status(&mut ui, "not_started", CD);
                let row = lens_place(&mut ui, "Playing now", false);
                for at in [&row, &sheet_at] {
                    set_status(&mut ui, "not_started", CD);
                    assert_eq!(lens_stands(&mut ui), stands());
                    finger_steps(&mut ui, steps, at, &others);
                    assert_eq!(lens_stands(&mut ui), stands(), "{name}, {steps}, at {at}");
                    assert!(here(&ui), "{name}, {steps}, at {at}");
                }
            }
            // Up on the sheet or the keyboard: it stands as it opened.
            set_status(&mut ui, "not_started", CD);
            let row = lens_place(&mut ui, "Playing now", false);
            ui.send(open);
            ui.wait(|d| !here(d));
            let sheet = sheet_stands(&mut ui);
            ui.send(back);
            ui.wait(|d| here(d));
            for steps in ["down open paint up", "down open up", "open down up"] {
                for at in [&row, &sheet_at] {
                    finger_steps(&mut ui, steps, at, &others);
                    assert_eq!(sheet_stands(&mut ui), sheet, "{name}, {steps}, at {at}");
                    ui.send(back);
                    ui.wait(|d| here(d));
                    assert_eq!(lens_stands(&mut ui), stands(), "{name}, {steps}, at {at}");
                }
            }
            // The next tap counts on both, once each is painted.
            finger_steps(&mut ui, "open paint down up", &sheet_at, &others);
            assert_ne!(sheet_stands(&mut ui), sheet, "{name}: a tap on it");
            ui.send(back);
            ui.wait(|d| here(d));
            if filters {
                // From the filters a tap on a value opens them first.
                finger_steps(&mut ui, "paint down up", &row, &others);
                assert_eq!(lens_stands(&mut ui), ("Mega-CD".into(), "Not started".into(), true), "{name}");
            }
            finger_steps(&mut ui, "paint down up", &row, &others);
            assert_eq!(lens_stands(&mut ui), ("Mega-CD".into(), "Playing now".into(), true), "{name}");
            finger_steps(&mut ui, "down up", &row, &others);
            assert_eq!(lens_stands(&mut ui), ("Mega-CD · playing now".into(), "Playing now".into(), true), "{name}");
        }
    }

    /// The driver's `POCKETUI_POWEROFF_CMD`: records immediately whether `run-game.quit` already existed at the moment
    /// poweroff was invoked (into `power.quit-before`, before any delay so the write guard can never hide an early
    /// poweroff), then creates `power.log` and writes its line 0.2 s later so any test reading `power.log` before a
    /// whole line lands fails reliably (`Driver::written`).
    fn poweroff_cmd(tmp: &Path) -> String {
        format!(
            "q=no; [ -s '{quit}' ] && q=yes; printf '%s\\n' \"$q\" >> '{seen}'; : >> '{log}'; sleep 0.2; echo poweroff >> '{log}'",
            quit = tmp.join("run-game.quit").display(),
            seen = tmp.join("power.quit-before").display(),
            log = tmp.join("power.log").display(),
        )
    }

    struct Driver {
        card: Card,
        child: std::process::Child,
        nav: Option<PathBuf>,
    }
    /// Writes an executable in a child, as testutil::write_executable does: another test's fork must not inherit a
    /// descriptor that can write it (ETXTBSY).
    fn executable(path: &Path, body: &str) {
        super::fixture_executable::publish(path, body).unwrap();
    }

    impl Driver {
        fn new(name: &str, onboarded: bool) -> Self {
            Self::start(name, onboarded, |_, _| {})
        }

        /// `new`, with `prepare` adding to the card and the command before the UI starts (programs on PATH).
        fn start(name: &str, onboarded: bool, prepare: impl FnOnce(&Path, &mut Command)) -> Self {
            let card = Card::new(name);
            let data = card.tmp.join("data");
            std::fs::create_dir_all(&data).unwrap();
            // An onboarded card has seen this version's "New in" cards (9.9.9: never newer than the build), so a version
            // bump does not put them over every journey.
            if onboarded {
                std::fs::write(data.join("settings.json"), r#"{"onboarded":true,"seen_version":"9.9.9","theme":"shelf","motion":"off","art":"off"}"#).unwrap();
            }
            executable(
                &card.tmp.join("run-game"),
                r#"#!/bin/sh
echo $$ > "$0.pid"
# In pocket-core's place: it answers the orders of its command pipe.
if [ -n "$POCKET_HANDOFF_FD" ]; then exec python3 -I "$0.core" "$0"; fi
printf 'started\n' > "$0.started"
trap 'printf "quit\n" > "$0.quit"; exit 0' TERM INT
# Bounded (about 2 minutes): a stand-in can never outlive its test, whatever killed the test.
i=0
while [ "$i" -lt 2400 ]; do sleep 0.05; i=$((i+1)); done
"#,
            );
            // Whoever made the pipe before listens to it (`Commands`), and ends this game after its answer.
            std::fs::write(card.tmp.join("run-game.core"), r#"import os, pathlib, select, signal, sys, tempfile, time
me = pathlib.Path(sys.argv[1])
tmp = pathlib.Path(tempfile.gettempdir())
def end(*_):
    (me.parent / 'run-game.quit').write_text('quit\n')
    os._exit(0)
signal.signal(signal.SIGTERM, end)
signal.signal(signal.SIGINT, end)
fifo = tmp / 'pocket-core.cmd'
mine = not fifo.exists() or (me.parent / 'run-game.mine').exists()
if mine:
    if not fifo.exists(): os.mkfifo(fifo)
    (me.parent / 'run-game.mine').touch()
    pipe = os.open(fifo, os.O_RDWR | os.O_NONBLOCK)
(me.parent / 'run-game.started').write_text('started\n')
stop = time.monotonic() + 120
while time.monotonic() < stop:
    if not mine or not select.select([pipe], [], [], 0.05)[0]:
        if not mine: time.sleep(0.05)
        continue
    for line in os.read(pipe, 4096).decode().splitlines():
        order = line.split()
        if len(order) == 3 and order[0] == 'quit':
            answer = tmp / 'pocket-core.exit.new'
            answer.write_text(f'{os.getpgrp()} saved - ended {order[2]}\n')
            answer.rename(tmp / 'pocket-core.exit')
            end()
"#).unwrap();
            std::fs::write(card.tmp.join("wakealarm"), "+3600").unwrap();
            let (child, nav) = Self::spawn(&card, prepare);
            let mut driver = Self { card, child, nav };
            driver.wait(|d| d.card.tmp.join("ui.in").exists());
            driver
        }

        /// The next start on the same card, as after a reboot: this pocket-ui ends, a new one starts on the same folders
        /// (`prepare` as for `start`).
        fn restart(&mut self, prepare: impl FnOnce(&Path, &mut Command)) {
            let _ = self.child.kill();
            let _ = self.child.wait();
            match std::fs::remove_file(self.card.tmp.join("ui.in")) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => panic!("the old command FIFO stays: {e}"),
                _ => {}
            }
            let (child, nav) = Self::spawn(&self.card, prepare);
            self.child = child;
            self.nav = nav;
            self.wait(|d| d.card.tmp.join("ui.in").exists());
        }

        /// pocket-ui on `card` under the test driver.
        fn spawn(card: &Card, prepare: impl FnOnce(&Path, &mut Command)) -> (std::process::Child, Option<PathBuf>) {
            let data = card.tmp.join("data");
            let log = std::fs::File::create(card.tmp.join("ui.log")).unwrap();
            let mut cmd = Command::new(env!("CARGO_BIN_EXE_pocket-ui"));
            cmd.args(["--test-driver", card.tmp.to_str().unwrap()])
                .env("POCKETUI_MOCK", "1")
                .env("POCKETUI_LANG", "en")
                .env("POCKETUI_TEXT_SIZE", "normal")
                .env("POCKETUI_VISIBLE_TEXT", card.tmp.join("frame.txt"))
                .env("POCKETUI_DATA", data)
                .env("POCKETUI_ES_SYSTEMS", card.tmp.join("es_systems.cfg"))
                .env("POCKETUI_RTC_ALARM", card.tmp.join("wakealarm"))
                .env("POCKETUI_SUSPEND_CMD", "false")
                // Check whether the running game had already quit BEFORE any delay (so the 0.2 s write guard below
                // can never mask an early poweroff), then create power.log and write its line 0.2 s later so a test
                // reading the file as soon as it exists fails every time, not only on a loaded host (`Driver::written`).
                .env("POCKETUI_POWEROFF_CMD", poweroff_cmd(&card.tmp))
                .env("POCKETUI_NO_AUTOSUSPEND", "1")
                .env("POCKETUI_NO_HISTORY", "1")
                // What pocket-ui and its game tell each other lies in the card's own folder, never in the host's /tmp.
                .env("POCKET_CORE_TEST", "1")
                .env("TMPDIR", &card.tmp)
                .env_remove("SWAYSOCK")
                .stdout(log.try_clone().unwrap())
                .stderr(log);
            if let Some(stub) = &card.stub {
                cmd.env("WAYLAND_DISPLAY", &stub.path);
            }
            prepare(&card.tmp, &mut cmd);
            // A test that dies (or is killed by the gate) takes the UI with it, and the UI takes its game (`die_with_parent`).
            unsafe {
                use std::os::unix::process::CommandExt;
                cmd.pre_exec(|| if libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL) == 0 { Ok(()) } else { Err(std::io::Error::last_os_error()) });
            }
            let nav = cmd.get_envs().find(|(key, _)| *key == "POCKETUI_NAV_PROBE").and_then(|(_, value)| value.map(PathBuf::from));
            (cmd.spawn().unwrap(), nav)
        }
        #[track_caller]
        fn wait(&mut self, mut condition: impl FnMut(&mut Self) -> bool) {
            // Polls every 5 ms, so a generous bound costs nothing when all is well; a gate under load needed more than 8 s.
            let until = Instant::now() + test_clock::timeout(Duration::from_secs(30));
            while Instant::now() < until {
                if condition(self) {
                    return;
                }
                if let Some(status) = self.child.try_wait().unwrap() {
                    panic!("UI exited ({status}): {}", self.log());
                }
                std::thread::sleep(Duration::from_millis(5));
            }
            // Once more after the deadline: a test descheduled past it may find the event already there.
            if condition(self) {
                return;
            }
            panic!(
                "journey did not finish; visible text:\n{}\nUI status:\n{}\nUI log:\n{}",
                std::fs::read_to_string(self.card.tmp.join("frame.txt")).unwrap_or_default(),
                std::fs::read_to_string(self.card.tmp.join("ui.status")).unwrap_or_else(|e| e.to_string()),
                self.log()
            );
        }
        fn log(&self) -> String {
            std::fs::read_to_string(self.card.tmp.join("ui.log")).unwrap_or_default()
        }
        /// What a command appended to `name` in the card's folder, once it holds a whole line: the power commands append
        /// with `>>`, and the shell makes the file before it writes (the driver's own wait in between). A test that waited for the file
        /// alone and read it then found it empty under load (`cartridge_mode_starts_the_lone_game_and_its_quit_powers_off`,
        /// seven times in the merge gate).
        #[track_caller]
        fn written(&mut self, name: &str) -> String {
            let path = self.card.tmp.join(name);
            let mut text = String::new();
            self.wait(|_| {
                text = std::fs::read_to_string(&path).unwrap_or_default();
                text.ends_with('\n')
            });
            text
        }
        #[track_caller]
        fn send(&mut self, commands: &str) {
            let path = std::ffi::CString::new(self.card.tmp.join("ui.in").to_str().unwrap()).unwrap();
            let mut fd = -1;
            self.wait(|_| {
                // Nonblocking open: a failed UI must never leave the test waiting for a FIFO reader forever.
                fd = unsafe { libc::open(path.as_ptr(), libc::O_WRONLY | libc::O_NONBLOCK | libc::O_CLOEXEC) };
                fd >= 0
            });
            let mut file = unsafe { std::fs::File::from_raw_fd(fd) };
            writeln!(file, "{commands}").unwrap();
        }
        #[track_caller]
        fn frame(&mut self) -> String {
            let png = self.card.tmp.join("frame.png");
            let _ = std::fs::remove_file(&png);
            if let Some(nav) = &self.nav { let _ = std::fs::remove_file(nav); }
            self.send("frame");
            // The file exists while it is still being written: wait for the PNG's last chunk (IEND + its CRC).
            self.wait(|_| std::fs::read(&png).is_ok_and(|b| b.ends_with(&[b'I', b'E', b'N', b'D', 0xae, 0x42, 0x60, 0x82])));
            // nav_probe_done follows write_png: don't let that previous capture satisfy a later nav request.
            if let Some(nav) = self.nav.clone() {
                self.wait(|_| std::fs::read_to_string(&nav).is_ok_and(|s| s.ends_with("@end\n")));
            }
            std::fs::read_to_string(self.card.tmp.join("frame.txt")).unwrap()
        }
        /// The first frame whose words satisfy `ok`.
        #[track_caller]
        fn wait_frame(&mut self, ok: impl Fn(&str) -> bool) -> String {
            let mut text = String::new();
            self.wait(|d| {
                text = d.frame();
                ok(&text)
            });
            text
        }
        #[track_caller]
        fn sees(&mut self, expected: &str) -> String {
            let mut text = String::new();
            self.wait(|d| {
                text = d.frame();
                text.contains(expected)
            });
            text
        }
        /// The first start from its language page to "Your games" (`games`: the title it waits for): A, the Wi-Fi page,
        /// B, and B again on the time zone when it is asked. Each press waits for its page.
        /// The first start's Wi-Fi page left as a player without Wi-Fi leaves it: Down to its last row, Continue
        /// (offline), A. B goes back a stage there, as on every stage.
        fn wifi_continue(&mut self) {
            self.send("down\n".repeat(20).trim_end());
            self.wait(|d| d.frame().lines().any(|l| l == "Next" || l == "Continue offline"));
            self.send("a");
        }
        fn first_start_to_games(&mut self, games: &str) {
            self.send("a");
            self.wait(|d| d.frame().lines().any(|l| l == "Wi-Fi"));
            self.wifi_continue();
            let mut page = String::new();
            self.wait(|d| {
                page = d.frame();
                page.contains(games) || page.contains("More in Settings › System › Advanced › Time.") || page.contains("Several time zones here")
            });
            if page.contains("Several time zones here") {
                // A country's list has no "keep": back to Wi-Fi, and Continue goes on (asked once).
                self.send("b");
                self.wait(|d| d.frame().lines().any(|l| l == "Wi-Fi"));
                self.wifi_continue();
            } else if !page.contains(games) {
                // The time zone's card: its first row, Looks right or Keep UTC.
                self.send("a");
            }
            self.sees(games);
        }
        fn sticker_sheet(&mut self) {
            self.send("x\nup\na");
            self.sees("Stickers");
            // With Echoes off, Stickers follows Note and Favourite.
            self.send("down\ndown\na");
            self.sees("Playing now");
        }
    }
    impl Drop for Driver {
        fn drop(&mut self) {
            // A mock game may have been left paused if an assertion failed. Its pid is named by the launch log.
            for line in self.log().lines() {
                if let Some(pid) = line.strip_prefix("test game pid ").and_then(|s| s.parse::<i32>().ok()) {
                    let cmd = std::fs::read(format!("/proc/{pid}/cmdline")).unwrap_or_default();
                    let marker = self.card.tmp.to_str().unwrap().as_bytes();
                    if cmd.windows(marker.len()).any(|part| part == marker) {
                        unsafe {
                            libc::kill(-pid, libc::SIGKILL);
                        }
                    }
                }
            }
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }

    /// A saved game must not appear over the shelf before the old-TV switch-on. Exercise the actual
    /// launch worker and rendered frame for TV and handheld systems, including Home's Continue entry. A handheld's game
    /// asks for its display switching on instead of the tube (`crt_on::LCD`).
    #[test]
    fn the_launch_picture_never_flashes_before_the_tv_switches_on() {
        for (system, continue_row, crt, reminder, preview) in [
            ("snes", false, true, false, true), ("gb", false, true, false, true),
            ("gba", false, true, false, true), ("psx", false, true, false, true),
            ("n64", false, true, false, true), ("snes", true, true, false, true),
            ("snes", false, false, false, true), ("snes", true, true, true, true),
            ("snes", true, true, true, false),
        ] {
            let mut ui = Driver::start("tv-launch-picture", true, |tmp, cmd| {
                let rom = tmp.join("Game.rom");
                std::fs::write(&rom, b"game").unwrap();
                std::fs::write(tmp.join("es_systems.cfg"), format!("<systemList><system><name>{system}</name><fullname>Fixture console</fullname><path>{}</path><extension>.rom</extension><command>true</command></system></systemList>", tmp.display())).unwrap();
                std::fs::write(tmp.join("host"), b"").unwrap();
                std::fs::write(tmp.join("data/settings.json"), format!(r#"{{"onboarded":true,"seen_version":"9.9.9","theme":"shelf","motion":"full","animations":"cozy","frames":"every","art":"off","where_was_i":true,"extras":{{"tv_switch_on":{crt}}}}}"#)).unwrap();
                let states = tmp.join("states").join(system);
                std::fs::create_dir_all(&states).unwrap();
                if !continue_row { std::fs::write(states.join("Game.pstate.auto"), b"moment").unwrap(); }
                // A colour absent from the shelf: a whole game picture of it is visible even during the fade.
                if preview {
                    let mut enc = png::Encoder::new(std::fs::File::create(states.join("Game.pstate.auto.png")).unwrap(), 8, 8);
                    enc.set_color(png::ColorType::Rgb);
                    enc.write_header().unwrap().write_image_data(&[0xff, 0x00, 0xff].repeat(64)).unwrap();
                }
                if continue_row {
                    let ago = if reminder { 23 * 86400 } else { 60 };
                    let recent = serde_json::json!([{"system":system,"name":"Game","path":rom,
                        "last_played":pocket_ui::recents::now_secs() - ago,"play_secs":7200}]);
                    std::fs::write(tmp.join("data/recents.json"), recent.to_string()).unwrap();
                }
                cmd.env("POCKETUI_HOST_BIN", tmp.join("host")).env("POCKETUI_STATES", tmp.join("states")).env("TMPDIR", tmp);
                executable(&tmp.join("run-game"), r#"#!/bin/sh
printf '%s' "${POCKET_LAUNCH_CRT-}" > "$0.crt"
printf 'started\n' > "$0.started"
sleep 30
"#);
            });
            if !continue_row {
                // The SNES's shelf shows the console's chosen name (`region_pairs`), not the list's.
                ui.sees(if system == "snes" { "Super Nintendo" } else { "Fixture console" });
                ui.send("a");
            }
            ui.sees("Game");
            // The selected case must finish turning before A can lift it into the console.
            std::thread::sleep(Duration::from_millis(500));
            ui.frame();
            if continue_row {
                // A moment arriving after the shelf read still takes Cozy/TV-on. A moment already known
                // to that read is a frozen game's direct start, with no TV-on to precede it.
                std::fs::write(ui.card.tmp.join("states").join(system).join("Game.pstate.auto"), b"moment").unwrap();
            }
            ui.send("a");
            ui.wait(|d| d.card.tmp.join("run-game.started").exists());
            // Let insertion and fade finish. The stand-in leaves pocket-ui visible, as a slow core would.
            std::thread::sleep(Duration::from_millis(1900));
            let text = ui.frame();
            let image = pocket_ui::image::load_png(&ui.card.tmp.join("frame.png")).unwrap();
            let magenta = image.px.iter().filter(|&&p| p & 0xffffff == 0xff00ff).count();
            let tv = std::fs::read_to_string(ui.card.tmp.join("run-game.crt")).unwrap();
            // A handheld's game switches its display on (no tube), a console's the old TV.
            let want = match (crt, matches!(system, "gb" | "gba")) { (false, _) => "", (true, true) => pocket_ui::crt_on::LCD, (true, false) => "1" };
            assert_eq!(tv, want, "{system}, Continue={continue_row}: wrong switch-on request: {tv:?}\n{}", ui.log());
            if !preview || (crt && !reminder) {
                assert_eq!(magenta, 0, "{system}, Continue={continue_row}: the game appeared on the shelf before TV-on");
            } else {
                assert!(magenta > image.px.len() / 4, "a preview still bridges starts without TV-on and backs the reminder: {magenta}");
            }
            assert_eq!(text.contains("Last played 3 weeks ago"), reminder && preview, "{text}");
            if reminder && !preview {
                ui.send("home");
                ui.frame();
                let status = std::fs::read_to_string(ui.card.tmp.join("ui.status")).unwrap();
                assert!(status.contains("game=paused"), "HOME must open the menu, not dismiss an invisible reminder: {status}");
            }
        }
    }

    /// The picture of an earlier session never comes up for a game that starts anew: a system without save states (a
    /// leftover state file or not), one whose moment is gone, and one whose moment belongs to another file. The same
    /// kept picture does come up where the game goes back to its moment.
    #[test]
    fn a_game_that_starts_anew_never_shows_its_last_session_s_picture() {
        for (system, moment, other_file, shown) in [
            ("pc98", false, false, false), ("pc98", true, false, false), ("tic-80", true, false, false),
            ("gb", false, false, false), ("gb", true, true, false), ("gb", true, false, true),
        ] {
            let at = format!("{system}, a moment: {moment}, of another file: {other_file}");
            let mut ui = Driver::start("fresh-launch-picture", true, |tmp, cmd| {
                let rom = tmp.join("Game.rom");
                std::fs::write(&rom, b"game").unwrap();
                std::fs::write(tmp.join("es_systems.cfg"), format!("<systemList><system><name>{system}</name><fullname>Fixture console</fullname><path>{}</path><extension>.rom</extension><command>true</command></system></systemList>", tmp.display())).unwrap();
                std::fs::write(tmp.join("host"), b"").unwrap();
                std::fs::write(tmp.join("data/settings.json"), r#"{"onboarded":true,"seen_version":"9.9.9","theme":"shelf","motion":"off","art":"off"}"#).unwrap();
                // The frame kept at the last Quit, in a colour the shelf doesn't have.
                let kept = pocket_ui::lastframe::frame_path(&tmp.join("data"), system, &rom);
                std::fs::create_dir_all(kept.parent().unwrap()).unwrap();
                let mut enc = png::Encoder::new(std::fs::File::create(kept).unwrap(), 8, 8);
                enc.set_color(png::ColorType::Rgb);
                enc.write_header().unwrap().write_image_data(&[0xff, 0x00, 0xff].repeat(64)).unwrap();
                if moment {
                    let states = tmp.join("states").join(system);
                    std::fs::create_dir_all(&states).unwrap();
                    std::fs::write(states.join("Game.pstate.auto"), b"moment").unwrap();
                }
                let mut recent = serde_json::json!({"system":system,"name":"Game","path":rom,
                    "last_played":pocket_ui::recents::now_secs() - 60,"play_secs":7200});
                if other_file {
                    recent["frozen"] = serde_json::json!({"emulator":"pocket-core","core":"other","rom_bytes":1,"rom_mtime":1,"rom_hash":1});
                }
                std::fs::write(tmp.join("data/recents.json"), serde_json::json!([recent]).to_string()).unwrap();
                cmd.env("POCKETUI_HOST_BIN", tmp.join("host")).env("POCKETUI_STATES", tmp.join("states"));
                executable(&tmp.join("run-game"), "#!/bin/sh\nprintf 'started\\n' > \"$0.started\"\nsleep 30\n");
            });
            // Continue on Home.
            ui.sees("Game");
            ui.send("a");
            ui.wait(|d| d.card.tmp.join("run-game.started").exists());
            let magenta = |ui: &mut Driver| {
                ui.frame();
                let image = pocket_ui::image::load_png(&ui.card.tmp.join("frame.png")).unwrap();
                (image.px.iter().filter(|&&p| p & 0xffffff == 0xff00ff).count(), image.px.len())
            };
            if shown {
                ui.wait(|d| { let (seen, all) = magenta(d); seen > all / 4 });
            } else {
                // The whole time the picture could come up and stay (the stand-in game shows nothing).
                for _ in 0..8 {
                    assert_eq!(magenta(&mut ui).0, 0, "{at}: the last session's picture\n{}", ui.log());
                    std::thread::sleep(Duration::from_millis(150));
                }
            }
        }
    }

    /// A Continue whose mark can't be put beside it (something else has the name) is asked about before anything starts: B
    /// leaves it, A asks again, X starts without it. The moment lies there untouched each time.
    #[test]
    fn a_continue_that_cannot_be_protected_asks_before_the_game_starts() {
        for without in [false, true] {
            let mut ui = Driver::start("unprotected-continue", true, |tmp, cmd| {
                let rom = tmp.join("Game.rom");
                std::fs::write(&rom, b"game").unwrap();
                std::fs::write(tmp.join("es_systems.cfg"), format!("<systemList><system><name>gb</name><fullname>Fixture console</fullname><path>{}</path><extension>.rom</extension><command>true</command></system></systemList>", tmp.display())).unwrap();
                std::fs::write(tmp.join("host"), b"").unwrap();
                std::fs::write(tmp.join("data/settings.json"), r#"{"onboarded":true,"seen_version":"9.9.9","theme":"shelf","motion":"off","art":"off"}"#).unwrap();
                let states = tmp.join("states/gb");
                std::fs::create_dir_all(states.join("Game.pstate.auto.z.held")).unwrap();
                pocket_ui::state_file::lay_out(&states.join("Game.pstate.auto.z"), b"moment").unwrap();
                let recent = serde_json::json!([{"system":"gb","name":"Game","path":rom,"last_played":pocket_ui::recents::now_secs() - 60,"play_secs":7200}]);
                std::fs::write(tmp.join("data/recents.json"), recent.to_string()).unwrap();
                cmd.env("POCKETUI_HOST_BIN", tmp.join("host")).env("POCKETUI_STATES", tmp.join("states"));
                executable(&tmp.join("run-game"), "#!/bin/sh\nprintf 'without=%s\\n' \"$POCKET_WITHOUT_CONTINUE\" > \"$0.part\"\nmv \"$0.part\" \"$0.started\"\nsleep 30\n");
            });
            let (auto, held) = (ui.card.tmp.join("states/gb/Game.pstate.auto.z"), ui.card.tmp.join("states/gb/Game.pstate.auto.z.held"));
            let started = ui.card.tmp.join("run-game.started");
            let moment = std::fs::read(&auto).unwrap();
            ui.sees("Game");
            ui.send("a");
            let card = ui.sees("Start without it");
            for key in ["Try again", "Start without it", "Back"] {
                assert!(card.lines().any(|l| l == key), "the question's bar has {key}: {card}");
            }
            assert!(card.split_whitespace().collect::<String>().contains("Game.pstate.auto.z.held"), "it names what is in the way: {card}");
            ui.send("b");
            ui.wait_frame(|t| !t.contains("Start without it"));
            ui.send("a");
            ui.sees("Start without it");
            assert!(!started.exists(), "nothing starts before the answer");
            if without {
                ui.send("x");
            } else {
                std::fs::remove_dir(&held).unwrap();
                ui.send("a");
            }
            ui.wait(|_| started.exists());
            assert_eq!(std::fs::read_to_string(&started).unwrap(), if without { "without=1\n" } else { "without=\n" });
            assert_eq!(std::fs::read(&auto).unwrap(), moment);
            assert_eq!(held.is_file(), !without, "the mark is on the card before the game that gets the moment");
        }
    }

    /// The shelf's look was fine and the player finds out itself: its process ends, and the same question comes up. A tries
    /// again, X starts the game without the moment. No other emulator is tried for it.
    #[test]
    fn a_player_that_cannot_protect_the_continue_brings_the_question_back() {
        let mut ui = Driver::start("unprotected-in-player", true, |tmp, cmd| {
            let rom = tmp.join("Game.rom");
            std::fs::write(&rom, b"game").unwrap();
            std::fs::write(tmp.join("es_systems.cfg"), format!("<systemList><system><name>gb</name><fullname>Fixture console</fullname><path>{}</path><extension>.rom</extension><command>true</command><emulators><emulator name=\"retroarch\"><cores><core default=\"true\">gambatte</core></cores></emulator></emulators></system></systemList>", tmp.display())).unwrap();
            std::fs::write(tmp.join("host"), b"").unwrap();
            std::fs::write(tmp.join("data/settings.json"), r#"{"onboarded":true,"seen_version":"9.9.9","theme":"shelf","motion":"off","art":"off"}"#).unwrap();
            let states = tmp.join("states/gb");
            std::fs::create_dir_all(&states).unwrap();
            pocket_ui::state_file::lay_out(&states.join("Game.pstate.auto.z"), b"moment").unwrap();
            let recent = serde_json::json!([{"system":"gb","name":"Game","path":rom,"last_played":pocket_ui::recents::now_secs() - 60,"play_secs":7200}]);
            std::fs::write(tmp.join("data/recents.json"), recent.to_string()).unwrap();
            cmd.env("POCKETUI_HOST_BIN", tmp.join("host")).env("POCKETUI_STATES", tmp.join("states"));
            let word = pocket_ui::frozen::ask(pocket_ui::libretro::Resume::Unprotected, Some(pocket_ui::moments::Blocked::InTheWay("Game.pstate.auto.z.held".into()))).unwrap();
            let error = tmp.join("pocket-core.error");
            executable(&tmp.join("run-game"), &format!("#!/bin/sh\necho \"start without=$POCKET_WITHOUT_CONTINUE\" >> \"$0.starts\"\n[ -n \"$POCKET_WITHOUT_CONTINUE\" ] && sleep 30\nprintf '%s' '{word}' > '{}'\nexit 1\n", error.display()));
        });
        let auto = ui.card.tmp.join("states/gb/Game.pstate.auto.z");
        let moment = std::fs::read(&auto).unwrap();
        let starts = ui.card.tmp.join("run-game.starts");
        let count = move || std::fs::read_to_string(&starts).unwrap_or_default();
        ui.sees("Game");
        ui.send("a");
        let card = ui.sees("Start without it");
        assert!(card.split_whitespace().collect::<String>().contains("Game.pstate.auto.z.held"), "it names what is in the way: {card}");
        assert_eq!(count(), "start without=\n", "{}", ui.log());
        ui.send("a");
        ui.wait(|_| count().lines().count() == 2);
        ui.sees("Start without it");
        ui.send("x");
        ui.wait(|_| count().ends_with("start without=1\n"));
        assert_eq!(count(), "start without=\nstart without=\nstart without=1\n", "{}", ui.log());
        assert_eq!(std::fs::read(&auto).unwrap(), moment);
    }

    /// Android: an import of saves stopped before a moment of the game was back in its place. The game doesn't start past it.
    /// With the moment gone everywhere the player is asked: A looks again, X plays without it, B goes back. While the import
    /// can't even be read there is nothing to play without yet.
    #[test]
    fn a_game_an_import_is_not_finished_with_asks_before_it_starts() {
        use pocket_ui::android_handheld::{document_key, picked};
        use pocket_ui::document_library::Document;

        let id = "primary:ROMs/gba/Game.gba";
        let key = document_key(id, "gba", false);
        let kept = format!("states/{key}/Game.pstate.auto.z.kept1");
        let start = |name: &str, journal: Vec<u8>| Driver::start(name, true, |tmp, cmd| {
            let data = tmp.join("data");
            let tree = "content://com.android.externalstorage.documents/tree/primary%3AROMs";
            let game = Document { uri: format!("{tree}/document/primary%3AROMs%2Fgba%2FGame.gba"), id: id.into(), authority: "com.android.externalstorage.documents".into(), relative: "gba/Game.gba".into(), root_name: "ROMs".into(), size: 1024, sheet: String::new() };
            let mut index = picked::Index::default();
            picked::sync(&data, &mut index, tree, &[game]).unwrap();
            index.save(&data).unwrap();
            let roms = picked::mirror_root(&data, "primary:ROMs").join("gba");
            assert!(roms.join("Game.gba").is_file());
            std::fs::write(tmp.join("es_systems.cfg"), format!("<systemList><system><name>gba</name><fullname>Fixture console</fullname><path>{}</path><extension>.gba</extension><command>true</command><emulators><emulator name=\"retroarch\"><cores><core default=\"true\">mgba</core></cores></emulator></emulators></system></systemList>", roms.display())).unwrap();
            let recent = serde_json::json!([{"system":"gba","name":"Game","path":roms.join("Game.gba"),"last_played":pocket_ui::recents::now_secs() - 60,"play_secs":7200}]);
            std::fs::write(data.join("recents.json"), recent.to_string()).unwrap();
            std::fs::create_dir_all(tmp.join("app")).unwrap();
            std::fs::write(tmp.join("app/import.commit"), &journal).unwrap();
            std::fs::write(tmp.join("host"), b"").unwrap();
            cmd.env("POCKETUI_ANDROID_PROFILE", "1").env("POCKETUI_ANDROID_FILES", tmp.join("app")).env("POCKETUI_HOST_BIN", tmp.join("host"));
        });
        let moment = b"the moment";
        let journal = serde_json::json!({
            "id": 7, "phase": "done", "remove": [format!("states/{key}")], "blocked": [key],
            "keep": [{"from": format!("states/{key}/Game.pstate.auto.z"), "to": kept, "len": moment.len(), "sha256": "0609ff9f59158e4bd76c92e8eee8ddbeb13ce92be24232a082024d0484f11598"}],
        });
        let gone = "A kept moment couldn't be found.";

        let mut ui = start("import-moment-gone", journal.to_string().into_bytes());
        let started = ui.card.tmp.join("run-game.started");
        let left = ui.card.tmp.join("app/import.commit");
        ui.sees("Game");
        ui.send("a");
        let card = ui.sees(gone);
        assert!(card.contains("Play without this moment") && card.contains("Try again"), "{card}");
        ui.send("a");
        ui.wait(|d| d.log().matches("not started, A kept moment").count() == 2);
        ui.sees(gone);
        ui.send("b");
        ui.wait_frame(|t| !t.contains(gone));
        assert!(!started.exists() && left.exists(), "B started the game or forgot the import: {}", ui.log());
        ui.send("a");
        ui.sees(gone);
        ui.send("x");
        ui.wait(|_| started.exists());
        assert!(!left.exists(), "the player's word ended it: {}", ui.log());
        drop(ui);

        // The moment is there again (a card put back): A finds it, and the game starts as if nothing had been.
        let mut ui = start("import-moment-back", journal.to_string().into_bytes());
        let started = ui.card.tmp.join("run-game.started");
        ui.sees("Game");
        ui.send("a");
        ui.sees(gone);
        let at = ui.card.tmp.join("app").join(&kept);
        std::fs::create_dir_all(at.parent().unwrap()).unwrap();
        std::fs::write(&at, moment).unwrap();
        ui.send("a");
        ui.wait(|_| started.exists());
        assert_eq!(std::fs::read(&at).unwrap(), moment);
        assert!(!ui.card.tmp.join("app/import.commit").exists());
        drop(ui);

        // What the import did can't be read: nothing is touched, and X is no way past it.
        let mut ui = start("import-unreadable", b"{ half a jour".to_vec());
        let started = ui.card.tmp.join("run-game.started");
        ui.sees("Game");
        ui.send("a");
        let waits = "still waiting for an unfinished import";
        let card = ui.sees(waits);
        assert!(!card.contains("Play without this moment") && card.contains("Try again"), "{card}");
        ui.send("x");
        assert!(ui.frame().contains(waits));
        assert!(!started.exists(), "{}", ui.log());
        assert_eq!(std::fs::read(ui.card.tmp.join("app/import.commit")).unwrap(), b"{ half a jour");
    }

    /// A picture asked for through the FIFO and the status file agree at once: whoever reads the status right after the
    /// frame (a helper deciding what its next press means, `docs/DEVICE-TESTS.md`) never sees the page before the press.
    /// Was a flake of the launch-picture journey: HOME, frame, then `game=playing` for a menu already painted.
    #[test]
    fn the_status_file_already_says_what_the_frame_just_painted() {
        let mut ui = Driver::new("status-with-frame", true);
        ui.sees("Game Boy");
        ui.send("a\na");
        ui.wait(|d| d.card.tmp.join("run-game.started").exists());
        ui.wait(|d| std::fs::read_to_string(d.card.tmp.join("ui.status")).is_ok_and(|s| s.split('\t').any(|f| f == "game=playing")));
        for round in 0..40 {
            for (press, game) in [("home", "game=paused"), ("home", "game=playing")] {
                ui.send(press);
                ui.frame();
                let status = std::fs::read_to_string(ui.card.tmp.join("ui.status")).unwrap();
                assert!(status.split('\t').any(|f| f == game), "round {round}, after {press}: the frame shows it, the status says {status}");
            }
        }
    }

    /// A newer pocket-ui is said once on the free shelf (`POCKETUI_UPDATE_HINT` stands in for the signed list): A goes
    /// to Settings → System → Updates, B only closes it, and neither brings it back.
    fn update_ready(name: &str) -> Driver {
        Driver::start(name, true, |_, cmd| {
            cmd.env("POCKETUI_UPDATE_HINT", "99.0.0");
        })
    }

    #[test]
    fn the_frame_dump_holds_a_short_walk_frame_by_frame_on_a_fixed_60_fps_clock() {
        // POCKETUI_FRAME_DUMP (docs/dev/environment.md): videos of the real device, where a screen recorder keeps only
        // 13-56 of the 60 pictures a second. One picture per sixtieth on the UI's own fixed clock, however slowly this
        // machine paints, and the press written down with the frame it happened in.
        let mut d = Driver::start("frame-dump", true, |tmp, cmd| {
            // With its animations, as a player has them (the driver turns them off for still pictures).
            std::fs::write(tmp.join("data/settings.json"), r#"{"onboarded":true,"seen_version":"9.9.9","theme":"shelf","motion":"full","art":"off"}"#).unwrap();
            std::fs::write(tmp.join("take.txt"), "# one step right, then the glide settles\n90 right\nend 150\n").unwrap();
            cmd.env("POCKETUI_MOCK_NOW", FIXTURE_NOW)
                .env("POCKETUI_FRAME_DUMP", tmp.join("dump"))
                .env("POCKETUI_FRAME_DUMP_SCRIPT", tmp.join("take.txt"));
        });
        let dir = d.card.tmp.join("dump");
        let log = || std::fs::read_to_string(dir.join("events.log")).unwrap_or_default();
        d.wait(|_| log().lines().any(|l| l.starts_with("end ")));
        let events = log();
        assert!(events.lines().any(|l| l.starts_with("end 150 ")), "150 ticks: {events}");
        assert!(events.lines().any(|l| l == "90 script right") && events.lines().any(|l| l == "90 input Right down"), "the press at its frame: {events}");
        let frames = pocket_ui::frame_dump::read(&dir.join("frames.pfd")).unwrap();
        let ticks: Vec<u64> = frames.iter().map(|f| f.tick).collect();
        assert_eq!(ticks, (0..150).collect::<Vec<_>>(), "one frame per tick, none lost");
        for f in &frames {
            assert_eq!(f.t_ns, pocket_ui::frame_dump::tick_ns(f.tick), "the UI clock at frame {} is exactly that tick's", f.tick);
        }
        let (w, h) = (frames[0].w, frames[0].h);
        assert!(w > 0 && h > 0 && frames.iter().all(|f| (f.w, f.h) == (w, h) && f.pixels.len() == (w * h) as usize));
        let changed: Vec<usize> = (1..150).filter(|&k| frames[k].pixels != frames[k - 1].pixels).collect();
        eprintln!("frames that differ from the one before: {changed:?}");
        assert!(changed.iter().all(|&k| k < 60 || k >= 90), "nothing moves in the frames before the press: {changed:?}");
        // The cursor glides: several different pictures on the frames after the press, then it stands.
        let moving = changed.iter().filter(|&&k| k >= 90).count();
        assert!(moving >= 3, "the move is seen on {moving} frames: {changed:?}");
        assert!(frames[149].pixels == frames[148].pixels, "settled by the end: {changed:?}");
        assert!(frames[149].pixels != frames[89].pixels, "the selection moved");
        // The host script makes the video track of it: 150 pictures at 60 fps (raw here; ffmpeg isn't everywhere).
        let out = Command::new("python3").arg("-I").arg(concat!(env!("CARGO_MANIFEST_DIR"), "/scripts/frame-dump-decode.py")).arg(&dir).arg("--raw").output().unwrap();
        assert!(out.status.success(), "decode: {}", String::from_utf8_lossy(&out.stderr));
        assert_eq!(out.stdout.len(), 150 * (w * h * 3) as usize, "{}", String::from_utf8_lossy(&out.stderr));
        let at = |k: usize| &out.stdout[k * (w * h * 3) as usize..(k + 1) * (w * h * 3) as usize];
        assert!(at(60) == at(89) && at(100) != at(90), "the same pictures as the dump");
        let p = frames[100].pixels[0];
        assert_eq!(&at(100)[..3], &[(p >> 16) as u8, (p >> 8) as u8, p as u8], "as rgb24");
    }

    #[test]
    fn without_the_frame_dump_no_dump_is_written() {
        let mut d = Driver::start("no-frame-dump", true, |_, _| {});
        d.send("right");
        d.frame();
        let mut found = Vec::new();
        let mut dirs = vec![d.card.tmp.clone()];
        while let Some(dir) = dirs.pop() {
            for e in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
                let p = e.path();
                if p.is_dir() { dirs.push(p) } else if p.file_name().is_some_and(|n| n == "frames.pfd" || n == "events.log") { found.push(p) }
            }
        }
        assert!(found.is_empty(), "no dump without POCKETUI_FRAME_DUMP: {found:?}");
    }

    #[test]
    fn a_newer_pocket_ui_is_said_once_and_a_goes_to_the_updates_page() {
        let mut d = update_ready("update-hint-a");
        let text = d.sees("pocket-ui 99.0.0 is ready");
        assert!(text.contains("Updates"), "the card names the way: {text}");
        d.send("a");
        let page = d.sees("Check again");
        assert!(!page.contains("is ready"), "the card is gone on the page: {page}");
        let said = d.card.tmp.join("data").join("update-hint.json");
        d.wait(|_| std::fs::read_to_string(&said).is_ok_and(|t| t.contains("99.0.0")));
        // Back to the shelf: not said again.
        for _ in 0..3 {
            d.send("b");
        }
        let shelf = d.frame();
        assert!(!shelf.contains("is ready") && !shelf.contains("Check again"), "{shelf}");
    }

    /// Walk 03.12.2026 (RG556), item 8: back from a game, A on the shelf hit Android's "is ready" card, which installed at
    /// once and closed pocket-ui. In Android's view the card takes no press: A plays as always and closes the card (said),
    /// and the install stays on Settings › System › Updates, which the card names.
    #[test]
    fn android_update_card_leaves_a_to_the_shelf() {
        let start = |name: &str| Driver::start(name, true, |tmp, cmd| {
            // Back from a game: Home opens on it (Continue), so A plays it.
            let recents = serde_json::json!([{"system": "gb", "name": "Tobu Tobu Girl", "path": tmp.join("gb/Tobu Tobu Girl (World).gb"), "last_played": 1794100000u64, "play_secs": 60}]);
            std::fs::write(tmp.join("data/recents.json"), recents.to_string()).unwrap();
            std::fs::write(tmp.join("data/controls-card-seen"), "gb\n").unwrap();
            cmd.env("POCKETUI_UPDATE_HINT", "99.0.0").env("POCKETUI_ANDROID_PROFILE", "1");
        });
        let mut d = start("android-update-a");
        let text = d.sees("pocket-ui 99.0.0 is ready");
        assert!(text.contains("Settings › System › Updates") && !text.contains("Press A"), "{text}");
        d.send("a");
        let said = d.card.tmp.join("data").join("update-hint.json");
        d.wait(|_| std::fs::read_to_string(&said).is_ok_and(|t| t.contains("99.0.0")));
        d.wait(|ui| ui.log().lines().any(|l| l.starts_with("launch ")));
        let after = d.frame();
        assert!(!after.contains("is ready") && !after.contains("Check again"), "A neither installs nor opens Updates: {after}");
        drop(d);
        // Over another page (Settings, opened while the card is up) A only closes the card: no row behind it is chosen.
        let mut d = start("android-update-a-settings");
        d.sees("pocket-ui 99.0.0 is ready");
        d.send("start");
        d.wait(|d| status_of(d).contains("\tplace=settings"));
        let before = status_of(&d);
        d.send("a");
        d.wait(|d| !d.frame().contains("is ready"));
        let place = |s: &str| s.split('\t').find(|f| f.starts_with("place=")).map(str::to_string);
        assert_eq!(place(&status_of(&d)), place(&before), "the page stays as it was");
        assert!(!d.log().lines().any(|l| l.starts_with("launch ")));
    }

    #[test]
    fn android_file_access_keeps_an_update_waiting_until_the_sheet_closes() {
        for (name, input) in [("pad", "a"), ("touch", "tap 400 240")] {
            let mut d = update_ready(&format!("android-files-over-update-{name}"));
            d.sees("pocket-ui 99.0.0 is ready");
            d.send("page android-files:denied");
            d.sees("Read your games");
            d.send(input);
            d.frame();
            d.send("page android-files:allowed");
            let shelf = d.frame();
            assert!(shelf.contains("pocket-ui 99.0.0 is ready"), "{name}: the update can still be read and chosen: {shelf}");
            assert!(!shelf.contains("Check again"), "{name}: the permission sheet did not open updates: {shelf}");
        }
    }

    /// Reproduces the Android SAF folder-pick ordering: without All files access, `Read your games` is shown;
    /// `resumed` runs `android_files_check()` before the background `refresh_picked` finishes writing `picked.json`;
    /// once `picked.json` is saved and `UserEvent::FoldersRead` arrives, the sheet must dismiss immediately.
    /// Cancelled/failed picks and path-only entries keep the sheet open; removing the last SAF folder brings it back.
    #[test]
    fn android_files_sheet_dismisses_after_picked_folder_sync_completes() {
        use pocket_ui::android_handheld::picked;
        use pocket_ui::document_library::Document;

        let mut d = Driver::start("android-saf-dismiss", true, |_, cmd| {
            cmd.env("POCKETUI_ANDROID_PROFILE", "1").env("POCKETUI_ANDROID_FILES_DENIED", "1");
        });
        let data = d.card.tmp.join("data");
        let tree = "content://com.android.externalstorage.documents/tree/primary%3AROMs";
        let tree2 = "content://com.android.externalstorage.documents/tree/primary%3AGames";

        // 1. Denied All files access with no picked folder: sheet stands over the shelf.
        d.sees("Read your games");

        // 2. Synchronous `resumed` check before `refresh_picked` writes `picked.json`: sheet stays up.
        d.send("page android-files-check");
        assert!(d.frame().contains("Read your games"), "sheet stays up before picked.json exists");

        // 3. Cancelled picker or failed scan (`FoldersRead` with no SAF folder in `picked.json`): sheet stays up.
        d.send("folders-read");
        assert!(d.frame().contains("Read your games"), "cancelled/failed pick keeps the sheet open");

        // 4. Path-only entry without All files access (`documents == false`): sheet stays up.
        let mut index = picked::Index::default();
        picked::keep_by_path(&data, &mut index, tree);
        index.save(&data).unwrap();
        d.send("folders-read");
        assert!(d.frame().contains("Read your games"), "path-only folder without All files access keeps the sheet open");

        // 5. Background `refresh_picked` finishes writing the SAF document folder and emits `UserEvent::FoldersRead`:
        // the sheet must dismiss immediately without needing a pause/resume or restart.
        let gba = Document {
            uri: "content://com.android.externalstorage.documents/tree/primary%3AROMs/document/primary%3AROMs%2Fgba%2Fgba-test.gba".into(),
            id: "primary:ROMs/gba/gba-test.gba".into(),
            authority: "com.android.externalstorage.documents".into(),
            relative: "gba/gba-test.gba".into(),
            root_name: "ROMs".into(),
            size: 1024,
            sheet: String::new(),
        };
        picked::sync(&data, &mut index, tree, &[gba]).unwrap();
        index.save(&data).unwrap();
        d.send("folders-read");
        let shelf = d.frame();
        assert!(!shelf.contains("Read your games"), "sheet must dismiss immediately on FoldersRead once picked.json has a SAF folder: {shelf}");

        // 6. Picking a second SAF folder keeps the sheet closed.
        picked::sync(&data, &mut index, tree2, &[]).unwrap();
        index.save(&data).unwrap();
        d.send("folders-read");
        assert!(!d.frame().contains("Read your games"), "second SAF folder keeps the sheet closed");

        // 7. Losing all SAF folders while All files access is still denied brings the sheet back.
        assert!(picked::forget_others(&data, &mut index, &[]));
        index.save(&data).unwrap();
        d.send("folders-read");
        assert!(d.frame().contains("Read your games"), "losing the last SAF folder brings the sheet back");
    }

    /// All files access given only after games were played (the app installed again, the sheet closed by a picked folder): what
    /// the mirror has and this device lacks comes back at the first look with the access, and the game played meanwhile keeps
    /// its save. Only a fresh install was looked after before, and only when the sheet itself went away.
    #[test]
    fn android_saves_missing_here_come_back_when_the_access_is_given_later() {
        let (zelda, mario) = ("saves/00000000000000aa/Zelda.srm", "saves/00000000000000bb/Mario.srm");
        let env = |tmp: &Path, cmd: &mut Command, denied: &str| {
            cmd.env("POCKETUI_ANDROID_PROFILE", "1")
                .env("POCKETUI_ANDROID_FILES", tmp.join("app"))
                .env("POCKETUI_ANDROID_STORAGE", tmp.join("volumes"))
                .env("POCKETUI_ANDROID_FILES_DENIED", denied);
        };
        let mut d = Driver::start("android-late-access", true, |tmp, cmd| {
            for (at, text) in [(format!("app/{zelda}"), "one minute"), (format!("volumes/emulated/0/pocket-ui/{zelda}"), "40 hours"), (format!("volumes/emulated/0/pocket-ui/{mario}"), "all stars")] {
                let p = tmp.join(at);
                std::fs::create_dir_all(p.parent().unwrap()).unwrap();
                std::fs::write(p, text).unwrap();
            }
            env(tmp, cmd, "1");
        });
        d.sees("Read your games");
        let app = d.card.tmp.join("app");
        assert!(!app.join(mario).exists(), "nothing is read without the access");

        let tmp = d.card.tmp.clone();
        d.restart(|_, cmd| env(&tmp, cmd, "0"));
        d.wait(|_| app.join(mario).exists());
        assert_eq!(std::fs::read_to_string(app.join(mario)).unwrap(), "all stars");
        assert_eq!(std::fs::read_to_string(app.join(zelda)).unwrap(), "one minute");
        let earlier = tmp.join("volumes/emulated/0/pocket-ui/earlier-saves");
        d.wait(|_| earlier.read_dir().is_ok_and(|mut r| r.any(|e| std::fs::read_to_string(e.unwrap().path().join(zelda)).is_ok_and(|t| t == "40 hours"))));
    }

    /// Found in the 0.9 hint-bar check: "Read your games" was painted over the quick settings HOME opens (HOME is one of the keys
    /// it lets through), while the quick settings took every press after it: an unseen menu ate the player's buttons.
    /// What is on top is what takes the next press.
    #[test]
    fn the_quick_settings_home_opens_over_the_file_access_sheet_stand_in_front() {
        let mut d = Driver::start("android-files-home", true, |_, _| {});
        d.send("page android-files:denied");
        d.sees("Read your games");
        d.send("home");
        let front = d.sees("Brightness");
        assert!(!front.contains("Read your games"), "the sheet behind the quick settings is not what the player reads: {front}");
        d.send("b");
        d.sees("Read your games");
    }

    /// 17.11.2026 (Retroid Pocket Mini V2, android.6): the notice counted as said the moment it was put up, also behind
    /// Home, and Android's Recents ended the process before anyone saw it; that version was never offered again. Now a
    /// notice nobody closed comes back at the next start; once closed (B: later) it stays away, and a newer version than
    /// the one closed is a new notice.
    #[test]
    fn an_unclosed_notice_comes_back_and_a_newer_version_after_later_is_said_again() {
        let carry = |from: &Driver| std::fs::read_to_string(from.card.tmp.join("data").join("update-hint.json")).ok();
        let start = |name: &str, version: &'static str, memory: Option<String>| Driver::start(name, true, move |tmp, cmd| {
            if let Some(memory) = memory {
                std::fs::write(tmp.join("data").join("update-hint.json"), memory).unwrap();
            }
            cmd.env("POCKETUI_UPDATE_HINT", version);
        });
        // Put up, then the process ends (Recents, Android's own end) with the notice still up.
        let mut first = start("update-hint-unclosed", "99.0.0", None);
        first.sees("pocket-ui 99.0.0 is ready");
        first.frame();
        let memory = carry(&first);
        drop(first);
        assert!(!memory.as_deref().unwrap_or_default().contains("99.0.0"), "not said while nobody closed it: {memory:?}");
        // The next start says it again; B closes it, and that is remembered.
        let mut second = start("update-hint-again", "99.0.0", memory);
        second.sees("pocket-ui 99.0.0 is ready");
        second.send("b");
        let file = second.card.tmp.join("data").join("update-hint.json");
        second.wait(|_| std::fs::read_to_string(&file).is_ok_and(|t| t.contains("99.0.0")));
        let memory = carry(&second);
        drop(second);
        // A newer version than the one put off: a new notice.
        let mut third = start("update-hint-newer", "99.1.0", memory);
        let text = third.sees("pocket-ui 99.1.0 is ready");
        assert!(!text.contains("99.0.0 is ready"), "{text}");
    }

    #[test]
    fn update_status_explains_the_confirmation_and_consumed_notice() {
        let mut d = update_ready("update-status");
        d.sees("pocket-ui 99.0.0 is ready");
        let path = d.card.tmp.join("ui.status");
        d.wait(|_| std::fs::read_to_string(&path).is_ok_and(|s|
            pocket_ui::ui_status::parse(&s).iter().any(|(k, v)| k == "cover" && v.split(',').any(|c| c == "notice"))));
        let fields = || pocket_ui::ui_status::parse(&std::fs::read_to_string(&path).unwrap()).into_iter().collect::<std::collections::BTreeMap<_, _>>();
        assert_eq!(fields().get("update.notice").map(String::as_str), Some("shown"));
        assert_eq!(fields().get("update.notice.schedule").map(String::as_str), Some("waiting"));
        d.send("a");
        d.sees("Install pocket-ui 99.0.0");
        d.send("a");
        d.sees("Install now");
        d.wait(|_| fields().get("update").is_some_and(|v| v == "confirming"));
        let status = fields();
        assert_eq!(status.get("update.cancel").map(String::as_str), Some("unavailable"));
        assert_eq!(status.get("update.version").map(String::as_str), Some("99.0.0"));
        assert_eq!(status.get("update.notice.reason").map(String::as_str), Some("already-said"));
        d.send("b");
        d.sees("Check again");
        d.wait(|_| fields().get("update").is_some_and(|v| v == "idle"));
        assert!(!std::fs::read_to_string(path).unwrap().contains("mock.tar.gz"), "status contains no download address");
    }

    #[test]
    #[ignore = "timing tier: scripts/test-timing.sh (serial)"]
    fn timing_b_only_closes_the_newer_version_card() {
        let mut d = update_ready("update-hint-b");
        d.sees("pocket-ui 99.0.0 is ready");
        d.send("b");
        let shelf = d.frame();
        assert!(!shelf.contains("is ready") && !shelf.contains("Check again"), "B closes it and opens nothing: {shelf}");
        std::thread::sleep(Duration::from_millis(1500));
        assert!(!d.frame().contains("is ready"), "it does not come back");
    }

    #[test]
    #[ignore = "timing tier: scripts/test-timing.sh (serial)"]
    fn timing_a_version_that_was_said_before_is_not_said_again() {
        let mut d = Driver::start("update-hint-said", true, |tmp, cmd| {
            std::fs::write(tmp.join("data").join("update-hint.json"), r#"{"said":"99.0.0"}"#).unwrap();
            cmd.env("POCKETUI_UPDATE_HINT", "99.0.0");
        });
        std::thread::sleep(Duration::from_millis(1500));
        let shelf = d.frame();
        assert!(!shelf.contains("is ready"), "{shelf}");
    }

    /// 0.5 (the RG28XX and the R36S had no way to update without Wi-Fi): an update file on the card is said on the shelf at
    /// the start, and A goes to Updates and installs it at once (here the stand-in file is gone, so the install's own check
    /// says why, on the page); the file is remembered as said.
    #[test]
    fn an_update_file_on_the_card_is_said_once_and_a_installs_it() {
        let mut d = Driver::start("card-update-a", true, |_, cmd| {
            cmd.env("POCKETUI_CARD_UPDATE", "99.0.0");
        });
        let text = d.sees("Update to pocket-ui 99.0.0 found on the card");
        assert!(text.lines().any(|l| l == "Install"), "the card's bar: A Install: {text}");
        d.send("a");
        let page = d.sees("Copy it onto the card again");
        assert!(page.contains("Nothing was installed") && !page.contains("found on the card"), "the install ran and said why: {page}");
        let seen = d.card.tmp.join("data").join("card-update-seen");
        assert_eq!(std::fs::read_to_string(&seen).unwrap(), "mock|99.0.0");
        drop(d);
    }

    /// A file on the GAMES drive that isn't ours (here: signed by no one) is said on the shelf with its reason, through the
    /// real look, and stays where the player put it; once said (the same name, size and time), a start doesn't say it again.
    #[test]
    fn an_update_file_not_signed_by_us_is_explained_once_and_never_installed() {
        fn place(tmp: &Path, cmd: &mut Command, said: bool) {
            let games = tmp.join("games-external");
            let folder = games.join("pocket-ui-update-99.0.0-rocknix");
            std::fs::create_dir_all(&folder).unwrap();
            std::fs::write(folder.join("update.json"), br#"{"format":1,"app":{"version":"99.0.0","url":"pocket-ui-99.0.0-aarch64.tar.gz","sha256":"00","size":1}}"#).unwrap();
            std::fs::write(folder.join("update.json.sig"), "AAAA").unwrap();
            if said {
                let mtime = std::fs::metadata(&folder).unwrap().modified().unwrap().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs();
                std::fs::write(tmp.join("data/card-update-seen"), format!("{}|0|{mtime}", folder.display())).unwrap();
            }
            cmd.env("POCKETUI_CARD_PLACES", games);
        }
        let mut d = Driver::start("card-update-unsigned", true, |tmp, cmd| place(tmp, cmd, false));
        let text = d.sees("isn't signed by us");
        assert!(text.contains("Nothing was installed"), "{text}");
        assert!(d.card.tmp.join("games-external/pocket-ui-update-99.0.0-rocknix/update.json").exists(), "a refused file stays");
        drop(d);
        let mut again = Driver::start("card-update-unsigned-said", true, |tmp, cmd| place(tmp, cmd, true));
        std::thread::sleep(Duration::from_millis(2500));
        let shelf = again.frame();
        assert!(!shelf.is_empty() && !shelf.contains("isn't signed by us"), "said once: {shelf}");
    }

    #[test]
    fn r36s_fix_a_updates_open_searches_the_card_with_no_wifi_or_after_an_offline_check() {
        for (device, online_check) in [("r36s", false), ("rg35xx-plus", true)] {
            let mut d = Driver::start(device, true, |tmp, cmd| {
                let programs = tmp.join("programs");
                std::fs::create_dir_all(&programs).unwrap();
                executable(&programs.join("curl"), "#!/bin/sh\nprintf checked > \"$0.called\"\nexit 7\n");
                executable(&programs.join("ip"), "#!/bin/sh\nexit 0\n");
                cmd.env("POCKETUI_DEVICE", device)
                    .env("POCKETUI_CARD_PLACES", tmp.join("update-card"))
                    .env("PATH", format!("{}:{}", programs.display(), std::env::var("PATH").unwrap_or_default()));
            });
            d.sees("Game Boy");
            d.send("start");
            d.wait(|d| {
                d.frame();
                status_of(d).contains("place=settings:")
            });
            let groups = status_of(&d).contains("place=settings:Groups");
            d.send(if groups { "down\ndown\ndown\ndown\ndown\na" } else { "l1\nl1\nl1" });
            d.sees("Updates");
            let folder = d.card.tmp.join("update-card/pocket-ui-update-99.0.0-rocknix");
            std::fs::create_dir_all(&folder).unwrap();
            std::fs::write(folder.join("update.json"), br#"{"format":1}"#).unwrap();
            std::fs::write(folder.join("update.json.sig"), "AAAA").unwrap();
            d.send("a");
            let page = d.sees("isn't signed by us");
            assert!(page.contains("Look on the card"), "{device}: {page}");
            assert_eq!(d.card.tmp.join("programs/curl.called").exists(), online_check, "{device}");
            assert_eq!(page.contains("Check again"), online_check, "{device}: {page}");
            assert_eq!(page.contains("Check for updates automatically"), online_check, "{device}: {page}");
        }
    }

    #[test]
    fn opening_updates_checks_an_old_offer_even_with_background_checks_off() {
        let mut d = Driver::start("updates-old-offer", true, |tmp, cmd| {
            std::fs::write(tmp.join("data/update-hint.json"), r#"{"off":true}"#).unwrap();
            let programs = tmp.join("programs");
            std::fs::create_dir_all(&programs).unwrap();
            executable(&programs.join("curl"), "#!/bin/sh\nprintf checked > \"$0.called\"\nfor i in $(seq 1 500); do [ ! -f \"$0.release\" ] || break; sleep 0.02; done\nexit 7\n");
            executable(&programs.join("ip"), "#!/bin/sh\nexit 0\n");
            cmd.env("POCKETUI_UPDATE_HINT", "98.0.0")
                .env("POCKETUI_CARD_PLACES", tmp.join("update-card"))
                .env("PATH", format!("{}:{}", programs.display(), std::env::var("PATH").unwrap_or_default()));
        });
        d.sees("Game Boy");
        d.send("start");
        d.wait(|d| {
            d.frame();
            status_of(d).contains("place=settings:")
        });
        let groups = status_of(&d).contains("place=settings:Groups");
        d.send(if groups { "down\ndown\ndown\ndown\ndown\na" } else { "l1\nl1\nl1" });
        d.sees("Updates");
        d.send("a");
        d.sees("Checking for updates…");
        d.wait(|d| d.card.tmp.join("programs/curl.called").exists());
        std::fs::write(d.card.tmp.join("programs/curl.release"), "").unwrap();
        // Offline with nothing on the card: the page says so (with Wi-Fi as the other way on, `update::card::NOTHING_OFFLINE`).
        d.sees("no update file on the card");
    }

    /// 0.3.1: the notice's A lands on the page with the new version and its notes; "Install" asks first ("Install now" /
    /// "Later"), B and Later go back to the page, and nothing is installed by a single press.
    #[test]
    fn the_updates_page_asks_before_it_installs() {
        let mut d = update_ready("update-ask");
        d.sees("pocket-ui 99.0.0 is ready");
        d.send("a");
        let page = d.sees("Install pocket-ui 99.0.0");
        assert!(page.contains("Mock notes") && page.contains("Check for updates automatically"), "the version's notes and the switch are on the page: {page}");
        d.send("a");
        let ask = d.sees("Install now");
        assert!(ask.contains("Later") && !ask.contains("Check again"), "the question, nothing else to choose: {ask}");
        // B only says "Later": the page again, nothing started.
        d.send("b");
        let back = d.sees("Check again");
        assert!(back.contains("Install pocket-ui 99.0.0") && !back.contains("Installing"), "{back}");
        // And so does choosing Later.
        d.send("a");
        d.sees("Install now");
        d.send("down");
        d.send("a");
        let later = d.sees("Check again");
        assert!(!later.contains("Installing") && later.contains("Install pocket-ui 99.0.0"), "{later}");
    }

    /// 0.3.1: Updates has a switch, On by default, that turns the look off and is still off after a restart.
    #[test]
    fn the_automatic_check_is_a_switch_on_the_updates_page_and_stays_off() {
        let mut d = update_ready("update-switch");
        d.sees("pocket-ui 99.0.0 is ready");
        d.send("a");
        let page = d.sees("Check for updates automatically");
        assert!(page.lines().any(|l| l == "On"), "On by default: {page}");
        // Install, Check again, the switch.
        d.send("down\ndown");
        d.send("a");
        let off = d.wait_frame(|t| t.lines().any(|l| l == "Off"));
        assert!(off.contains("Check for updates automatically"), "{off}");
        let file = d.card.tmp.join("data").join("update-hint.json");
        d.wait(|_| std::fs::read_to_string(&file).is_ok_and(|t| t.split_whitespace().collect::<String>().contains("\"off\":true")));
        // Right turns it back on, the file forgets the Off.
        d.send("right");
        d.wait_frame(|t| !t.lines().any(|l| l == "Off"));
        d.wait(|_| std::fs::read_to_string(&file).is_ok_and(|t| !t.contains("\"off\"")));
        // Next row: the anonymous usage switch, On by default, toggles with A and Left/Right and persists.
        d.send("down");
        let usage = d.sees("Send anonymous device model and version");
        assert!(usage.contains("No ID, no game data."), "{usage}");
        d.send("a");
        d.wait_frame(|t| t.lines().any(|l| l == "Off"));
        d.wait(|_| std::fs::read_to_string(&file).is_ok_and(|t| t.split_whitespace().collect::<String>().contains("\"usage_off\":true")));
        d.send("left");
        d.wait_frame(|t| !t.lines().any(|l| l == "Off"));
        d.wait(|_| std::fs::read_to_string(&file).is_ok_and(|t| !t.contains("\"usage_off\"")));
        // Next row: Update channel, Stable by default, toggles with A/Left/Right and persists to settings.json.
        d.send("down");
        let channel = d.sees("Update channel");
        assert!(channel.lines().any(|l| l == "Stable") && channel.contains("Stable gets finished releases only."), "{channel}");
        d.send("right");
        d.wait_frame(|t| t.lines().any(|l| l == "Beta"));
        let settings_file = d.card.tmp.join("data").join("settings.json");
        d.wait(|_| std::fs::read_to_string(&settings_file).is_ok_and(|t| t.split_whitespace().collect::<String>().contains("\"update_channel\":\"beta\"")));
        d.send("a");
        d.wait_frame(|t| t.lines().any(|l| l == "Stable"));
        d.wait(|_| std::fs::read_to_string(&settings_file).is_ok_and(|t| !t.contains("\"update_channel\"")));
    }

    /// 0.3.1: switched Off, a newer version is not said at all (no request, no card).
    #[test]
    #[ignore = "timing tier: scripts/test-timing.sh (serial)"]
    fn timing_off_says_nothing_about_a_newer_version() {
        let mut d = Driver::start("update-hint-off", true, |tmp, cmd| {
            std::fs::write(tmp.join("data").join("update-hint.json"), r#"{"off":true}"#).unwrap();
            cmd.env("POCKETUI_UPDATE_HINT", "99.0.0");
        });
        std::thread::sleep(Duration::from_millis(1500));
        let shelf = d.frame();
        assert!(!shelf.contains("is ready"), "{shelf}");
    }

    #[test]
    fn headless_journeys_show_the_players_saved_light_appearance() {
        // A minute boundary can change the status clock while the two real UI processes start.
        let clockless = |t: String| t.lines().filter(|l| !(l.len() == 5 && l.as_bytes()[2] == b':')).collect::<Vec<_>>().join("\n");
        let brightness = |d: &mut Driver| {
            d.frame();
            let mut reader = png::Decoder::new(std::fs::File::open(d.card.tmp.join("frame.png")).unwrap()).read_info().unwrap();
            let mut pixels = vec![0; reader.output_buffer_size()];
            let info = reader.next_frame(&mut pixels).unwrap();
            pixels[..info.buffer_size()].iter().map(|p| u64::from(*p)).sum::<u64>() / info.buffer_size() as u64
        };
        let mut dark = Driver::start("appearance-dark", true, |tmp, _| {
            std::fs::write(tmp.join("data/settings.json"), r#"{"onboarded":true,"seen_version":"9.9.9","theme":"split","motion":"off","appearance":"dark"}"#).unwrap();
        });
        let dark_words = clockless(dark.frame());
        let dark_brightness = brightness(&mut dark);
        let mut light = Driver::start("appearance-light", true, |tmp, _| {
            std::fs::write(tmp.join("data/settings.json"), r#"{"onboarded":true,"seen_version":"9.9.9","theme":"split","motion":"off","appearance":"light"}"#).unwrap();
        });
        assert_eq!(dark_words, clockless(light.frame()), "the same game and controls remain visible in either appearance");
        assert!(brightness(&mut light) > dark_brightness + 100, "the player's Light setting must paint a light page");
        // START opens on Look; its second row is Appearance (after Layout); B out.
        dark.send("start\ndown\na\nb");
        assert_eq!(dark_words, clockless(dark.frame()), "changing Appearance comes back to the same game");
        assert!(brightness(&mut dark) > dark_brightness + 100, "a Light choice in Settings takes effect in the next capture too");
    }

    /// 0.4 took out the Minimal and Cards looks. A player who had one starts in Split (not the Shelf, whose slow launch
    /// is the opposite of their choice), is told once, and the file says "split" from then on.
    #[test]
    fn a_retired_look_starts_in_split_and_says_so_once() {
        for old in ["minimal", "cards"] {
            let mut d = Driver::start(&format!("retired-look-{old}"), true, |tmp, _| {
                std::fs::write(tmp.join("data/settings.json"), format!(r#"{{"onboarded":true,"seen_version":"9.9.9","theme":"{old}","motion":"off","art":"off"}}"#)).unwrap();
            });
            let first = d.frame();
            assert!(first.contains("Minimal and Cards were retired"), "{old}: the start says what became of the look\n{first}\n{}", std::fs::read_to_string(d.card.tmp.join("ui.log")).unwrap_or_default());
            let saved = std::fs::read_to_string(d.card.tmp.join("data/settings.json")).unwrap();
            assert!(saved.contains(r#""theme": "split""#) && saved.contains(r#""onboarded": true"#), "{old}: saved at once, the rest kept\n{saved}");
        }
    }

    /// Settings → System → Advanced → Console boot screen with the D-pad and A: Off for everyone who never touched it, A switches it On (saved
    /// for pocket-core, which reads settings.json itself) and the row's line says what it needs; A again is Off and nothing is saved.
    #[test]
    fn console_boot_screen_is_a_playing_row_that_is_off_and_saved_with_a_press() {
        let mut d = Driver::start("boot-screen-row", true, |_, _| {});
        // System is L1 x3 from Look (where START opens); Advanced is its ninth row (8 Downs), Console boot screen the third in Advanced (after Time and Screen colour).
        d.send("start\nl1\nl1\nl1\ndown\ndown\ndown\ndown\ndown\ndown\ndown\ndown\na\ndown\ndown");
        let row = d.frame();
        assert!(row.contains("Console boot screen"), "{row}");
        let saved = |d: &Driver| {
            let s: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(d.card.tmp.join("data/settings.json")).unwrap_or_else(|_| "{}".into())).unwrap();
            s["boot_screen"].as_bool().unwrap_or(false)
        };
        assert!(!saved(&d), "Off until switched on");
        d.send("a");
        let on = d.frame();
        assert!(saved(&d), "A switches it On and saves it\n{on}");
        assert!(on.contains("BIOS"), "On says it needs the player's BIOS file\n{on}");
        d.send("a");
        d.frame();
        assert!(!saved(&d), "A again: Off, nothing saved");
    }

    /// Settings → System → Advanced → Over the game with the D-pad and A: Off, FPS, FPS + sensors and round again for everyone;
    /// Pixel Path comes after FPS + sensors only with the pause menu's Pixel Path on (the Enthusiast profile's).
    #[test]
    fn over_the_game_offers_pixel_path_only_with_the_pause_menus_pixel_path() {
        for pixel_path in [false, true] {
            let mut d = Driver::start(&format!("over-game-{pixel_path}"), true, |tmp, _| {
                if pixel_path {
                    std::fs::write(tmp.join("data/curator.json"), r#"{"pixel_path":true}"#).unwrap();
                }
            });
            // System (L1 x3 from Look) → Advanced (8 Downs, A) → Over the game (3 Downs).
            d.send("start\nl1\nl1\nl1\ndown\ndown\ndown\ndown\ndown\ndown\ndown\ndown\na\ndown\ndown\ndown");
            let row = d.frame();
            assert!(row.contains("Over the game"), "{row}");
            let saved = |d: &Driver| {
                let s: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(d.card.tmp.join("data/settings.json")).unwrap()).unwrap();
                s["over_game"].as_str().unwrap_or("off").to_string()
            };
            let mut seen = Vec::new();
            for _ in 0..3 {
                d.send("a");
                let words = d.frame();
                seen.push(saved(&d));
                assert!(words.contains("Pixel Path") == (seen.last().unwrap() == "pixel"), "{pixel_path}: the row says what is set\n{words}");
            }
            let want = if pixel_path { ["fps", "sensors", "pixel"] } else { ["fps", "sensors", "off"] };
            assert_eq!(seen, want, "pixel path in the pause menu: {pixel_path}");
        }
    }

    fn new_version_over_shelf(look: &str, cover: bool) -> Driver {
        Driver::start(&format!("tour-idle-{look}"), true, |tmp, _| {
            let name = "A very long game title that keeps scrolling all the way across the screen while the new version cards appear";
            let rom = tmp.join("gb").join(format!("{name}.gb"));
            std::fs::write(&rom, "game").unwrap();
            std::fs::write(tmp.join("data/settings.json"), serde_json::to_vec(&serde_json::json!({
                "onboarded":true, "seen_version":"0.1.0", "theme":look, "motion":"off",
                "art_off":!cover, "details_page":cover
            })).unwrap()).unwrap();
            if cover {
                let file = pocket_ui::covers::cover_path(&tmp.join("data"), "gb", &rom);
                std::fs::create_dir_all(file.parent().unwrap()).unwrap();
                let mut enc = png::Encoder::new(std::fs::File::create(file).unwrap(), 1, 1);
                enc.set_color(png::ColorType::Rgb);
                enc.set_depth(png::BitDepth::Eight);
                enc.write_header().unwrap().write_image_data(&[235, 25, 15]).unwrap();
            }
            std::fs::write(tmp.join("data/recents.json"), serde_json::to_vec(&serde_json::json!([
                {"system":"gb", "name":name, "path":rom, "last_played":pocket_ui::recents::now_secs(), "play_secs":50}
            ])).unwrap()).unwrap();
            // Hold the new-version cards until the shelf has painted its long selected title.
            std::fs::write(tmp.join("data/crash.marker"), "Review fixture: dismiss this notice.").unwrap();
        })
    }

    fn read_new_cards_without_refreshing_the_hidden_shelf(mut ui: Driver, shelf_text: &str) {
        assert!(ui.sees("Review fixture").contains(shelf_text));
        ui.send("a");
        // Let the ordinary idle turn open the cards before requesting another capture of the shelf.
        ui.wait(|d| d.log().contains("new in "));
        ui.sees("New in pocket-ui");
        std::thread::sleep(Duration::from_millis(1600));
        let switches = || {
            std::fs::read_to_string(format!("/proc/{}/status", ui.child.id())).unwrap().lines()
                .find_map(|l| l.strip_prefix("voluntary_ctxt_switches:").and_then(|n| n.trim().parse::<u64>().ok())).unwrap()
        };
        let before = switches();
        std::thread::sleep(Duration::from_secs(1));
        let wakes = switches() - before;
        assert!(wakes < 20, "reading a still card must release hidden shelf timers; {wakes} main-thread wakeups/s");
        ui.send("b");
        assert!(ui.frame().contains(shelf_text), "closing the cards restores the shelf");
    }

    #[test]
    fn reading_new_version_cards_stops_the_hidden_games_title_timer() {
        read_new_cards_without_refreshing_the_hidden_shelf(new_version_over_shelf("split", false), "A very long game title");
    }

    #[test]
    fn reading_new_version_cards_stops_pending_shelf_art_timers() {
        for look in ["shelf", "cabinet"] {
            read_new_cards_without_refreshing_the_hidden_shelf(new_version_over_shelf(look, true), "Game Boy");
        }
    }

    /// A Pocket that had 0.2.2 and now runs 0.3.0 (`POCKETUI_NEW_IN`, mock only), with a game on the shelf.
    fn updated_to_0_3(name: &str) -> Driver {
        Driver::start(name, true, |tmp, cmd| {
            std::fs::write(tmp.join("gb/Tobu Two.gb"), "game").unwrap();
            std::fs::write(tmp.join("data/settings.json"), r#"{"onboarded":true,"seen_version":"0.2.2","motion":"off","art":"off"}"#).unwrap();
            cmd.env("POCKETUI_NEW_IN", "0.3.0");
        })
    }

    /// A card that had `seen` and now runs 1.1.0 (`POCKETUI_NEW_IN`, mock only) on a handheld with a screen of `size`,
    /// Pocket Media shown as on a system it is released on.
    fn updated_to_1_1(name: &str, seen: &str, android: bool, size: &'static str) -> (Driver, impl Fn(&Path, &mut Command)) {
        let env = move |_: &Path, cmd: &mut Command| {
            cmd.env("POCKETUI_NEW_IN", "1.1.0").env("POCKETUI_POCKET_MEDIA_TEST", "1").env("POCKETUI_SNAPSHOT_SIZE", size);
            if android {
                cmd.env("POCKETUI_ANDROID_PROFILE", "1");
            }
        };
        let ui = Driver::start(name, true, |tmp, cmd| {
            std::fs::write(tmp.join("gb/Tobu Two.gb"), "game").unwrap();
            let settings = format!(r#"{{"onboarded":true,"seen_version":"{seen}","motion":"off","art":"off"}}"#);
            std::fs::write(tmp.join("data/settings.json"), settings).unwrap();
            env(tmp, cmd);
        });
        (ui, env)
    }

    /// A 4:3 screen of 1080 lines has the covers it had: no card calls them bigger.
    #[test]
    fn upgrade_to_1_1_on_a_tall_4_3_screen_has_no_bigger_covers_card() {
        let (mut ui, _) = updated_to_1_1("tour-110-tall", "1.0.2", false, "1440x1080");
        let first = ui.sees("1 of ");
        let pages = first.split("1 of ").nth(1).and_then(|rest| rest.chars().next()).and_then(|c| c.to_digit(10)).unwrap();
        for k in 1..=pages {
            let page = ui.sees(&format!("{k} of {pages}"));
            assert!(!page.contains("Bigger covers"), "card {k}: {page}");
            ui.send("a");
        }
    }

    /// 1.0.2 to 1.1.0: six cards, one to a page, the most important first and only what the handheld has; A walks
    /// through them and the next start is the shelf.
    #[test]
    fn upgrade_from_1_0_2_to_1_1_shows_six_cards_once() {
        let linux = ["Night Express", "Pocket Media", "Lens & smart shelves", "Bigger covers on 4:3", "Restart game", "Fast-forward & rewind"];
        let android = ["Night Express", "Pocket Media", "Lens & smart shelves", "Saturn cheats", "Restart game", "More Living Box Backs"];
        for (name, is_android, size, want) in [("tour-110-linux", false, "640x480", linux), ("tour-110-android", true, "1920x1080", android)] {
            let (mut ui, env) = updated_to_1_1(name, "1.0.2", is_android, size);
            for (k, title) in want.iter().enumerate() {
                let page = ui.sees(&format!("{} of 6", k + 1));
                assert!(page.contains("New in pocket-ui 1.1.0") && page.contains(title), "{name}, card {}: {page}", k + 1);
                // Android has no Cheats row in the pause menu before the download: the card names that.
                if *title == "Saturn cheats" {
                    assert!(page.contains("Box art & downloads › Cheats"), "{name}: {page}");
                }
                ui.send("a");
            }
            ui.wait(|d| !d.frame().contains("New in pocket-ui"));
            assert_eq!(settings_json(&ui)["seen_version"], "1.1.0", "{name}");
            ui.restart(env);
            ui.sees("Game Boy");
            std::thread::sleep(Duration::from_millis(1200));
            assert!(!ui.frame().contains("New in pocket-ui"), "{name}: shown once: {}", ui.frame());
        }
    }

    /// A handheld that had 1.1.0-beta.2 hears only what came after it: Night Express, on one page that A closes.
    #[test]
    fn upgrade_from_1_1_beta_2_shows_only_night_express() {
        let (mut ui, _) = updated_to_1_1("tour-110-beta2", "1.1.0-beta.2", false, "640x480");
        let page = ui.sees("Night Express");
        assert!(page.contains("New in pocket-ui 1.1.0") && !page.contains("1 of "), "{page}");
        ui.send("a");
        ui.wait(|d| !d.frame().contains("New in pocket-ui"));
        assert_eq!(settings_json(&ui)["seen_version"], "1.1.0");
    }

    /// A new install of 1.1.0 goes from the first start to the shelf without news, then and on the next start.
    #[test]
    fn fresh_install_of_1_1_shows_no_news() {
        let env = |_: &Path, cmd: &mut Command| {
            cmd.env("POCKETUI_NEW_IN", "1.1.0");
        };
        let mut ui = Driver::start("fresh-110", false, env);
        ui.sees("Welcome to your Pocket");
        ui.first_start_to_games("Found ");
        ui.send("a");
        ui.sees("How your games stand");
        ui.send("a");
        ui.sees("How cozy should it be?");
        ui.send("a");
        ui.sees("Game Boy");
        ui.wait(|d| settings_json(d)["seen_version"] == "1.1.0");
        std::thread::sleep(Duration::from_millis(1200));
        assert!(!ui.frame().contains("New in pocket-ui"), "{}", ui.frame());
        ui.restart(env);
        ui.sees("Game Boy");
        std::thread::sleep(Duration::from_millis(1200));
        assert!(!ui.frame().contains("New in pocket-ui"), "{}", ui.frame());
    }

    /// A notice that comes while the update tour is open waits until the tour is closed: after the update to 0.9 a
    /// library scan found a file it can't read and "Some game files can't be read" lay over the tour, its B closing the
    /// notice instead of the tour. Now the tour stays whole and keeps its A and B, and the notice comes up after it.
    #[test]
    fn a_notice_waits_until_the_update_tour_is_closed() {
        let mut d = Driver::start("notice-after-tour", true, |tmp, cmd| {
            std::fs::write(tmp.join("gb/Tobu Two.gb"), "game").unwrap();
            // A file the shelf can't read as it is: the scan counts it.
            std::fs::write(tmp.join("gb/Half a copy.rar"), "x").unwrap();
            std::fs::write(tmp.join("data/settings.json"), r#"{"onboarded":true,"seen_version":"0.2.2","motion":"off","art":"off"}"#).unwrap();
            cmd.env("POCKETUI_NEW_IN", "0.3.0").env_remove("POCKETUI_LIBRARY_CACHE");
        });
        d.sees("New in pocket-ui 0.3.0");
        // The folders read again while the tour is open: the count of files it can't read comes in, and the shelf has
        // taken it (its warning is up or waiting) before the frames below.
        d.send("page rescan");
        d.wait(|d| d.log().contains("library: read again (test door)"));
        d.wait(|d| d.log().lines().any(|l| l.starts_with("library: ") && l.contains(" unread, rose true")));
        for _ in 0..10 {
            let f = d.frame();
            assert!(f.contains("New in pocket-ui 0.3.0") && !f.contains("can't be read"), "the notice waits behind the tour: {f}");
            std::thread::sleep(Duration::from_millis(40));
        }
        // B is the tour's: it closes, and the notice comes up on the shelf.
        d.send("b");
        let f = d.sees("can't be read");
        assert!(!f.contains("New in pocket-ui"), "the tour closed with B: {f}");
    }

    fn settings_json(d: &Driver) -> serde_json::Value {
        serde_json::from_slice(&std::fs::read(d.card.tmp.join("data/settings.json")).unwrap()).unwrap()
    }

    #[test]
    fn after_the_update_to_0_3_a_keeps_the_style_right_tries_retro_and_b_keeps_the_style() {
        // The update tour (0.9.0): clicking through with A changes nothing; the choice starts on Off,
        // as set, and says the picture shows it on.
        let mut d = updated_to_0_3("new-retro-click");
        let card = d.sees("New in pocket-ui 0.3.0");
        assert!(card.contains("Preview: On"), "Off chosen, the picture shows On and says so: {card}");
        d.send("a");
        d.wait(|d| !d.frame().contains("New in pocket-ui"));
        assert_ne!(settings_json(&d)["font"], "retro", "A on the tour as it opens keeps the style");
        drop(d);

        // Right to On: the style switches at once, A closes the tour.
        let mut d = updated_to_0_3("new-retro-right");
        d.sees("New in pocket-ui 0.3.0");
        d.send("right");
        d.wait(|d| settings_json(d)["font"] == "retro");
        d.send("a");
        d.wait(|d| !d.frame().contains("New in pocket-ui"));
        assert_eq!(settings_json(&d)["font"], "retro", "kept");
        drop(d);

        let mut d = updated_to_0_3("new-retro-b");
        d.sees("New in pocket-ui 0.3.0");
        d.send("b");
        d.wait(|d| !d.frame().contains("New in pocket-ui"));
        let s = settings_json(&d);
        assert_eq!(s["seen_version"], "0.3.0", "the tour is shown once");
        assert_ne!(s["font"], "retro", "B leaves the style as it was");
    }

    /// A device that had 0.7.2 and now runs 0.8.0 (`POCKETUI_NEW_IN`, mock only; `POCKETUI_SCREENSCRAPER_ROW=1` stands in
    /// for a build with ScreenScraper, nothing is sent), with a game on the shelf.
    fn updated_to_0_8(name: &str) -> Driver {
        Driver::start(name, true, |tmp, cmd| {
            std::fs::write(tmp.join("gb/Tobu Two.gb"), "game").unwrap();
            std::fs::write(tmp.join("data/settings.json"), r#"{"onboarded":true,"seen_version":"0.7.2","motion":"off","art":"off"}"#).unwrap();
            cmd.env("POCKETUI_NEW_IN", "0.8.0").env("POCKETUI_SCREENSCRAPER_ROW", "1");
        })
    }

    /// 0.8.0 seen from the update tour (0.9.0): Shelves by series is the choice, ScreenScraper only a line (it is switched on
    /// on its own page, with what it sends in view): A through the tour switches nothing on, and the tour comes once.
    #[test]
    fn after_the_update_to_0_8_the_tour_never_switches_screenscraper_on_and_a_keeps_home_by_console() {
        let mut d = updated_to_0_8("new-ss-a");
        let first = d.sees("Shelves by series");
        assert!(first.contains("New in pocket-ui 0.8.0") && first.contains("1 of 2"), "{first}");
        d.send("a");
        let also = d.sees("Also new");
        assert!(also.contains("Real box pictures"), "ScreenScraper as a line: {also}");
        d.send("a");
        d.wait(|d| !d.frame().contains("New in pocket-ui"));
        let s = settings_json(&d);
        assert_ne!(s["shelf_order"], "series", "A keeps Home by console: {s}");
        assert_ne!(s["screenscraper"], true, "never on by itself");
        assert_eq!(s["seen_version"], "0.8.0", "the tour is shown once");
        drop(d);

        // Right on the choice: Home by series at once; B closes the rest.
        let mut d = updated_to_0_8("new-ss-right");
        d.sees("Shelves by series");
        d.send("right");
        d.wait(|d| settings_json(d)["shelf_order"] == "series");
        d.send("b");
        d.wait(|d| !d.frame().contains("New in pocket-ui"));
        assert_ne!(settings_json(&d)["screenscraper"], true);
    }

    /// 0.10.0 to 0.11.0 (`POCKETUI_NEW_IN`, mock only): Room companion leads on the pet set (Cat when none was chosen),
    /// then Firefly theme and Desk charge mode as rows on the player's theme and Off, then the six lines. A through every
    /// page changes nothing; Left on the companion turns only the pet off; Right on Firefly puts the theme on at once and
    /// Left gives back the theme the player had; Right on Desk charge mode turns it on.
    #[test]
    fn after_the_update_to_0_11_the_tour_starts_on_your_settings_and_changes_only_what_you_choose() {
        let start = |name: &str| {
            Driver::start(name, true, |tmp, cmd| {
                std::fs::write(tmp.join("gb/Tobu Two.gb"), "game").unwrap();
                std::fs::write(
                    tmp.join("data/settings.json"),
                    r#"{"onboarded":true,"seen_version":"0.10.0","motion":"off","art":"off","colours":"blue-station"}"#,
                )
                .unwrap();
                cmd.env("POCKETUI_NEW_IN", "0.11.0");
            })
        };
        let mut d = start("tour-011-a");
        let page = d.sees("Room companion");
        assert!(page.contains("New in pocket-ui 0.11.0") && page.contains("1 of 3") && page.contains("Jack Russell"), "{page}");
        assert!(page.contains("A tabby cat naps"), "starts on the cat, as set: {page}");
        d.send("a");
        let pair = d.sees("Desk charge mode");
        assert!(pair.contains("Firefly theme") && pair.contains("Keep current"), "{pair}");
        d.send("a");
        let also = d.sees("Also new");
        for title in ["Game Details & 3D Box", "RomM 5.5.2 save sync", "Organize multi-disc games & DS mic"] {
            assert!(also.contains(title), "{title}: {also}");
        }
        d.send("a");
        d.wait(|d| !d.frame().contains("New in pocket-ui"));
        let s = settings_json(&d);
        assert_eq!(s["seen_version"], "0.11.0");
        assert!(s.get("companion").map_or(true, |c| c == "cat"), "A keeps the cat: {s}");
        assert_eq!(s["colours"], "blue-station", "A keeps the theme");
        assert_ne!(s["extras"]["desk_charge_mode"], true, "A leaves Desk charge mode off");
        drop(d);

        let mut d = start("tour-011-choose");
        d.sees("Room companion");
        d.send("left");
        d.wait(|d| settings_json(d)["companion"] == "off");
        d.sees("No pet.");
        let s = settings_json(&d);
        assert_eq!(s["colours"], "blue-station", "the pet alone: {s}");
        assert_ne!(s["extras"]["decorations"], false, "Decorations stay on: {s}");
        d.send("a");
        d.sees("Firefly theme");
        d.send("right");
        d.wait(|d| settings_json(d)["colours"] == "firefly");
        d.send("left");
        d.wait(|d| settings_json(d)["colours"] == "blue-station");
        d.send("down");
        d.send("right");
        d.wait(|d| settings_json(d)["extras"]["desk_charge_mode"] == true);
        let s = settings_json(&d);
        assert_eq!((s["companion"].as_str(), s["colours"].as_str()), (Some("off"), Some("blue-station")), "{s}");
    }

    /// Fresh install on 0.12.0 (`POCKETUI_NEW_IN=0.12.0`, no prior settings.json): first-start onboarding runs
    /// cleanly to the shelf, records `seen_version: "0.12.0"`, never triggers "New in pocket-ui" after first start
    /// or after restarting, keeps profile defaults intact, and `Settings -> Help & tools -> Tour` steps cleanly
    /// through all 7 cards.
    #[test]
    fn fresh_install_on_0_12_completes_onboarding_without_update_tour_and_tour_in_settings_works() {
        let env_012 = |_tmp: &Path, cmd: &mut Command| {
            cmd.env("POCKETUI_NEW_IN", "0.12.0");
        };
        let mut ui = Driver::start("fresh-012", false, env_012);
        assert!(!ui.card.tmp.join("data/settings.json").exists(), "fresh card starts without settings.json");
        ui.sees("Welcome to your Pocket");
        ui.first_start_to_games("Found ");
        ui.send("a");
        ui.sees("How your games stand");
        ui.send("a");
        ui.sees("How cozy should it be?");
        ui.send("a");
        ui.sees("Game Boy");
        assert!(status_of(&ui).contains("\tplace=shelf:"), "fresh install lands on shelf: {}", status_of(&ui));

        // Saved right away with onboarded: true and seen_version: "0.12.0".
        ui.wait(|d| settings_json(d)["onboarded"] == true && settings_json(d)["seen_version"] == "0.12.0");
        let saved = settings_json(&ui);
        assert_ne!(saved["headphone_pause_off"], true, "fresh install keeps Headphone pause on by default: {saved}");
        assert!(matches!(saved["lower_play"].as_str(), None | Some("off")), "fresh install keeps While playing off: {saved}");

        // Wait past the idle delay: "New in pocket-ui" must never appear after a fresh install.
        std::thread::sleep(Duration::from_millis(1200));
        assert!(!ui.frame().contains("New in pocket-ui"), "fresh install must not show update tour: {}", ui.frame());

        // Reboot with the saved 0.12.0 settings: still lands straight on the shelf with no update tour.
        ui.restart(env_012);
        ui.sees("Game Boy");
        std::thread::sleep(Duration::from_millis(1200));
        assert!(!ui.frame().contains("New in pocket-ui"), "second boot after fresh install must not show update tour: {}", ui.frame());

        // Open Settings -> Help & tools -> Tour and walk all 7 cards cleanly back to Settings.
        ui.send("start");
        ui.wait(|d| status_of(d).contains("place=settings:"));
        for _ in 0..8 {
            if ui.frame().contains("First-start setup") && ui.frame().contains("Tour") {
                break;
            }
            ui.send("l1");
            std::thread::sleep(Duration::from_millis(120));
        }
        ui.sees("First-start setup");
        // Help & tools rows: Shortcuts (0), Manual (1), Tour (2).
        ui.send("down\ndown\na");
        let card1 = ui.sees("The basics in 7 cards");
        assert!(card1.contains("Play, and HOME is the menu") && card1.contains("1 of 7"), "{card1}");
        for _ in 0..6 {
            ui.send("a");
            std::thread::sleep(Duration::from_millis(80));
        }
        let card7 = ui.sees("Big text");
        assert!(card7.contains("7 of 7"), "{card7}");
        ui.send("a");
        ui.sees("First-start setup");
    }

    /// Upgrade from 0.11.2 to 0.12.0 (`POCKETUI_NEW_IN=0.12.0`, mock only): shows device-tailored cards on
    /// single-screen Linux, single-screen Android, and dual-screen Android; changing a choice saves real settings;
    /// closing records `seen_version: "0.12.0"` so the next start opens directly on the shelf.
    #[test]
    fn upgrade_from_0_11_2_to_0_12_0_shows_device_tailored_tour_saves_choices_and_only_runs_once() {
        let start_012 = |name: &str, android: bool, second: bool| {
            Driver::start(name, true, move |tmp, cmd| {
                std::fs::write(tmp.join("gb/Tobu Two.gb"), "game").unwrap();
                std::fs::write(
                    tmp.join("data/settings.json"),
                    r#"{"onboarded":true,"seen_version":"0.11.2","motion":"off","art":"off"}"#,
                )
                .unwrap();
                cmd.env("POCKETUI_NEW_IN", "0.12.0");
                if android {
                    cmd.env("POCKETUI_ANDROID_PROFILE", "1");
                }
                if second {
                    cmd.env("POCKETUI_SECOND_OUTPUT", "mock-lower");
                }
            })
        };

        // 1) Single-screen Linux: Headphone pause (1 of 2), then Linux "Also new" (2 of 2).
        // Toggle Headphone pause Off, finish, and verify the next boot does not show the tour again.
        let mut linux = start_012("tour-012-linux", false, false);
        let p1 = linux.sees("Headphone pause");
        assert!(p1.contains("New in pocket-ui 0.12.0") && p1.contains("1 of 2"), "{p1}");
        assert!(!p1.contains("While playing"), "single-screen Linux must not show While playing: {p1}");
        linux.send("left");
        linux.wait(|d| settings_json(d)["headphone_pause_off"] == true);
        linux.send("a");
        let p2 = linux.sees("Also new");
        for want in ["Spin the box", "Bluetooth in the pause menu", "Move from another card", "Night volume"] {
            assert!(p2.contains(want), "Linux Also new missing {want}: {p2}");
        }
        for forbid in ["Web companion on Android", "Memory card artwork & Save backup", "Lower Game box & touch keyboard"] {
            assert!(!p2.contains(forbid), "Android/dual item {forbid} leaked onto single-screen Linux: {p2}");
        }
        linux.send("a");
        linux.wait(|d| !d.frame().contains("New in pocket-ui"));
        let saved = settings_json(&linux);
        assert_eq!(saved["seen_version"], "0.12.0");
        assert_eq!(saved["headphone_pause_off"], true);

        // Next start with saved settings: shelf opens directly, tour does not repeat.
        linux.restart(|_, cmd| {
            cmd.env("POCKETUI_NEW_IN", "0.12.0");
        });
        linux.sees("Game Boy");
        std::thread::sleep(Duration::from_millis(1200));
        assert!(!linux.frame().contains("New in pocket-ui"), "0.12.0 tour must run only once: {}", linux.frame());
        drop(linux);

        // 2) Single-screen Android: Headphone pause (1 of 2), then Android "Also new" (no Linux or dual-screen items).
        let mut android_single = start_012("tour-012-android-single", true, false);
        let ap1 = android_single.sees("Headphone pause");
        assert!(ap1.contains("New in pocket-ui 0.12.0") && ap1.contains("1 of 2"), "{ap1}");
        android_single.send("a");
        let ap2 = android_single.sees("Also new");
        for want in ["Web companion on Android", "Memory card artwork & Save backup", "Spin the box", "Night volume"] {
            assert!(ap2.contains(want), "Android single-screen Also new missing {want}: {ap2}");
        }
        for forbid in ["Bluetooth in the pause menu", "Move from another card", "Lower Game box & touch keyboard"] {
            assert!(!ap2.contains(forbid), "Linux/dual item {forbid} leaked onto single-screen Android: {ap2}");
        }
        android_single.send("a");
        android_single.wait(|d| !d.frame().contains("New in pocket-ui"));
        assert_eq!(settings_json(&android_single)["seen_version"], "0.12.0");
        assert_ne!(settings_json(&android_single)["headphone_pause_off"], true, "A through tour leaves Headphone pause on");
        drop(android_single);

        // 3) Dual-screen Android: While playing (1 of 3) -> choose Console desk -> Pair(Headphone pause) -> Also new.
        let mut android_dual = start_012("tour-012-android-dual", true, true);
        let dp1 = android_dual.sees("While playing");
        assert!(dp1.contains("New in pocket-ui 0.12.0") && dp1.contains("1 of 3") && dp1.contains("Console desk"), "{dp1}");
        android_dual.send("right");
        android_dual.wait(|d| settings_json(d)["lower_play"] == "desk");
        android_dual.send("a");
        let dp2 = android_dual.sees("Headphone pause");
        assert!(dp2.contains("2 of 3"), "{dp2}");
        android_dual.send("a");
        let dp3 = android_dual.sees("Also new");
        assert!(dp3.contains("3 of 3"), "{dp3}");
        for want in ["Lower Game box & touch keyboard", "Web companion on Android", "Memory card artwork & Save backup"] {
            assert!(dp3.contains(want), "Android dual-screen Also new missing {want}: {dp3}");
        }
        for forbid in ["Bluetooth in the pause menu", "Move from another card"] {
            assert!(!dp3.contains(forbid), "Linux item {forbid} leaked onto dual-screen Android: {dp3}");
        }
        android_dual.send("a");
        android_dual.wait(|d| !d.frame().contains("New in pocket-ui"));
        let dual_saved = settings_json(&android_dual);
        assert_eq!(dual_saved["seen_version"], "0.12.0");
        assert_eq!(dual_saved["lower_play"], "desk");
    }

    /// 0.12.1 to 1.0.0: a player on the Shelf sees it chosen, A through the tour keeps the Shelf and Pocket TV off, and the
    /// tour never comes back, not after a beta either. Left and Right change the look and Pocket TV at once.
    #[test]
    fn upgrade_to_1_0_0_keeps_the_shelf_and_asks_once() {
        let start = |name: &str, settings: &str, version: &'static str, android: bool| {
            let settings = settings.to_string();
            Driver::start(name, true, move |tmp, cmd| {
                std::fs::write(tmp.join("data/settings.json"), &settings).unwrap();
                cmd.env("POCKETUI_NEW_IN", version);
                if android {
                    cmd.env("POCKETUI_ANDROID_PROFILE", "1");
                }
            })
        };
        let shelf = r#"{"onboarded":true,"seen_version":"0.12.1","theme":"shelf","motion":"off","art":"off"}"#;
        let mut d = start("tour-100-beta", shelf, "1.0.0-beta.1", false);
        let look = d.sees("Your look");
        assert!(look.contains("1 of 3") && look.contains("showing the selected game's box art"), "the Shelf is chosen: {look}");
        d.send("a");
        let tv = d.sees("Pocket TV");
        assert!(tv.contains("While charging") && tv.contains("Your handheld sleeps as usual."), "Off is chosen: {tv}");
        d.send("a");
        let also = d.sees("Also new");
        assert!(also.contains("Import existing library") && !also.contains("TV dock mode") && !also.contains("Lights that match"), "{also}");
        d.send("a");
        d.wait(|d| !d.frame().contains("New in pocket-ui"));
        let kept = settings_json(&d);
        assert_eq!(kept["theme"], "shelf", "A alone changed the look");
        assert_eq!(kept["seen_version"], "1.0.0-beta.1");
        d.restart(|_, cmd| {
            cmd.env("POCKETUI_NEW_IN", "1.0.0");
        });
        d.sees("Game Boy");
        std::thread::sleep(Duration::from_millis(1200));
        assert!(!d.frame().contains("New in pocket-ui"), "the release repeats the beta's tour: {}", d.frame());
        drop(d);

        // Choosing: the Cabinet with Left, Pocket TV on the charger with Right.
        let mut d = start("tour-100-choose", shelf, "1.0.0", true);
        d.sees("Your look");
        d.send("left");
        d.sees("Up and Down switch consoles");
        d.send("a");
        d.sees("Pocket TV");
        d.send("right");
        d.sees("Starts when idle on the charger.");
        d.wait(|d| settings_json(d)["pocket_tv"]["mode"] == "charging");
        // The Cabinet is the start look: settings.json may leave it out, but never says Shelf any more.
        assert_ne!(settings_json(&d)["theme"], "shelf");
        d.send("a");
        let also = d.sees("Also new");
        assert!(also.contains("TV dock mode") && also.contains("Arcade cabinet") && !also.contains("Import existing library"), "{also}");
        drop(d);

        // Already on the Cabinet: nothing to ask about the look, Pocket TV leads.
        let mut d = start("tour-100-cabinet", r#"{"onboarded":true,"seen_version":"0.12.1","theme":"cabinet","motion":"off","art":"off"}"#, "1.0.0", false);
        let first = d.sees("New in pocket-ui 1.0.0");
        assert!(first.contains("Pocket TV") && first.contains("1 of 2") && !first.contains("Your look"), "{first}");
    }

    /// A new card without games in a handheld with a ROCKNIX card in slot 2: the first start names it, copies its games and
    /// saves on Move from another card, comes back to Your games with them, and the old card stays as it was.
    #[test]
    fn the_first_start_copies_the_games_from_a_rocknix_card_in_slot_2() {
        let old = tempfile::tempdir().unwrap();
        let put = |rel: &str, bytes: &[u8]| {
            let path = old.path().join(rel);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, bytes).unwrap();
        };
        put("roms/gb/Old Friend.gb", b"game");
        put("roms/gb/Old Friend.srm", b"save");
        let tf2 = old.path().to_path_buf();
        let mut d = Driver::start("first-start-rocknix-tf2", false, move |tmp, cmd| {
            std::fs::remove_file(tmp.join("gb/Tobu Tobu Girl (World).gb")).unwrap();
            std::fs::remove_file(tmp.join("segacd/Pocket CD Demo (USA).cue")).unwrap();
            cmd.env("POCKETUI_ROCKNIX_TF2_ROOT", tf2);
        });
        d.sees("Welcome to your Pocket");
        d.first_start_to_games("Add your games");
        let page = d.sees("Your ROCKNIX card is in slot 2.");
        let flat = page.split_whitespace().collect::<Vec<_>>().join(" ");
        assert!(flat.contains("Move from another card") && flat.contains("favourites and play time"), "{page}");
        d.send("a");
        d.sees("Copy to this handheld");
        d.send("a");
        d.wait(|d| d.card.tmp.join("gb/Old Friend.gb").exists() && d.card.tmp.join("gb/Old Friend.srm").exists());
        // The copy is over, which the sentence below doesn't say: it is there while files are copied too, when B stops the copy.
        d.sees("Copied 2 files from the other card.");
        d.sees("The other card stayed untouched.");
        d.send("b");
        let back = d.sees("Found 1 game");
        assert!(!back.contains("ROCKNIX"), "{back}");
        d.send("a");
        d.wait(|d| !d.frame().contains("Found 1 game"));
        assert_eq!(std::fs::read(d.card.tmp.join("gb/Old Friend.srm")).unwrap(), b"save");
        assert_eq!(std::fs::read(old.path().join("roms/gb/Old Friend.gb")).unwrap(), b"game");
        assert_eq!(std::fs::read(old.path().join("roms/gb/Old Friend.srm")).unwrap(), b"save");
        assert_eq!(std::fs::read_dir(old.path().join("roms/gb")).unwrap().count(), 2, "nothing was written to the old card");
    }

    /// 0.8.3 to 0.9.0 (`POCKETUI_NEW_IN`, mock only): the update tour opens on Seasons (the showpiece, Off as set; A
    /// changes nothing), then Text size and Trophies as rows: Right makes Text size Large at once and leaves Trophies
    /// Off, A goes to "Also new", A closes; the next start with the same settings shows no tour.
    #[test]
    fn after_the_update_to_0_9_the_tour_comes_once_and_right_changes_only_the_choice_in_focus() {
        let first = |name: &str, settings: &str| {
            let settings = settings.to_string();
            Driver::start(name, true, move |tmp, cmd| {
                std::fs::write(tmp.join("gb/Tobu Two.gb"), "game").unwrap();
                std::fs::write(tmp.join("data/settings.json"), &settings).unwrap();
                cmd.env("POCKETUI_NEW_IN", "0.9.0");
            })
        };
        // The Cabinet: Seasons leads (the Shelf look's tour leaves it out, below).
        let mut d = first("tour-09-a", r#"{"onboarded":true,"seen_version":"0.8.3","motion":"off","art":"off","theme":"cabinet"}"#);
        let page = d.sees("New in pocket-ui 0.9.0");
        assert!(page.contains("Seasons in your room") && page.contains("Lights only") && page.contains("1 of 3"), "{page}");
        d.send("a");
        // Text size and Trophies as two rows, the focus on Text size; Right switches only that row.
        let pair = d.sees("Trophies on the shelf");
        assert!(pair.contains("Text size") && pair.contains("Normal") && pair.contains("Large"), "{pair}");
        d.send("right");
        d.wait(|d| settings_json(d)["text_size"] == "large");
        d.send("a");
        let also = d.sees("Also new");
        assert!(also.contains("The TV fits your console") && also.contains("Search from the top shelf"), "{also}");
        d.send("a");
        d.wait(|d| !d.frame().contains("New in pocket-ui"));
        let saved = std::fs::read_to_string(d.card.tmp.join("data/settings.json")).unwrap();
        assert_eq!(settings_json(&d)["seen_version"], "0.9.0");
        assert_ne!(settings_json(&d)["extras"]["trophies"], true, "A through the tour leaves Trophies off");
        assert!(matches!(settings_json(&d)["seasons"].as_str(), None | Some("off")), "A through the tour leaves Seasons off");
        assert_ne!(settings_json(&d)["motion"], "reduced", "Motion as it was");
        drop(d);
        // The next start, same settings: the shelf, no tour.
        let mut d = first("tour-09-b", &saved);
        d.sees("Game Boy");
        std::thread::sleep(Duration::from_millis(1500));
        assert!(!d.frame().contains("New in pocket-ui"), "the tour comes once: {}", d.frame());
        assert!(!d.log().contains("new in 0.9.0"), "not even counted again");
        drop(d);
        // The Shelf look: Seasons would show the same string of lights for Lights only and On, so the tour
        // leaves it out and opens on the next choices.
        let mut d = first("tour-09-shelf", r#"{"onboarded":true,"seen_version":"0.8.3","theme":"shelf","motion":"off","art":"off"}"#);
        let page = d.sees("New in pocket-ui 0.9.0");
        assert!(!page.contains("Seasons in your room") && !page.contains("Lights only"), "{page}");
    }

    /// One rule across every look, through the real launch, output writer and exit save: the game shows moving
    /// pictures with sound, HOME pauses it silently, Save & quit keeps the played moment, and Continue names it. The
    /// exact 60 Hz pacing of the same run is measured alone in the timing tier (a shared, loaded gate host drops frames
    /// that a handheld would not).
    #[test]
    fn game_start_rule_every_look_reaches_audio_pause_save_and_continue() { game_start_rule(false, Pacing::Plays); }

    #[test]
    fn dsperate_rule_reaches_our_pause_menu_save_quit_and_continue() { game_start_rule(true, Pacing::Plays); }

    /// The same journey with steady play measured to the frame and sample: 60 pictures and 48,000 sample frames a
    /// second, none repeated or skipped, sound with the first picture.
    #[test]
    #[ignore = "timing tier: scripts/test-timing.sh (serial)"]
    fn timing_game_start_rule_every_look_plays_at_60_hz_with_steady_sound() { game_start_rule(false, Pacing::Exact); }

    #[test]
    #[ignore = "timing tier: scripts/test-timing.sh (serial)"]
    fn timing_dsperate_rule_plays_at_60_hz_with_steady_sound() { game_start_rule(true, Pacing::Exact); }

    /// How closely steady play is judged. `Plays`: what a player sees on any host, a game whose picture and sound keep
    /// going (a frozen picture, silence or a game that stops fail; its speed is `Exact`'s). `Exact`: 60 Hz to the frame
    /// and sample, for a quiet host.
    #[derive(Clone, Copy, PartialEq)]
    enum Pacing { Plays, Exact }

    /// The whole lines of a file another process is still appending to (the last one may be half written), each split
    /// into its `fields` numbers; a line that isn't that is left out.
    fn whole_rows(path: &Path, fields: usize) -> Vec<Vec<f64>> {
        let text = std::fs::read_to_string(path).unwrap_or_default();
        text.split_inclusive('\n').filter(|l| l.ends_with('\n')).filter_map(|l| {
            let v: Vec<f64> = l.split_whitespace().map(|v| v.parse().ok()).collect::<Option<_>>()?;
            (v.len() == fields).then_some(v)
        }).collect()
    }

    /// The core's presented frames from the trace (whole lines only): when, in seconds, and the frame number.
    fn presented_frames(trace: &Path) -> Vec<(f64, u64)> {
        let text = std::fs::read_to_string(trace).unwrap_or_default();
        text.split_inclusive('\n').filter(|l| l.ends_with('\n') && l.contains(" core-present frame="))
            .filter_map(|l| Some((l.split_whitespace().next()?.parse::<f64>().ok()? / 1e6, l.split("frame=").nth(1)?.trim().parse().ok()?)))
            .collect()
    }

    /// A display for the real player: its folder (`XDG_RUNTIME_DIR`), the compositor and what that one writes down.
    fn player_display() -> (tempfile::TempDir, Stub, PathBuf) {
        let runtime = tempfile::Builder::new().prefix("pui-player-").tempdir().unwrap();
        let r = runtime.path();
        std::fs::set_permissions(r, std::os::unix::fs::PermissionsExt::from_mode(0o700)).unwrap();
        let display_log = r.join("compositor.log");
        let log = std::fs::File::create(&display_log).unwrap();
        let mut compositor = Stub { path: r.join("wayland-test"), child: Command::new("python3")
            .args(["-I", &format!("{ROOT}/scripts/wayland-player.py")]).arg(r.join("wayland-test"))
            .stdout(log.try_clone().unwrap()).stderr(log).spawn().expect("python3 for real player journeys") };
        test_clock::wait_for(|| compositor.path.exists() || compositor.child.try_wait().unwrap().is_some(), Duration::from_secs(5), "software EGL compositor");
        assert!(compositor.path.exists() && compositor.child.try_wait().unwrap().is_none(), "{}", std::fs::read_to_string(&display_log).unwrap());
        (runtime, compositor, display_log)
    }

    fn game_start_rule(ds: bool, pacing: Pacing) {
        let exact = pacing == Pacing::Exact;
        let started = Instant::now();
        let (system, title, file, core) = if ds { ("nds", "Nintendo DS", "DS Demo", "dsperate") }
            else { ("gb", "Game Boy", "Tobu Tobu Girl (World)", "gambatte") };
        let game_title = if ds { "DS Demo" } else { "Tobu Tobu Girl" };
        let (runtime, mut compositor, display_log) = player_display();
        let r = runtime.path();
        let build = |source: &Path, output: &Path| {
            let out = Command::new("cc").args(["-shared", "-fPIC", "-O1", "-DFPS=60", "-DRATE=48000", "-o"]).arg(output).arg(source).arg("-lm").output().unwrap();
            assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        };
        let source=if ds { "tests/fixtures/dsperate_stub.c" } else { "scripts/crash-sweep/stub-core.c" };
        build(&PathBuf::from(format!("{ROOT}/{source}")), &r.join(format!("{core}_libretro.so")));
        build(&PathBuf::from(format!("{ROOT}/tests/fixtures/audio_sink.c")), &r.join("libpulse-simple.so.0"));
        for look in pocket_ui::settings::Theme::ALL {
            if ds && !matches!(look,pocket_ui::settings::Theme::Shelf|pocket_ui::settings::Theme::Big) { continue; }
            let look = serde_json::to_value(look).unwrap().as_str().unwrap().to_string();
            let mut d = Driver::start(&format!("real-{look}"), true, |tmp, cmd| {
                std::fs::write(tmp.join("data/settings.json"), format!(r#"{{"onboarded":true,"seen_version":"9.9.9","theme":"{look}","motion":"full","art":"off"}}"#)).unwrap();
                std::fs::write(tmp.join("data/curator.json"), r#"{"lens":false}"#).unwrap();
                if ds {
                    let folder=tmp.join("nds");std::fs::create_dir(&folder).unwrap();
                    std::fs::write(folder.join("DS Demo.nds"),b"rule-test ROM").unwrap();
                    std::fs::write(tmp.join("es_systems.cfg"),format!("<systemList><system><name>nds</name><fullname>Nintendo DS</fullname><path>{}</path><extension>.nds</extension><command>true</command></system></systemList>",folder.display())).unwrap();
                    std::fs::write(tmp.join("data/controls-card-seen"),"nds\n").unwrap();
                    cmd.env("POCKETUI_DEVICE","rg35xx-plus");
                    cmd.env("POCKET_TEST_DS_RESUMED",tmp.join("ds-resumed"));
                }
                cmd.env("POCKETUI_TEST_REAL_CORE", "1").env("POCKET_CORE_TEST", "1").env("TMPDIR", tmp).env("POCKETUI_HOST_BIN", env!("CARGO_BIN_EXE_pocket-core"))
                    .env("POCKETUI_CORES", r).env("POCKETUI_STATES", tmp.join("states"))
                    .env("POCKETUI_NAV_PROBE", tmp.join("nav.txt"))
                    .env("POCKETUI_TRACE", tmp.join("trace.txt"))
                    .env("WAYLAND_DISPLAY", &compositor.path).env("XDG_RUNTIME_DIR", r)
                    .env("LIBGL_ALWAYS_SOFTWARE", "1").env("vblank_mode", "0").env("LD_LIBRARY_PATH", r)
                    .env("POCKET_CORE_AUDIO", "pulse").env("POCKET_TEST_AUDIO_OUT", tmp.join("audio.out"));
            });
            let (audio_out, trace_txt) = (d.card.tmp.join("audio.out"), d.card.tmp.join("trace.txt"));
            // The sink's lines: when (s), sample frames, peak level.
            let sounding_rows = |path: &Path| whole_rows(path, 3).into_iter().filter(|v| v[2] > 0.0).collect::<Vec<_>>();
            if look != "big" { d.sees(title); d.send("a"); }
            d.sees(game_title);
            let launch = Instant::now();
            d.send("a");
            d.wait(|_| !sounding_rows(&audio_out).is_empty());
            if exact {
                assert!(launch.elapsed() < test_clock::timeout(Duration::from_secs(5)), "{look}: sound arrived late");
            }
            d.wait(|_| !presented_frames(&trace_txt).is_empty());
            // Distinct GL-rendered shared-memory buffers the compositor received (from `from` seconds on): a trace of
            // attempted draws alone cannot establish a working display path.
            let pictures = |from: f64, to: f64| -> std::collections::HashSet<String> {
                std::fs::read_to_string(&display_log).unwrap_or_default().split_inclusive('\n').filter(|l| l.ends_with('\n')).filter_map(|line| {
                    let fields: Vec<_> = line.split_whitespace().collect();
                    if fields.first() != Some(&"buffer") || fields.len() != 4 { return None; }
                    let t: f64 = fields[1].parse().ok()?;
                    (t >= from && t < to).then_some(fields[3].to_string())
                }).collect()
            };
            let first_sound = sounding_rows(&audio_out)[0][0];
            let first_present = presented_frames(&trace_txt)[0].0;
            let offset = first_sound - first_present;
            let now = || pocket_ui::trace::now_us() as f64 / 1e6;
            let mut summary = String::new();
            // Exact: the two-second window of steady play, fixed before waiting (core_pacing's own panel rule judges after
            // one second of startup), from both initialized outputs.
            let measuring_from = first_sound.max(first_present)+1.0;
            let measuring_to = measuring_from+2.0;
            if exact {
                let remaining = measuring_to - now();
                if remaining>0.0 { std::thread::sleep(Duration::from_secs_f64(remaining)); }
                let shown = pictures(measuring_from, measuring_to).len();
                assert!(shown >= 100, "{look}: real compositor received only {shown} distinct rendered pictures: {}", std::fs::read_to_string(&display_log).unwrap());
            } else {
                // The game plays, and keeps playing: in each of two stretches one after the other its frame count runs on,
                // the picture changes and the tone sounds. Judged by what has happened, not by how fast: a busy shared host
                // takes its time; a frozen picture, silence or a game that stops after its start never gets there.
                let mut from = (now(), presented_frames(&trace_txt).last().unwrap().1);
                for stretch in 1..=2 {
                    // The event decides; the scaled deadline only catches a game that stopped (checked after a look).
                    let until = Instant::now() + test_clock::timeout(Duration::from_secs(30));
                    loop {
                        let frames = presented_frames(&trace_txt).iter().filter(|(t, _)| *t >= from.0).map(|(_, n)| *n).max().unwrap_or(0);
                        let seen = (frames.saturating_sub(from.1), pictures(from.0, f64::MAX).len(), sounding_rows(&audio_out).iter().filter(|v| v[0] >= from.0).count());
                        if seen.0 >= 45 && seen.1 >= 15 && seen.2 > 10 {
                            break;
                        }
                        assert!(Instant::now() < until, "{look}: play did not go on in stretch {stretch} (frames, pictures, sound blocks: {seen:?})");
                        std::thread::sleep(Duration::from_millis(20));
                    }
                    from = (now(), presented_frames(&trace_txt).last().unwrap().1);
                }
            }
            d.send("home"); d.sees("Continue");
            d.wait(|d| d.log().contains("play paused"));
            let paused_seen = now();
            // The tone as it was when the pause was taken (the steady play's numbers below are read from it).
            let sounding = sounding_rows(&audio_out);
            // Paused, the game falls silent: what was already on its way may still land, then the tone stays off.
            let mut quiet = Vec::new();
            test_clock::wait_for(|| {
                quiet = sounding_rows(&audio_out);
                quiet.last().is_none_or(|v| v[0] < now() - 0.5)
            }, Duration::from_secs(10), &format!("{look}: silence while paused"));
            let tail = quiet.iter().filter(|v| v[0] > paused_seen).count();
            std::thread::sleep(Duration::from_millis(300));
            assert_eq!(sounding_rows(&audio_out).len(), quiet.len(), "{look}: sound while paused");
            // Never more than a quarter of a second of tone after the pause was seen (256-frame blocks at 48 kHz).
            assert!(tail <= 48, "{look}: {tail} blocks of tone after the pause");
            assert!(sounding.len() > 20, "{look}: audio never flowed: {}", std::fs::read_to_string(&audio_out).unwrap_or_default());
            let presented: Vec<u64> = presented_frames(&trace_txt).into_iter().map(|(_,n)| n).filter(|&n| n > 0).collect();
            // The game only moves forward: never an older picture after a newer one.
            assert!(presented.windows(2).all(|w| w[1] >= w[0]), "{look}: output frames went backwards: {presented:?}");
            if exact {
                let in_play: Vec<_> = presented_frames(&trace_txt).into_iter().filter(|&(t,n)| n > 0 && (measuring_from..=measuring_to).contains(&t)).collect();
                let presented: Vec<u64> = in_play.iter().map(|(_,n)| *n).collect();
                let expected = (measuring_to - measuring_from) * 60.0;
                assert!((presented.len() as f64 - expected).abs() <= 2.5, "{look}: steady play delivered {} frames, expected {expected:.1}", presented.len());
                let playing_sound: Vec<_> = sounding.iter().filter(|v| (measuring_from..=measuring_to).contains(&v[0])).collect();
                assert!(playing_sound.len() > 20 && playing_sound.last().unwrap()[0] > measuring_to - 0.3, "{look}: tone did not flow during steady play");
                let audio_frames: u64 = playing_sound.iter().map(|v| v[1] as u64).sum();
                let expected_audio = ((measuring_to - measuring_from) * 48_000.0).round() as u64;
                // At most two 256-frame output blocks straddle the fixed window.
                assert!(audio_frames.abs_diff(expected_audio) <= 512,
                    "{look}: steady audio delivered {audio_frames} sample frames, expected {expected_audio} at 48 kHz");
                let mut gaps: Vec<f64> = in_play.windows(2).map(|w| w[1].0 - w[0].0).collect();
                gaps.sort_by(f64::total_cmp);
                let median = gaps[gaps.len() / 2];
                assert!((0.9 / 60.0..1.1 / 60.0).contains(&median), "{look}: output did not follow 60Hz: median {median:.4}s");
                assert!(presented.windows(2).all(|w| w[1] == w[0] + 1), "{look}: repeated or skipped output frames: {presented:?}");
                assert!((-0.3..0.3).contains(&offset), "{look}: sound vs first picture: {offset:.3}s");
                assert!(sounding.windows(2).all(|w| w[1][0]-w[0][0] < 0.3), "{look}: audio delivery stalled: {sounding:?}");
                summary = format!("steady {} frames, median {:.2}ms; audio {audio_frames}/{expected_audio} samples, ", presented.len(), median * 1000.0);
            }
            summary += &format!("{tail} blocks after the pause, ");
            if look == "big" {
                d.sees("Save & quit");
                d.send("down");
            } else {
                let ready = |q: &Record| q.at == "pause:Main" && q.placed.iter().any(|(_, s)| s == "‹nav:focus›");
                for _ in 0..12 {
                    if record_until(&mut d, ready).unwrap().selected().iter().any(|s| s == "Save & quit") { break; }
                    d.send("down");
                }
                assert!(record_until(&mut d, ready).unwrap().selected().iter().any(|s| s == "Save & quit"), "Save & quit reachable");
            }
            d.send("a");
            d.wait(|d| d.log().contains("player pacing:"));
            let log = d.log();
            let pacing = log.lines().find(|l| l.starts_with("player pacing:")).unwrap();
            eprintln!("{look}: {summary}offset {offset:.3}s; {} frames presented; entire session: {pacing}", presented.len());
            let legacy = d.card.tmp.join("states").join(system).join(file);
            let base = if ds { pocket_ui::ds::state_base(&legacy,core) } else { legacy };
            let state = pocket_ui::slots::auto_path(&base);
            test_clock::wait_for(|| pocket_ui::state_file::exists(&state), Duration::from_secs(30), &format!("{look}: the exit save Save & quit writes, for Continue"));
            let saved = pocket_ui::state_file::read(&state).unwrap();
            if ds { assert!(pocket_ui::ds::state_is_dsperate(&saved)); }
            let saved=if ds { &saved[8..] } else { &saved[..] };
            assert!(saved.starts_with(b"STUBSTATE"), "exit save belongs to the running game");
            let saved_frames = u32::from_le_bytes(saved[16..20].try_into().unwrap());
            assert!(saved_frames >= 60, "save contains played frames");
            d.wait(|d| !status_of(d).contains("game=playing") && !status_of(d).contains("game=paused"));
            d.wait(|d| !pocket_ui::recents::Recents::load(&d.card.tmp.join("data")).list.is_empty());
            let recent = pocket_ui::recents::Recents::load(&d.card.tmp.join("data"));
            assert_eq!(recent.list[0].path, d.card.tmp.join(system).join(format!("{file}.{}",if ds {"nds"} else {"gb"})));
            // The shelf comes back on the game; the Big shelf then names the saved moment (a frame or two after the
            // game has ended: the first frame back may still say "Open means your moment is waiting").
            let frame = d.wait_frame(|f| f.contains(game_title) && (look != "big" || f.contains("Continue")));
            assert!(frame.contains(game_title), "{look}: shelf returns to the game: {frame}");
            if look != "big" {
                d.send("b\nup");
                let home = d.wait_frame(|f| f.contains("Continue") && f.contains(game_title));
                assert!(home.contains(game_title), "{look}: Continue names the game: {home}");
            }
            if ds {
                assert!(!d.card.tmp.join("ds-resumed").exists(), "first start was fresh");
                d.send("a");
                // The stub creates ds-resumed before writing the frame count; wait for the parsed number, not just the file.
                let mut restored = 0u32;
                d.wait(|d| {
                    // A whole line only: the stub writes the number and its line end, and the test may read in between.
                    if let Some(Ok(n)) = std::fs::read_to_string(d.card.tmp.join("ds-resumed")).unwrap_or_default().strip_suffix('\n').map(str::parse::<u32>) {
                        restored = n;
                        true
                    } else {
                        false
                    }
                });
                assert!(restored >= saved_frames, "Continue restores the saved moment inside DSperate: frame {restored}, saved at {saved_frames}");
            }
        }
        eprintln!("game start rule: {:?}", started.elapsed());
    }

    /// Emulator options marked "(Restart)" changed in the pause menu, through the real pocket-core and a core that reads its
    /// option only at its start: a soft reset or a resumed game never applied them, only Save & quit and a new start did.
    /// Now going back to the game ends that core with its moment saved and starts a new one on it, with the new value; the
    /// frame count and the battery save go on, picture and sound come back, the old process is gone. Without a change the
    /// same core goes on. From the start with a change waiting begins the game in the new start, its moment kept.
    #[test]
    fn a_changed_restart_option_starts_the_core_again_on_the_same_moment() {
        let runtime = tempfile::Builder::new().prefix("pui-reload-").tempdir().unwrap();
        let r = runtime.path();
        std::fs::set_permissions(r, std::os::unix::fs::PermissionsExt::from_mode(0o700)).unwrap();
        let display_log = r.join("compositor.log");
        let log = std::fs::File::create(&display_log).unwrap();
        let mut compositor = Stub { path: r.join("wayland-test"), child: Command::new("python3")
            .args(["-I", &format!("{ROOT}/scripts/wayland-player.py")]).arg(r.join("wayland-test"))
            .stdout(log.try_clone().unwrap()).stderr(log).spawn().expect("python3 for real player journeys") };
        test_clock::wait_for(|| compositor.path.exists() || compositor.child.try_wait().unwrap().is_some(), Duration::from_secs(5), "software EGL compositor");
        assert!(compositor.path.exists() && compositor.child.try_wait().unwrap().is_none(), "{}", std::fs::read_to_string(&display_log).unwrap());
        for (source, output) in [("restart_option_stub.c", "gambatte_libretro.so"), ("audio_sink.c", "libpulse-simple.so.0")] {
            let out = Command::new("cc").args(["-shared", "-fPIC", "-O1", "-DFPS=60", "-DRATE=48000", "-o"]).arg(r.join(output))
                .arg(format!("{ROOT}/tests/fixtures/{source}")).arg("-lm").output().unwrap();
            assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        }
        let mut d = Driver::start("core-reload", true, |tmp, cmd| {
            std::fs::write(tmp.join("data/settings.json"), r#"{"onboarded":true,"seen_version":"9.9.9","theme":"split","motion":"off","art":"off"}"#).unwrap();
            std::fs::write(tmp.join("data/curator.json"), r#"{"lens":false}"#).unwrap();
            cmd.env("POCKETUI_TEST_REAL_CORE", "1").env("POCKET_CORE_TEST", "1").env("TMPDIR", tmp).env("POCKETUI_HOST_BIN", env!("CARGO_BIN_EXE_pocket-core"))
                .env("POCKETUI_CORES", r).env("POCKETUI_STATES", tmp.join("states"))
                .env("POCKETUI_NAV_PROBE", tmp.join("nav.txt")).env("POCKETUI_TRACE", tmp.join("trace.txt"))
                .env("WAYLAND_DISPLAY", &compositor.path).env("XDG_RUNTIME_DIR", r)
                .env("LIBGL_ALWAYS_SOFTWARE", "1").env("vblank_mode", "0").env("LD_LIBRARY_PATH", r)
                .env("POCKET_CORE_AUDIO", "pulse").env("POCKET_TEST_AUDIO_OUT", tmp.join("audio.out"))
                .env("POCKET_TEST_STARTS", tmp.join("starts.txt"));
        });
        let tmp = d.card.tmp.clone();
        // The core's own words: every line that starts with `what`, its fields.
        let told = |what: &str| -> Vec<Vec<String>> {
            std::fs::read_to_string(tmp.join("starts.txt")).unwrap_or_default().split_inclusive('\n').filter(|l| l.ends_with('\n'))
                .map(|l| l.split_whitespace().map(str::to_string).collect::<Vec<_>>()).filter(|v| v[0] == what).collect()
        };
        let now = || pocket_ui::trace::now_us() as f64 / 1e6;
        // Picture and sound from `from` on: the game plays, whichever process it is.
        let plays = |d: &mut Driver, from: f64| d.wait(|_| {
            presented_frames(&tmp.join("trace.txt")).iter().filter(|(t, _)| *t >= from).count() >= 45
                && whole_rows(&tmp.join("audio.out"), 3).iter().filter(|v| v[0] >= from && v[2] > 0.0).count() > 10
        });
        let focus = |d: &mut Driver, at: &str, row: &str| {
            let ready = |q: &Record| q.at == at && q.placed.iter().any(|(_, s)| s == "‹nav:focus›");
            for _ in 0..16 {
                let Some(q) = record_until(d, ready) else { break };
                if q.selected().iter().any(|s| s == row) { return; }
                d.send("down");
                std::thread::sleep(Duration::from_millis(60));
            }
            panic!("{row} on {at}\n{}", nav_record(d));
        };
        let menu = |d: &mut Driver| { d.send("home"); d.sees("Continue"); };
        // Options › Emulator, the option's row in focus; what the page says about it.
        let option_row = |d: &mut Driver| -> String {
            focus(d, "pause:Main", "Options");
            d.send("a");
            focus(d, "pause:Options", "Emulator");
            d.send("a");
            d.sees("Stub size")
        };
        let running = |pid: &str| Path::new("/proc").join(pid).exists() && !std::fs::read_to_string(format!("/proc/{pid}/stat")).unwrap_or_default().contains(") Z ");

        d.sees("Game Boy");
        d.send("a");
        d.sees("Tobu Tobu Girl");
        d.send("a");
        plays(&mut d, 0.0);
        // A second of play at least: the game has written to its battery save.
        d.wait(|_| presented_frames(&tmp.join("trace.txt")).last().is_some_and(|(_, n)| *n > 90));
        assert_eq!(told("start").iter().map(|v| v[2].as_str()).collect::<Vec<_>>(), ["1x"]);

        // Looked at and left as it is: the same core goes on.
        menu(&mut d);
        let page = option_row(&mut d);
        assert!(page.split_whitespace().collect::<Vec<_>>().join(" ").contains("it restarts where you are"), "{page}");
        d.send("right");
        d.sees("2x");
        d.send("left");
        d.sees("1x");
        d.send("b\nb\nb");
        let from = now();
        plays(&mut d, from);
        assert_eq!(told("start").len(), 1, "nothing changed, nothing to start again");

        // Changed: a new start with the new value, on the moment the menu was opened at.
        menu(&mut d);
        option_row(&mut d);
        d.send("right");
        d.sees("2x");
        let from = now();
        d.send("b\nb\nb");
        d.wait(|_| told("start").len() == 2 && told("moment").len() == 1);
        plays(&mut d, from);
        let (starts, moments) = (told("start"), told("moment"));
        assert_eq!(starts[1][2], "2x", "the new core got the value");
        assert_ne!(starts[0][1], starts[1][1], "a new process");
        assert_eq!(moments[0][1], starts[1][1]);
        let (frame, saved): (u32, u32) = (moments[0][2].parse().unwrap(), moments[0][3].parse().unwrap());
        assert!(frame > 90 && saved > 0, "played on from frame {frame}, {saved} bytes of the battery save");
        let gone = starts[0][1].clone();
        d.wait(|_| !running(&gone));
        assert!(status_of(&d).contains("game=playing"), "{}", status_of(&d));
        let battery = std::fs::read(tmp.join("gb/Tobu Tobu Girl (World).srm")).expect("the battery save is on the card");
        assert!(battery.iter().any(|b| *b != 0));

        // The menu shows the value the core has, and leaving it starts nothing again.
        menu(&mut d);
        option_row(&mut d);
        d.sees("2x");
        d.send("b\nb\nb");
        let from = now();
        plays(&mut d, from);
        assert_eq!(told("start").len(), 2);

        // Another value and Load › From the start: the new start begins the game; the moment stays for the next Quit.
        menu(&mut d);
        option_row(&mut d);
        d.send("right");
        d.sees("4x");
        d.send("b\nb");
        focus(&mut d, "pause:Main", "Load");
        for _ in 0..12 {
            if d.frame().contains("Starts over") { break; }
            d.send("right");
            std::thread::sleep(Duration::from_millis(80));
        }
        d.sees("Starts over");
        let auto = pocket_ui::slots::auto_path(&tmp.join("states/gb/Tobu Tobu Girl (World)"));
        let continued = pocket_ui::slots::auto_candidates(&auto, true).into_iter().find_map(|p| std::fs::read(p).ok()).expect("a moment to continue");
        let from = now();
        d.send("a");
        d.wait(|_| told("start").len() == 3);
        plays(&mut d, from);
        assert_eq!(told("start")[2][2], "4x");
        assert_eq!(told("moment").len(), 1, "from the start: no moment loaded");
        // The new start saved the moment it left: the Continue there was is Previous quit now (docs/user/options.md).
        assert_eq!(std::fs::read(pocket_ui::slots::prev_path(&auto)).ok(), Some(continued));
        assert!(told("reset").is_empty(), "the new start is the restart, no reset of the old core");
        assert!(pocket_ui::state_file::exists(&pocket_ui::slots::auto_path(&tmp.join("states/gb/Tobu Tobu Girl (World)"))), "the moment waits until the next Quit");

        // Nothing changed since: From the start is the running core's reset again.
        menu(&mut d);
        focus(&mut d, "pause:Main", "Load");
        for _ in 0..12 {
            if d.frame().contains("Starts over") { break; }
            d.send("right");
            std::thread::sleep(Duration::from_millis(80));
        }
        d.send("a");
        d.wait(|_| told("reset").len() == 1);
        assert_eq!(told("start").len(), 3);

        // Options › Restart game, the last row: the same reset, after a second A. Another button takes the question back.
        menu(&mut d);
        focus(&mut d, "pause:Main", "Options");
        d.send("a");
        d.sees("Keep for");
        d.send("up");
        focus(&mut d, "pause:Options", "Restart game");
        d.send("a");
        d.sees("Press A again to restart");
        // Two quick presses are one question: the second comes before it could be read.
        d.send("up\ndown\na\na");
        d.sees("Press A again to restart");
        std::thread::sleep(pocket_ui::pause_options::Question::READ);
        assert_eq!(told("reset").len(), 1, "one A never restarts, nor one after another button, nor two quick ones");
        let from = now();
        d.send("a");
        d.wait(|_| told("reset").len() == 2);
        plays(&mut d, from);
        assert_eq!(told("start").len(), 3, "the running core's reset");
        let kept = std::fs::read(tmp.join("gb/Tobu Tobu Girl (World).srm")).expect("the battery save stays");
        assert!(kept.iter().zip(&battery).all(|(now, before)| *before == 0 || now == before), "what the game had saved is still there");

        // Cheats switched off that this core can't let go of: going back to the game is a new process on the same moment, once.
        menu(&mut d);
        let stuck = told("start")[2][1].clone();
        std::fs::write(tmp.join("pocket-core.cheats"), format!("{stuck}\n")).unwrap();
        let from = now();
        d.send("b");
        d.wait(|_| told("start").len() == 4 && told("moment").len() == 2);
        plays(&mut d, from);
        d.wait(|_| !running(&stuck));
        assert_eq!(told("start")[3][2], "4x", "the player's options stay");
        menu(&mut d);
        let from = now();
        d.send("b");
        plays(&mut d, from);
        assert_eq!(told("start").len(), 4, "the new process is free of them");

        // The core finds out only after the menu was closed: its word alone starts the game again on this moment, once. No file
        // says so, as when there is no room for one.
        let stuck = told("start")[3][1].clone();
        assert!(!tmp.join("pocket-core.cheats").exists());
        let env = std::fs::read(format!("/proc/{stuck}/environ")).unwrap();
        let fd = env.split(|b| *b == 0).find_map(|v| std::str::from_utf8(v).ok()?.strip_prefix(&format!("{}=", pocket_ui::fast_switch::HANDOFF_FD))).unwrap().to_string();
        let from = now();
        let mut line = std::fs::OpenOptions::new().write(true).open(format!("/proc/{stuck}/fd/{fd}")).unwrap();
        std::io::Write::write_all(&mut line, format!("{}\n", pocket_ui::fast_switch::CHEATS_STAY).as_bytes()).unwrap();
        drop(line);
        d.wait(|_| told("start").len() == 5 && told("moment").len() == 3);
        plays(&mut d, from);
        d.wait(|_| !running(&stuck));
        assert_eq!(told("start").len(), 5);
        assert!(status_of(&d).contains("game=playing"), "{}", status_of(&d));
    }

    /// A game of the second slot's card whose save another system keeps: the shelf asks, and on A the real pocket-core
    /// copies that save next to the game when it fits exactly, else plays without it. The other system's file is only read.
    #[test]
    fn a_second_card_game_takes_a_copy_of_a_save_that_fits() {
        let runtime = tempfile::Builder::new().prefix("pui-card-save-").tempdir().unwrap();
        let r = runtime.path();
        std::fs::set_permissions(r, std::os::unix::fs::PermissionsExt::from_mode(0o700)).unwrap();
        let display_log = r.join("compositor.log");
        let log = std::fs::File::create(&display_log).unwrap();
        let mut compositor = Stub { path: r.join("wayland-test"), child: Command::new("python3")
            .args(["-I", &format!("{ROOT}/scripts/wayland-player.py")]).arg(r.join("wayland-test"))
            .stdout(log.try_clone().unwrap()).stderr(log).spawn().expect("python3 for real player journeys") };
        test_clock::wait_for(|| compositor.path.exists() || compositor.child.try_wait().unwrap().is_some(), Duration::from_secs(5), "software EGL compositor");
        assert!(compositor.path.exists() && compositor.child.try_wait().unwrap().is_none(), "{}", std::fs::read_to_string(&display_log).unwrap());
        for (source, output) in [("scripts/crash-sweep/stub-core.c", "gambatte_libretro.so"), ("tests/fixtures/audio_sink.c", "libpulse-simple.so.0")] {
            let out = Command::new("cc").args(["-shared", "-fPIC", "-O1", "-o"]).arg(r.join(output))
                .arg(format!("{ROOT}/{source}")).arg("-lm").output().unwrap();
            assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        }
        // The stand-in core keeps 8192 bytes: the first game's save fits, the second one's is half of it.
        let games = [("Fits", 8192), ("Other", 4096)];
        let mut d = Driver::start("card-save", true, |tmp, cmd| {
            std::fs::write(tmp.join("data/settings.json"), r#"{"onboarded":true,"seen_version":"9.9.9","theme":"split","motion":"off","art":"off"}"#).unwrap();
            let card = tmp.join(".pocket-ui-test/card");
            std::fs::create_dir_all(card.join("roms/gb")).unwrap();
            std::fs::create_dir_all(card.join("saves/gb")).unwrap();
            for (game, size) in games {
                std::fs::write(card.join(format!("roms/gb/{game}.gb")), game).unwrap();
                std::fs::write(card.join(format!("saves/gb/{game}.srm")), vec![7; size]).unwrap();
            }
            cmd.env("POCKETUI_GAMES_CARD_ROOT", card.join("roms"))
                .env("POCKETUI_TEST_REAL_CORE", "1").env("POCKET_CORE_TEST", "1").env("TMPDIR", tmp).env("POCKETUI_HOST_BIN", env!("CARGO_BIN_EXE_pocket-core"))
                .env("POCKETUI_CORES", r).env("POCKETUI_STATES", tmp.join("states")).env("POCKETUI_TRACE", tmp.join("trace.txt"))
                .env("WAYLAND_DISPLAY", &compositor.path).env("XDG_RUNTIME_DIR", r)
                .env("LIBGL_ALWAYS_SOFTWARE", "1").env("vblank_mode", "0").env("LD_LIBRARY_PATH", r)
                .env("POCKET_CORE_AUDIO", "pulse").env("POCKET_TEST_AUDIO_OUT", tmp.join("audio.out"));
        });
        let tmp = d.card.tmp.clone();
        let card = tmp.join(".pocket-ui-test/card");
        d.sees("Game Boy");
        for (game, size) in games {
            d.send(&format!("play gb {}", card.join(format!("roms/gb/{game}.gb")).display()));
            let notice = d.sees("Another system's save");
            assert!(notice.contains("Start the game") && !notice.contains("Start as new"), "{notice}");
            let from = pocket_ui::trace::now_us() as f64 / 1e6;
            d.send("a");
            // The stand-in core writes its battery save once a second of play.
            d.wait(|_| presented_frames(&tmp.join("trace.txt")).iter().filter(|(t, _)| *t >= from).count() > 90);
            d.send("home");
            d.sees("Continue");
            d.send("up\na");
            d.wait(|d| status_of(d).contains("game=none"));
            let copied = size == 8192;
            let own = std::fs::read(card.join(format!("roms/gb/{game}.srm"))).unwrap();
            assert_eq!((own.len(), own[0]), (8192, if copied { 7 } else { 0 }), "{game}: the save the game played with");
            assert_eq!(std::fs::read(card.join(format!("saves/gb/{game}.srm"))).unwrap(), vec![7; size], "{game}: theirs as it was");
            let said = if copied { "second card: copied the save from saves/gb" } else { "second card: the game starts without the other system's save" };
            assert!(d.log().contains(said), "{game}: {}", d.log());
        }
        // The very first game's line about HOME waited while the card's save had the word; the next game says it.
        let told = tmp.join("data/home-told");
        assert!(!told.exists(), "the line about HOME took the place of the word about the save");
        d.send(&format!("play gb {}", card.join("roms/gb/Fits.gb").display()));
        d.wait(|_| told.exists());
        d.send("home");
        d.sees("Continue");
        d.send("up\na");
        d.wait(|d| status_of(d).contains("game=none"));
    }

    /// Fast-forward put on R2 in the pause menu, through the real pocket-core: R2 alone speeds the game up and the game no
    /// longer sees it, the next press ends it; every other button still reaches the game. Before, R2 is the game's.
    #[test]
    fn fast_forward_on_a_button_of_its_own_speeds_up_and_stays_out_of_the_game() {
        let runtime = tempfile::Builder::new().prefix("pui-ffkey-").tempdir().unwrap();
        let r = runtime.path();
        std::fs::set_permissions(r, std::os::unix::fs::PermissionsExt::from_mode(0o700)).unwrap();
        let display_log = r.join("compositor.log");
        let log = std::fs::File::create(&display_log).unwrap();
        let mut compositor = Stub { path: r.join("wayland-test"), child: Command::new("python3")
            .args(["-I", &format!("{ROOT}/scripts/wayland-player.py")]).arg(r.join("wayland-test"))
            .stdout(log.try_clone().unwrap()).stderr(log).spawn().expect("python3 for real player journeys") };
        test_clock::wait_for(|| compositor.path.exists() || compositor.child.try_wait().unwrap().is_some(), Duration::from_secs(5), "software EGL compositor");
        assert!(compositor.path.exists() && compositor.child.try_wait().unwrap().is_none(), "{}", std::fs::read_to_string(&display_log).unwrap());
        for (source, output) in [("restart_option_stub.c", "gambatte_libretro.so"), ("audio_sink.c", "libpulse-simple.so.0")] {
            let out = Command::new("cc").args(["-shared", "-fPIC", "-O1", "-DFPS=60", "-DRATE=48000", "-o"]).arg(r.join(output))
                .arg(format!("{ROOT}/tests/fixtures/{source}")).arg("-lm").output().unwrap();
            assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        }
        let mut d = Driver::start("ff-button", true, |tmp, cmd| {
            std::fs::write(tmp.join("data/settings.json"), r#"{"onboarded":true,"seen_version":"9.9.9","theme":"split","motion":"off","art":"off"}"#).unwrap();
            std::fs::write(tmp.join("data/curator.json"), r#"{"lens":false}"#).unwrap();
            cmd.env("POCKETUI_TEST_REAL_CORE", "1").env("POCKET_CORE_TEST", "1").env("TMPDIR", tmp).env("POCKETUI_HOST_BIN", env!("CARGO_BIN_EXE_pocket-core"))
                .env("POCKETUI_CORES", r).env("POCKETUI_STATES", tmp.join("states"))
                .env("POCKETUI_NAV_PROBE", tmp.join("nav.txt"))
                .env("WAYLAND_DISPLAY", &compositor.path).env("XDG_RUNTIME_DIR", r)
                .env("LIBGL_ALWAYS_SOFTWARE", "1").env("vblank_mode", "0").env("LD_LIBRARY_PATH", r)
                .env("POCKET_CORE_AUDIO", "pulse").env("POCKET_TEST_AUDIO_OUT", tmp.join("audio.out"))
                .env("POCKET_TEST_STARTS", tmp.join("starts.txt"));
        });
        let tmp = d.card.tmp.clone();
        // The buttons the game saw, each time they changed (RetroPad bits).
        let pads = || -> Vec<u32> {
            std::fs::read_to_string(tmp.join("starts.txt")).unwrap_or_default().split_inclusive('\n').filter(|l| l.ends_with('\n'))
                .filter(|l| l.starts_with("pad ")).filter_map(|l| l.split_whitespace().nth(2)?.parse().ok()).collect()
        };
        const R2: u32 = 1 << 13;
        const R3: u32 = 1 << 15;
        let core = |command: &str| std::fs::write(tmp.join("pocket-core.cmd"), format!("{command}\n")).unwrap();
        let focus = |d: &mut Driver, at: &str, row: &str| {
            let ready = |q: &Record| q.at.starts_with(at) && q.placed.iter().any(|(_, s)| s == "‹nav:focus›");
            for _ in 0..24 {
                let Some(q) = record_until(d, ready) else { break };
                if q.selected().iter().any(|s| s.starts_with(row)) { return; }
                d.send("down");
                std::thread::sleep(Duration::from_millis(60));
            }
            panic!("{row} on {at}\n{}", nav_record(d));
        };

        d.sees("Game Boy");
        d.send("a");
        d.sees("Tobu Tobu Girl");
        d.send("a");
        d.wait(|_| tmp.join("starts.txt").exists() && tmp.join("pocket-core.cmd").exists());
        core("press r2 300");
        d.wait(|_| pads() == [R2, 0]);
        assert!(!d.log().contains("fast-forward on"), "{}", d.log());

        d.send("home");
        d.sees("Continue");
        focus(&mut d, "pause:Main", "Options");
        d.send("a");
        focus(&mut d, "pause:Options", "Speed");
        d.send("a");
        focus(&mut d, "pause:Group", "Fast-forward button");
        d.send("right");
        // The speed's line names the button now.
        d.send("up");
        d.sees("R2 turns fast-forward on and off.");
        d.send("b\nb\nb");
        d.wait(|d| status_of(d).contains("game=playing"));

        core("press r2 300");
        d.wait(|d| d.log().contains("fast-forward on"));
        std::thread::sleep(Duration::from_millis(500));
        core("press r3 300");
        d.wait(|_| pads() == [R2, 0, R3, 0]);
        core("press r2 300");
        d.wait(|d| d.log().contains("fast-forward off"));
        std::thread::sleep(Duration::from_millis(500));
        assert_eq!(pads(), [R2, 0, R3, 0], "the chosen button is not the game's");
    }

    /// Live-process sleep and wake during active play (`pocket-ui` + `pocket-core` + stub core + audio sink +
    /// software-GL compositor): a synthetic power press darkens the screen, silences game audio, writes the
    /// auto-resume save state before entering suspend, and upon wake restores brightness, resumes frames and audio,
    /// and accepts pad input again.
    #[test]
    fn live_game_sleep_and_wake_saves_state_silences_audio_and_resumes_play() {
        let runtime = tempfile::Builder::new().prefix("pui-sleep-").tempdir().unwrap();
        let r = runtime.path();
        std::fs::set_permissions(r, std::os::unix::fs::PermissionsExt::from_mode(0o700)).unwrap();
        let display_log = r.join("compositor.log");
        let log = std::fs::File::create(&display_log).unwrap();
        let mut compositor = Stub {
            path: r.join("wayland-test"),
            child: Command::new("python3")
                .args(["-I", &format!("{ROOT}/scripts/wayland-player.py")])
                .arg(r.join("wayland-test"))
                .stdout(log.try_clone().unwrap())
                .stderr(log)
                .spawn()
                .expect("python3 for live sleep/wake journey"),
        };
        test_clock::wait_for(
            || compositor.path.exists() || compositor.child.try_wait().unwrap().is_some(),
            Duration::from_secs(5),
            "software EGL compositor",
        );
        assert!(compositor.path.exists() && compositor.child.try_wait().unwrap().is_none(), "{}", std::fs::read_to_string(&display_log).unwrap());
        let build = |source: &Path, output: &Path| {
            let out = Command::new("cc")
                .args(["-shared", "-fPIC", "-O1", "-DFPS=60", "-DRATE=48000", "-o"])
                .arg(output)
                .arg(source)
                .arg("-lm")
                .output()
                .unwrap();
            assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        };
        build(&PathBuf::from(format!("{ROOT}/scripts/crash-sweep/stub-core.c")), &r.join("gambatte_libretro.so"));
        build(&PathBuf::from(format!("{ROOT}/tests/fixtures/audio_sink.c")), &r.join("libpulse-simple.so.0"));

        let mut d = Driver::start("live-sleep-wake", true, |tmp, cmd| {
            std::fs::write(
                tmp.join("data/settings.json"),
                r#"{"onboarded":true,"seen_version":"9.9.9","theme":"split","motion":"off","art":"off"}"#,
            )
            .unwrap();
            std::fs::write(tmp.join("data/curator.json"), r#"{"lens":false}"#).unwrap();
            let light = tmp.join("backlight");
            std::fs::create_dir_all(&light).unwrap();
            std::fs::write(light.join("brightness"), "1200").unwrap();
            std::fs::write(light.join("max_brightness"), "2047").unwrap();
            let mock_suspend = tmp.join("mock-suspend");
            executable(
                &mock_suspend,
                r#"#!/bin/sh
cat "$POCKETUI_BACKLIGHT/brightness" > "$0.brightness" 2>/dev/null || true
printf 'entered\n' > "$0.entered"
# Block at least 3.2 s (sleep::BLOCKING_SUSPEND is 3 s) and until the test releases wake, capped at 30 s.
i=0
while [ "$i" -lt 32 ]; do sleep 0.1; i=$((i+1)); done
while [ ! -f "$0.wake" ] && [ "$i" -lt 300 ]; do sleep 0.05; i=$((i+1)); done
printf 'woke\n' > "$0.woke"
exit 0
"#,
            );
            cmd.env("POCKETUI_TEST_REAL_CORE", "1")
                .env("POCKET_CORE_TEST", "1")
                .env("TMPDIR", tmp)
                .env("POCKETUI_HOST_BIN", env!("CARGO_BIN_EXE_pocket-core"))
                .env("POCKETUI_CORES", r)
                .env("POCKETUI_STATES", tmp.join("states"))
                .env("POCKETUI_NAV_PROBE", tmp.join("nav.txt"))
                .env("POCKETUI_TRACE", tmp.join("trace.txt"))
                .env("POCKETUI_BACKLIGHT", &light)
                .env("POCKETUI_DARK_FILE", tmp.join("dark-brightness"))
                .env("POCKETUI_POWER_KEY", "1")
                .env("POCKETUI_SUSPEND_CMD", &mock_suspend)
                .env("WAYLAND_DISPLAY", &compositor.path)
                .env("XDG_RUNTIME_DIR", r)
                .env("LIBGL_ALWAYS_SOFTWARE", "1")
                .env("vblank_mode", "0")
                .env("LD_LIBRARY_PATH", r)
                .env("POCKET_CORE_AUDIO", "pulse")
                .env("POCKET_TEST_AUDIO_OUT", tmp.join("audio.out"));
        });

        let (audio_out, trace_txt) = (d.card.tmp.join("audio.out"), d.card.tmp.join("trace.txt"));
        let brightness_path = d.card.tmp.join("backlight/brightness");
        let suspend_entered = d.card.tmp.join("mock-suspend.entered");
        let suspend_brightness = d.card.tmp.join("mock-suspend.brightness");
        let suspend_wake = d.card.tmp.join("mock-suspend.wake");
        let suspend_woke = d.card.tmp.join("mock-suspend.woke");
        let sounding_rows = |path: &Path| whole_rows(path, 3).into_iter().filter(|v| v[2] > 0.0).collect::<Vec<_>>();
        let pictures = |from: f64| -> std::collections::HashSet<String> {
            std::fs::read_to_string(&display_log)
                .unwrap_or_default()
                .split_inclusive('\n')
                .filter(|l| l.ends_with('\n'))
                .filter_map(|line| {
                    let fields: Vec<_> = line.split_whitespace().collect();
                    if fields.first() != Some(&"buffer") || fields.len() != 4 {
                        return None;
                    }
                    let t: f64 = fields[1].parse().ok()?;
                    (t >= from).then_some(fields[3].to_string())
                })
                .collect()
        };
        let now = || pocket_ui::trace::now_us() as f64 / 1e6;

        // Launch the game and wait for steady video + audio before triggering sleep.
        d.sees("Game Boy");
        d.send("a");
        d.sees("Tobu Tobu Girl");
        d.send("a");
        d.wait(|_| !sounding_rows(&audio_out).is_empty() && !presented_frames(&trace_txt).is_empty());
        let start_t = now();
        let start_frame = presented_frames(&trace_txt).last().unwrap().1;
        d.wait(|_| {
            let max_f = presented_frames(&trace_txt).iter().map(|(_, n)| *n).max().unwrap_or(0);
            max_f.saturating_sub(start_frame) >= 35
                && pictures(start_t).len() >= 10
                && sounding_rows(&audio_out).iter().filter(|v| v[0] >= start_t).count() > 10
        });

        // Short Power press during active play triggers live sleep (darken, pause/silence core, autosave, suspend).
        d.send("power");
        d.wait(|_| suspend_entered.exists());

        // Before wake: screen is dark, the auto-resume state was written with played frames, and audio is silent.
        assert_eq!(std::fs::read_to_string(&suspend_brightness).unwrap_or_default().trim(), "0", "screen darkened before suspend");
        assert_eq!(std::fs::read_to_string(&brightness_path).unwrap_or_default().trim(), "0", "screen stays dark during suspend");
        let state = pocket_ui::slots::auto_path(&d.card.tmp.join("states/gb/Tobu Tobu Girl (World)"));
        assert!(pocket_ui::state_file::exists(&state), "sleep saved the auto-resume state before suspend\nlog:\n{}", d.log());
        let saved = pocket_ui::state_file::read(&state).unwrap();
        assert!(saved.starts_with(b"STUBSTATE"), "sleep save belongs to the running stub core");
        let saved_frames = u32::from_le_bytes(saved[16..20].try_into().unwrap());
        assert!(saved_frames >= 30, "sleep save captured played frames: {saved_frames}");
        assert!(d.card.tmp.join("data/resume.json").exists(), "resume note written while asleep");

        // Audio and video must both be quiet while suspended.
        let mut quiet_sound = Vec::new();
        test_clock::wait_for(
            || {
                quiet_sound = sounding_rows(&audio_out);
                quiet_sound.last().is_none_or(|v| v[0] < now() - 0.4)
            },
            Duration::from_secs(10),
            "audio silence while asleep",
        );
        let asleep_frames = presented_frames(&trace_txt).last().map(|(_, n)| *n).unwrap_or(0);
        std::thread::sleep(Duration::from_millis(350));
        assert_eq!(sounding_rows(&audio_out).len(), quiet_sound.len(), "no audio blocks may arrive while suspended");
        assert_eq!(presented_frames(&trace_txt).last().map(|(_, n)| *n).unwrap_or(0), asleep_frames, "no frames may advance while suspended");

        // Release the mock suspend command to simulate wake.
        let wake_t = now();
        std::fs::write(&suspend_wake, "1").unwrap();
        d.wait(|_| suspend_woke.exists());
        d.wait(|_| std::fs::read_to_string(&brightness_path).unwrap_or_default().trim() == "1200");
        d.wait(|d| !d.card.tmp.join("data/resume.json").exists() && d.log().contains("sleep: awake"));

        // After wake: frames advance past the pre-sleep count, compositor gets new pictures, and audio flows again.
        d.wait(|_| {
            let max_f = presented_frames(&trace_txt).iter().map(|(_, n)| *n).max().unwrap_or(0);
            max_f.saturating_sub(asleep_frames) >= 30
                && pictures(wake_t).len() >= 10
                && sounding_rows(&audio_out).iter().filter(|v| v[0] >= wake_t).count() > 10
        });
        let all_presented: Vec<u64> = presented_frames(&trace_txt).into_iter().map(|(_, n)| n).filter(|&n| n > 0).collect();
        assert!(all_presented.windows(2).all(|w| w[1] >= w[0]), "frames never went backwards across sleep/wake");

        // Pad input works again after WAKE_QUIET: HOME opens the Pause menu, B resumes active play, Save & quit returns to shelf.
        std::thread::sleep(Duration::from_millis(750));
        d.send("home");
        d.sees("Continue");
        d.wait(|d| d.log().contains("play paused"));
        let resume_t = now();
        let paused_frame = presented_frames(&trace_txt).last().map(|(_, n)| *n).unwrap_or(0);
        d.send("b");
        d.wait(|_| {
            let max_f = presented_frames(&trace_txt).iter().map(|(_, n)| *n).max().unwrap_or(0);
            max_f.saturating_sub(paused_frame) >= 15
                && sounding_rows(&audio_out).iter().filter(|v| v[0] >= resume_t).count() >= 5
        });

        d.send("home");
        d.sees("Continue");
        let ready = |q: &Record| q.at == "pause:Main" && q.placed.iter().any(|(_, s)| s == "‹nav:focus›");
        for _ in 0..12 {
            if record_until(&mut d, ready).unwrap().selected().iter().any(|s| s == "Save & quit") {
                break;
            }
            d.send("down");
        }
        assert!(record_until(&mut d, ready).unwrap().selected().iter().any(|s| s == "Save & quit"), "Save & quit reachable after wake");
        d.send("a");
        d.wait(|d| !status_of(d).contains("game=playing") && !status_of(d).contains("game=paused"));
        d.sees("Tobu Tobu Girl");
    }

    #[test]
    fn first_game_tips_end_when_the_player_goes_straight_to_play() {
        let mut d = Driver::start("play-with-tips", true, |tmp, _| {
            std::fs::write(tmp.join("data/curator.json"), r#"{"lens":false}"#).unwrap();
            std::fs::write(tmp.join("data/settings.json"), r#"{"onboarded":true,"seen_version":"9.9.9","first_game_tip":"details"}"#).unwrap();
        });
        d.sees("Game Boy");
        d.sees("Skip tips");
        d.send("a");
        d.wait(|d| d.card.tmp.join("run-game.started").exists());
        d.wait(|d| pocket_ui::settings::Settings::load(&d.card.tmp.join("data")).first_game_tip.is_none());
    }

    fn first_start_game(name: &str) -> Driver {
        Driver::start(name, true, |tmp, cmd| {
            std::fs::write(tmp.join("data/curator.json"), r#"{"lens":false}"#).unwrap();
            let host = tmp.join("pocket-core-stand-in");
            std::fs::write(&host, "").unwrap();
            cmd.env("POCKETUI_HOST_BIN", host).env("POCKETUI_STATES", tmp.join("states"));
        })
    }

    /// The 0.5 hand test (15.11.2026): the controls card at a console's first start was bloat. The first game of a
    /// console pocket-core plays starts with the one A, as every other start: no card over it, nothing to press away, no
    /// twelve-second wait. (Before, the card came first and the game only after another press or the timeout.)
    #[test]
    fn a_consoles_first_start_goes_straight_to_the_game_without_a_card() {
        let mut d = first_start_game("first-start-no-card");
        d.sees("Game Boy");
        d.send("a");
        d.sees("Tobu Tobu Girl");
        let asked = Instant::now();
        d.send("a");
        d.wait(|d| d.card.tmp.join("run-game.started").exists());
        let log = d.log();
        assert!(!log.contains("controls card"), "no controls card before the game: {log}");
        assert!(asked.elapsed() < test_clock::timeout(Duration::from_secs(8)), "the one A starts the game, no card waits for a press or its timeout: {log}");
        assert!(!d.card.tmp.join("data/controls-card-seen").exists(), "no list of consoles that had a card is kept");
    }

    /// `first_start_game` on the shelf of its console, over a note of the game played before, with `prepare` adding to the card.
    fn before_a_start(name: &str, prepare: impl FnOnce(&Path, &mut Command)) -> (Driver, PathBuf) {
        let mut d = Driver::start(name, true, |tmp, cmd| {
            std::fs::write(tmp.join("data/curator.json"), r#"{"lens":false}"#).unwrap();
            std::fs::write(tmp.join("pocket-core-stand-in"), "").unwrap();
            std::fs::write(tmp.join("data/last-game.json"), serde_json::json!({"path": tmp.join("gb/Before.gb"), "ended": "ok"}).to_string()).unwrap();
            cmd.env("POCKETUI_HOST_BIN", tmp.join("pocket-core-stand-in")).env("POCKETUI_STATES", tmp.join("states"));
            prepare(tmp, cmd);
        });
        d.sees("Game Boy");
        d.send("a");
        d.sees("Tobu Tobu Girl");
        let note = d.card.tmp.join("data/last-game.json");
        (d, note)
    }

    /// The next start of the Pocket would open Home and not the game that never ran.
    fn last_is_the_one_before(d: &Driver) -> bool {
        use pocket_ui::on_start::{last_game, Ended};
        last_game(&d.card.tmp.join("data")).is_some_and(|l| l.ended == Ended::Ok && l.path.ends_with("gb/Before.gb"))
    }

    fn started(d: &Driver) -> bool {
        d.card.tmp.join("run-game.started").exists()
    }

    /// The system gives the start no process: said once, the shelf answers at once, nothing says that the game plays, and the
    /// same A works as soon as the player is there again.
    #[test]
    fn a_start_that_gets_no_process_leaves_everything_as_before_a() {
        let (mut d, _) = before_a_start("no-process", |tmp, _| std::fs::rename(tmp.join("run-game"), tmp.join("away")).unwrap());
        d.send("a");
        d.wait(|d| d.log().contains("got no process"));
        let said = d.sees("The emulator couldn't start this game.");
        assert!(last_is_the_one_before(&d), "{said}");
        assert_eq!(d.log().matches("got no process").count(), 1, "no second try with the same player: {}", d.log());
        d.send("b");
        d.wait_frame(|t| t.contains("Tobu Tobu Girl") && !t.contains("couldn't start"));
        std::fs::rename(d.card.tmp.join("away"), d.card.tmp.join("run-game")).unwrap();
        d.send("a");
        d.wait(|d| started(d));
        assert!(!last_is_the_one_before(&d));
    }

    /// The note of a restore that was cut off can't be read. No game starts over its files, the shelf says why and takes the
    /// next key and tap; the note stays byte for byte, and with it gone the game starts.
    #[test]
    fn a_damaged_restore_stops_the_start_and_not_the_shelf() {
        let (mut d, _) = before_a_start("restore-damaged", |tmp, cmd| {
            let history = tmp.join("saves/backup").join(pocket_ui::save_history::DIR_NAME);
            std::fs::create_dir_all(&history).unwrap();
            std::fs::write(history.join(".restore-tx.json"), b"{ half a no").unwrap();
            std::fs::write(tmp.join("gb/Zzz Second.gb"), b"x").unwrap();
            cmd.env("POCKET_CORE_SAVE_DIR", tmp.join("saves")).env("POCKETUI_NAV_PROBE", tmp.join("nav.tsv"));
        });
        let note = d.card.tmp.join("saves/backup").join(pocket_ui::save_history::DIR_NAME).join(".restore-tx.json");
        let why = "Could not finish restoring an older save.";
        for by_tap in [false, true] {
            d.send("a");
            let said = d.sees(why);
            assert!(!started(&d) && last_is_the_one_before(&d), "{said}");
            assert_eq!(std::fs::read(&note).unwrap(), b"{ half a no");
            if by_tap {
                let nav = nav_record(&mut d);
                let other = nav.lines().filter_map(|l| l.strip_prefix("@hit\t")).map(|l| l.split('\t').map(|n| n.parse::<f32>().unwrap()).collect::<Vec<_>>());
                let at = other.filter(|h| h[4] == 1.0).map(|h| format!("{} {}", (h[0] + h[2]) / 2.0 / 1240.0, (h[1] + h[3]) / 2.0 / 1080.0)).next().expect("the shelf's second game");
                // One tap closes what was said, the next one goes to the other game.
                d.send(&format!("tap {at}"));
                d.wait_frame(|t| !t.contains(why));
                d.send(&format!("tap {at}"));
                d.sees("Zzz Second");
                assert!(!started(&d) && last_is_the_one_before(&d), "{}", d.log());
            } else {
                d.send("b");
                d.wait_frame(|t| !t.contains(why) && t.contains("Tobu Tobu Girl"));
            }
        }
        std::fs::remove_file(&note).unwrap();
        d.send("a");
        d.wait(|d| started(d));
    }

    /// The power went between the two halves of putting a PSP save back, and the note about it is damaged. The PSP's games wait
    /// and say why, every other console plays, and nothing beside the save is touched. With the note whole again the same A ends
    /// the restore first: the game finds one whole save folder.
    #[test]
    fn a_psp_save_between_two_folders_holds_only_the_psps_games() {
        const SLOT: &str = "ULUS10041";
        let hash = |b: &[u8]| pocket_ui::fsutil::sha256_hex(b);
        let ours = format!(".pui-slot-{}", &hash(SLOT.as_bytes())[..16]);
        let files = |of: &str| [("DATA.BIN", format!("{of} data")), (if of == "old" { "ICON0.PNG" } else { "ICON1.PMF" }, of.to_string()), ("PARAM.SFO", format!("{of} title"))];
        let part = |of: &str| -> serde_json::Value {
            files(of).iter().map(|(n, b)| serde_json::json!({"path": n, "bytes": b.len(), "sha256": hash(b.as_bytes())})).collect()
        };
        let good = serde_json::json!({"version": 1, "slot": SLOT, "phase": "Ready", "old": part("old"), "new": part("new")}).to_string();
        let mut d = Driver::start("psp-between", true, |tmp, cmd| {
            std::fs::write(tmp.join("data/curator.json"), r#"{"lens":false}"#).unwrap();
            std::fs::write(tmp.join("data/controls-card-seen"), "psp\n").unwrap();
            std::fs::write(tmp.join("pocket-core-stand-in"), "").unwrap();
            add_system(tmp, "psp", "PlayStation Portable", ".iso", &["Test game.iso"]);
            let saves = tmp.join("psp/PSP/SAVEDATA");
            for (dir, of) in [(".old", "old"), (".new", "new")] {
                let dir = saves.join(format!("{ours}{dir}"));
                std::fs::create_dir_all(&dir).unwrap();
                files(of).iter().for_each(|(n, b)| std::fs::write(dir.join(n), b).unwrap());
            }
            std::fs::write(saves.join(format!("{ours}.json")), &good[..good.len() / 2]).unwrap();
            std::fs::write(tmp.join("data/psp-restores.json"), serde_json::json!([saves]).to_string()).unwrap();
            cmd.env("POCKETUI_HOST_BIN", tmp.join("pocket-core-stand-in")).env("POCKETUI_STATES", tmp.join("states"));
        });
        let tmp = d.card.tmp.clone();
        let saves = tmp.join("psp/PSP/SAVEDATA");
        let all = || {
            let mut found = Vec::new();
            for e in std::fs::read_dir(&saves).unwrap().map(|e| e.unwrap()) {
                let name = e.file_name().into_string().unwrap();
                match std::fs::read_dir(e.path()) {
                    Ok(dir) => found.extend(dir.map(|f| f.unwrap()).map(|f| (format!("{name}/{}", f.file_name().to_string_lossy()), std::fs::read(f.path()).unwrap()))),
                    Err(_) => found.push((name, std::fs::read(e.path()).unwrap())),
                }
            }
            found.sort();
            found
        };
        let was = all();
        // The console's page is a shelf of its own on Home.
        let to_console = |d: &mut Driver, title: &str| {
            d.wait(|d| { let there = d.frame().lines().any(|l| l == title); if !there { d.send("right") } there });
            d.send("a");
        };
        to_console(&mut d, "PlayStation Portable");
        d.sees("Test game");
        d.send("a");
        let said = d.wait_frame(|t| t.split_whitespace().collect::<Vec<_>>().join(" ").contains("A PSP save was being put back when the power went"));
        assert!(!started(&d) && all() == was, "{said}");
        d.send("b");
        d.wait_frame(|t| !t.contains("PSP save was being put back"));

        std::fs::write(saves.join(format!("{ours}.json")), &good).unwrap();
        d.send("a");
        d.wait(|d| started(d));
        let want: Vec<(String, Vec<u8>)> = files("new").iter().map(|(n, b)| (format!("{SLOT}/{n}"), b.clone().into_bytes())).collect();
        assert_eq!(all(), want, "the new save, whole, and nothing beside it");
        assert!(!tmp.join("data/psp-restores.json").exists());

        // Damaged again, and another console: it plays.
        let mut d2 = Driver::start("psp-between-gb", true, |tmp, cmd| {
            std::fs::write(tmp.join("data/curator.json"), r#"{"lens":false}"#).unwrap();
            std::fs::write(tmp.join("pocket-core-stand-in"), "").unwrap();
            let saves = tmp.join("psp/PSP/SAVEDATA");
            std::fs::create_dir_all(&saves).unwrap();
            std::fs::write(saves.join(format!("{ours}.json")), "{").unwrap();
            std::fs::write(tmp.join("data/psp-restores.json"), serde_json::json!([saves]).to_string()).unwrap();
            cmd.env("POCKETUI_HOST_BIN", tmp.join("pocket-core-stand-in")).env("POCKETUI_STATES", tmp.join("states"));
        });
        d2.sees("Game Boy");
        d2.send("a");
        d2.sees("Tobu Tobu Girl");
        d2.send("a");
        d2.wait(|d| started(d));
        assert_eq!(std::fs::read(d2.card.tmp.join("psp/PSP/SAVEDATA").join(format!("{ours}.json"))).unwrap(), b"{");
    }

    /// The first tap on a dialog's row goes there, and the second one chooses it.
    fn choose_by_finger(d: &mut Driver, row: &str) {
        let at = text_place(d, row);
        d.send(&format!("tap {at}"));
        assert!(nav_record(d).contains("@list\t2\t3\t"), "{row}");
        d.send(&format!("tap {at}"));
    }

    /// The questions before a start, in Large text on the Brick's screen: nothing of them is cut short or runs past the
    /// picture, in either of Retro's letters and in every language those have letters for.
    #[test]
    fn the_questions_before_a_start_are_whole_in_every_letter() {
        let card = Card::new("start-questions");
        let mut bad = Vec::new();
        for lang in ["en", "de", "es", "fr", "it", "pt", "vi"] {
            for letters in ["departure", "pixelify"] {
                for state in ["old-saves", "old-states", "patch-gone"] {
                    let at = format!("{state}-{lang}-{letters}");
                    let (png, notes) = (card.tmp.join(format!("{at}.png")), card.tmp.join(format!("{at}.tsv")));
                    let mut cmd = Command::new(env!("CARGO_BIN_EXE_pocket-ui"));
                    if let Some(stub) = &card.stub { cmd.env("WAYLAND_DISPLAY", &stub.path); }
                    let out = cmd.args(["--snapshot", state]).arg(&png)
                        .env("POCKETUI_MOCK", "1").env("POCKETUI_DATA", card.tmp.join("data")).env("POCKETUI_ES_SYSTEMS", card.tmp.join("es_systems.cfg"))
                        .env("POCKETUI_SNAPSHOT_SIZE", "1024x768").env("POCKETUI_TEXT_SIZE", "large").env("POCKETUI_LANG", lang)
                        .env("POCKETUI_FONT", "retro").env("POCKETUI_RETRO_LETTERS", letters).env("POCKETUI_I18N_MISSES", &notes)
                        .output().unwrap();
                    assert!(out.status.success() && png.exists(), "{at}: {}", String::from_utf8_lossy(&out.stderr));
                    // No file: the painter had nothing to note.
                    let notes = std::fs::read_to_string(&notes).unwrap_or_default();
                    bad.extend(notes.lines().filter(|l| l.starts_with("C\t") || l.starts_with("X\t") || l.starts_with("W\t")).map(|l| format!("{at}: {l}")));
                }
            }
        }
        assert!(bad.is_empty(), "{}", bad.join("\n"));
    }

    /// The same questions on the backup page, under the list there: read to their end, with how many there are, on every kind
    /// of screen in Large text.
    #[test]
    fn the_backups_question_is_read_to_its_end_on_every_screen() {
        use pocket_ui::i18n::{tr_in, Lang};
        const ASKS: &str = "Older versions kept one set of save states for the original and the patch. Which one did you play?";
        let card = Card::new("backup-question");
        let systems = std::fs::read_to_string(card.tmp.join("es_systems.cfg")).unwrap();
        let gba = format!("<system><name>gba</name><fullname>Game Boy Advance</fullname><path>{}</path><extension>.gba</extension></system></systemList>", card.tmp.join("gba").display());
        std::fs::create_dir_all(card.tmp.join("gba")).unwrap();
        std::fs::write(card.tmp.join("gba/Tide.gba"), "game").unwrap();
        assert!(systems.contains("</systemList>"));
        std::fs::write(card.tmp.join("es_systems.cfg"), systems.replace("</systemList>", &gba)).unwrap();
        let squeeze = |s: &str| s.split_whitespace().collect::<Vec<_>>().join(" ");
        let mut bad = Vec::new();
        for lang in ["en", "de", "es", "fr", "it", "pt", "vi"] {
            for size in ["640x480", "720x720", "1024x768", "1920x1080"] {
                for (font, letters) in [("barlow", "departure"), ("retro", "departure"), ("retro", "pixelify")] {
                    let at = format!("{size}-{lang}-{font}-{letters}");
                    let (png, words) = (card.tmp.join(format!("{at}.png")), card.tmp.join(format!("{at}.txt")));
                    let mut cmd = Command::new(env!("CARGO_BIN_EXE_pocket-ui"));
                    if let Some(stub) = &card.stub { cmd.env("WAYLAND_DISPLAY", &stub.path); }
                    let out = cmd.args(["--snapshot", "backup:saves-whose-states"]).arg(&png)
                        .env("POCKETUI_MOCK", "1").env("POCKETUI_DATA", card.tmp.join("data")).env("POCKETUI_ES_SYSTEMS", card.tmp.join("es_systems.cfg"))
                        .env("POCKETUI_SNAPSHOT_SIZE", size).env("POCKETUI_TEXT_SIZE", "large").env("POCKETUI_LANG", lang)
                        .env("POCKETUI_FONT", font).env("POCKETUI_RETRO_LETTERS", letters).env("POCKETUI_VISIBLE_TEXT", &words)
                        .output().unwrap();
                    assert!(out.status.success() && png.exists(), "{at}: {}", String::from_utf8_lossy(&out.stderr));
                    let shown = squeeze(&std::fs::read_to_string(&words).expect("the text on the page").replace('\u{200b}', ""));
                    let l = Lang::from_locale(lang);
                    for line in [ASKS, "Harbour Lights (Europe) (En,Fr,De) · Game Boy Advance", "Question 1 of 2.", "Leave them in the backup", "The original's", "The patch's"] {
                        let line = squeeze(&tr_in(l, line));
                        if !shown.contains(&line) { bad.push(format!("{at}: without {line:?}")); }
                    }
                }
            }
        }
        assert!(bad.is_empty(), "{}", bad.join("\n"));
    }

    /// Old files that the game and the patch beside it both wrote into. The start asks whose they are, for each kind on its
    /// own, by key and by finger; B leaves every file where it is; the answer moves the patch's files to its own names and
    /// the start goes on. It never asks again.
    #[test]
    fn old_shared_saves_are_asked_about_once_and_nothing_moves_before() {
        let (mut d, _) = before_a_start("old-saves", |tmp, cmd| {
            std::fs::write(tmp.join("gb/Tobu Tobu Girl (World).ips"), b"PATCHEOF").unwrap();
            std::fs::write(tmp.join("gb/Tobu Tobu Girl (World).srm"), b"whose save").unwrap();
            std::fs::create_dir_all(tmp.join("states/gb")).unwrap();
            std::fs::write(tmp.join("states/gb/Tobu Tobu Girl (World).pstate1"), b"whose slot").unwrap();
            cmd.env("POCKETUI_NAV_PROBE", tmp.join("nav.tsv"));
        });
        // The patch goes by its own name.
        const PATCH: &str = "Tobu Tobu Girl (World).ips";
        let tmp = d.card.tmp.clone();
        let (gb, states) = (tmp.join("gb"), tmp.join("states/gb"));
        let key = pocket_ui::softpatch::patch_key(&[gb.join("Tobu Tobu Girl (World).ips")]).unwrap();
        let theirs = pocket_ui::softpatch::stem_with_key("Tobu Tobu Girl (World)", &key);
        let names = |dir: &Path| {
            let mut n: Vec<String> = std::fs::read_dir(dir).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).filter(|n| !n.starts_with(".pui-")).collect();
            n.sort();
            n
        };
        let was = (names(&gb), names(&states));
        d.send("a");
        let asked = d.sees("Whose saves are these?");
        assert!(asked.contains("The original's") && asked.contains(PATCH), "{asked}");
        d.send("b");
        d.wait_frame(|t| !t.contains("Whose saves are these?") && t.contains("Tobu Tobu Girl"));
        // The first answer alone moves nothing either.
        d.send("a");
        d.sees("Whose saves are these?");
        choose_by_finger(&mut d, PATCH);
        d.sees("Whose save states are these?");
        d.send("b");
        d.wait_frame(|t| !t.contains("Whose save states are these?"));
        assert_eq!((names(&gb), names(&states)), was);
        assert!(!started(&d) && last_is_the_one_before(&d), "{}", d.log());

        d.send("a");
        d.sees("Whose saves are these?");
        choose_by_finger(&mut d, PATCH);
        d.sees("Whose save states are these?");
        // Down from Cancel: the original's.
        d.send("down\na");
        d.wait(|d| started(d));
        assert_eq!(std::fs::read(gb.join(format!("{theirs}.srm"))).unwrap(), b"whose save");
        assert!(!gb.join("Tobu Tobu Girl (World).srm").exists());
        assert_eq!(std::fs::read(states.join("Tobu Tobu Girl (World).pstate1")).unwrap(), b"whose slot", "the original's");
        d.restart(|tmp, cmd| {
            let _ = std::fs::remove_file(tmp.join("run-game.started"));
            cmd.env("POCKETUI_HOST_BIN", tmp.join("pocket-core-stand-in")).env("POCKETUI_STATES", tmp.join("states"));
        });
        d.sees("Game Boy");
        d.send("a");
        d.sees("Tobu Tobu Girl");
        d.send("a");
        // A question would hold the start until somebody answers it.
        d.wait(|d| started(d));
    }

    /// Another patch comes under the same name while the question is open (the file share). The answer was about the one before:
    /// nothing moves, it is asked again, and only then do the files go to the patch that lies there now.
    #[test]
    fn a_patch_that_changes_during_the_question_is_asked_about_again() {
        let (mut d, _) = before_a_start("old-saves-other-patch", |tmp, cmd| {
            cmd.env("POCKETUI_NAV_PROBE", tmp.join("nav.tsv"));
            std::fs::write(tmp.join("gb/Tobu Tobu Girl (World).ips"), b"PATCHEOF").unwrap();
            std::fs::write(tmp.join("gb/Tobu Tobu Girl (World).srm"), b"whose save").unwrap();
        });
        let gb = d.card.tmp.join("gb");
        let patch = gb.join("Tobu Tobu Girl (World).ips");
        d.send("a");
        d.sees("Whose saves are these?");
        std::fs::write(&patch, b"PATCH\x00\x00\x01\x00\x01ZEOF").unwrap();
        choose_by_finger(&mut d, "Tobu Tobu Girl (World).ips");
        // A new question, on its first row again: it may be there before a frame without one is seen.
        d.wait(|d| d.frame().contains("Whose saves are these?") && nav_record(d).contains("@list\t0\t3\t"));
        assert!(!started(&d), "{}", d.log());
        assert_eq!(std::fs::read(gb.join("Tobu Tobu Girl (World).srm")).unwrap(), b"whose save", "nothing has moved");
        choose_by_finger(&mut d, "Tobu Tobu Girl (World).ips");
        d.wait(|d| started(d));
        let now = pocket_ui::softpatch::patch_key(&[patch]).unwrap();
        let theirs = pocket_ui::softpatch::stem_with_key("Tobu Tobu Girl (World)", &now);
        assert_eq!(std::fs::read(gb.join(format!("{theirs}.srm"))).unwrap(), b"whose save");
    }

    /// The chosen patch is gone from the card: the game doesn't start as something else. The player can play the original, or
    /// go back.
    #[test]
    fn a_chosen_patch_that_is_gone_is_said_before_the_start() {
        let (mut d, _) = before_a_start("patch-gone", |tmp, _| {
            let choices = serde_json::json!({"gb/Tobu Tobu Girl (World).gb": "patches/Tobu Tobu Girl (World)/Second Quest.ips"});
            // The key is the game's place below `roms/`; this card has none, so it is the whole path.
            let whole = serde_json::json!({tmp.join("gb/Tobu Tobu Girl (World).gb").to_str().unwrap(): choices["gb/Tobu Tobu Girl (World).gb"]});
            std::fs::write(tmp.join("data").join(pocket_ui::softpatch::CHOICES_FILE), whole.to_string()).unwrap();
        });
        d.send("a");
        let said = d.sees("The patch is gone");
        assert!(said.contains("Second Quest"), "{said}");
        d.send("b");
        d.wait_frame(|t| !t.contains("The patch is gone"));
        assert!(!started(&d) && last_is_the_one_before(&d), "{}", d.log());
        d.send("a");
        d.sees("Play the original");
        d.send("down\na");
        d.wait(|d| started(d));
    }

    /// Down a settings page to the row that says `help` under the list, however it is wrapped there.
    fn down_to(d: &mut Driver, help: &str) {
        d.wait(|d| {
            let there = d.frame().split_whitespace().collect::<Vec<_>>().join(" ").contains(help);
            if !there {
                d.send("down");
            }
            there
        });
    }

    /// A on a TV that plays a new game goes on with the very run, on the Cabinet and on Pocket TV. What lies beside the
    /// game by then, its own save or a patch, is what it starts with instead: the player gets no memory of the run.
    #[test]
    fn a_on_the_tv_goes_on_only_with_a_game_that_is_still_new() {
        let cores = tempfile::Builder::new().prefix("pocketui-journey-tv-core-").tempdir().unwrap();
        let out = Command::new("cc").args(["-shared", "-fPIC", "-O1", "-DFPS=60", "-DRATE=48000", "-o"]).arg(cores.path().join("gambatte_libretro.so"))
            .arg(concat!(env!("CARGO_MANIFEST_DIR"), "/scripts/crash-sweep/stub-core.c")).arg("-lm").output().unwrap();
        assert!(out.status.success(), "cc: {}", String::from_utf8_lossy(&out.stderr));
        for pocket_tv in [false, true] {
            for (comes, why) in [("", ""), ("srm", "it has a save of its own"), ("ips", "there is a patch for it")] {
                let name = format!("tv-{}-{comes}", if pocket_tv { "pocket" } else { "cabinet" });
                let mut d = Driver::start(&name, true, |tmp, cmd| {
                    let look = if pocket_tv { "shelf" } else { "cabinet" };
                    std::fs::write(tmp.join("data/settings.json"), format!(r#"{{"onboarded":true,"seen_version":"9.9.9","theme":"{look}","motion":"off","art":"off"}}"#)).unwrap();
                    std::fs::write(tmp.join("data/curator.json"), r#"{"lens":false}"#).unwrap();
                    std::fs::remove_file(tmp.join("segacd/Pocket CD Demo (USA).cue")).unwrap();
                    let run = tmp.join("run-game");
                    // It waits for the run's state as long as pocket-core does.
                    let body = std::fs::read_to_string(&run).unwrap().replacen("\n",
                        "\nn=0; while [ -n \"$POCKET_CORE_SHOWCASE_STATE\" ] && [ ! -s \"$POCKET_CORE_SHOWCASE_STATE\" ] && [ $n -lt 30 ]; do sleep 0.05; n=$((n+1)); done\
                        \nif [ -s \"$POCKET_CORE_SHOWCASE_STATE\" ]; then echo goes-on; else echo \"new:$POCKET_CORE_SHOWCASE_STATE\"; fi > \"$0.from\"\n", 1);
                    std::fs::remove_file(&run).unwrap();
                    executable(&run, &body);
                    cmd.env("POCKETUI_HOST_BIN", env!("CARGO_BIN_EXE_pocket-core")).env("POCKETUI_CORES", cores.path())
                        .env("POCKETUI_STATES", tmp.join("states")).env("POCKETUI_SHOWCASE", "1");
                });
                d.sees("Game Boy");
                if pocket_tv {
                    d.send("start");
                    d.sees("Layout");
                    d.send("down\ndown\ndown\ndown\ndown\ndown\ndown\na");
                    d.sees("TV on the cabinet");
                    down_to(&mut d, pocket_ui::pocket_tv::BLURB);
                    d.send("a");
                    down_to(&mut d, pocket_ui::pocket_tv::HELP_START_NOW);
                    d.send("a");
                }
                // The run's screens are there, and on the glass.
                let tmp = d.card.tmp.clone();
                let screens = || std::fs::read_dir(&tmp).unwrap().any(|e| {
                    let e = e.unwrap();
                    e.file_name().to_string_lossy().ends_with(".frame") && e.metadata().is_ok_and(|m| m.len() > 16)
                });
                d.wait(|d| { d.frame(); screens() });
                for _ in 0..4 {
                    std::thread::sleep(Duration::from_millis(50));
                    d.frame();
                }
                let there = tmp.join(format!("gb/Tobu Tobu Girl (World).{comes}"));
                if !comes.is_empty() {
                    std::fs::write(&there, b"PATCHEOF").unwrap();
                }
                d.send("a");
                d.wait(|d| started(d));
                let from = std::fs::read_to_string(tmp.join("run-game.from")).unwrap();
                let log = d.log();
                if comes.is_empty() {
                    assert_eq!(from, "goes-on\n", "{name}: {log}");
                } else {
                    assert_eq!(from, "new:\n", "{name}: {log}");
                    assert!(log.contains(&format!("the usual way ({why})")), "{name}: {log}");
                    assert_eq!(std::fs::read(&there).unwrap(), b"PATCHEOF");
                }
            }
        }
    }

    /// One sitting with the real player. The TV plays a new game, then a patch lies beside it: A starts it the usual way,
    /// under the patch's names. Somebody else's save arrives while it is played. Quit is refused and says why, an old answer
    /// that turns up meanwhile ends nothing, and Keep playing plays on. The player keeps a slot of their own, quits without
    /// saving and starts again: from the save that lies there, with their own still beside it, and that quit is a plain one.
    #[test]
    fn one_sitting_from_the_tv_past_a_foreign_save_to_the_next_start() {
        const GAME: &str = "Tobu Tobu Girl (World)";
        let (runtime, compositor, _) = player_display();
        let r = runtime.path();
        for (source, output) in [("scripts/crash-sweep/stub-core.c", "gambatte_libretro.so"), ("tests/fixtures/audio_sink.c", "libpulse-simple.so.0")] {
            let out = Command::new("cc").args(["-shared", "-fPIC", "-O1", "-DFPS=60", "-DRATE=48000", "-o"]).arg(r.join(output)).arg(format!("{ROOT}/{source}")).arg("-lm").output().unwrap();
            assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        }
        let mut d = Driver::start("one-sitting", true, |tmp, cmd| {
            std::fs::write(tmp.join("data/settings.json"), r#"{"onboarded":true,"seen_version":"9.9.9","theme":"cabinet","motion":"off","art":"off"}"#).unwrap();
            std::fs::write(tmp.join("data/curator.json"), r#"{"lens":false}"#).unwrap();
            std::fs::remove_file(tmp.join("segacd/Pocket CD Demo (USA).cue")).unwrap();
            cmd.env("POCKETUI_TEST_REAL_CORE", "1").env("POCKET_CORE_TEST", "1").env("TMPDIR", tmp).env("POCKETUI_HOST_BIN", env!("CARGO_BIN_EXE_pocket-core"))
                .env("POCKETUI_CORES", r).env("POCKETUI_STATES", tmp.join("states")).env("POCKETUI_SHOWCASE", "1").env("POCKETUI_NAV_PROBE", tmp.join("nav.txt"))
                .env("POCKETUI_TRACE", tmp.join("trace.txt")).env("WAYLAND_DISPLAY", &compositor.path).env("XDG_RUNTIME_DIR", r)
                .env("LIBGL_ALWAYS_SOFTWARE", "1").env("vblank_mode", "0").env("LD_LIBRARY_PATH", r)
                .env("POCKET_CORE_AUDIO", "pulse").env("POCKET_TEST_AUDIO_OUT", tmp.join("audio.out"));
        });
        let tmp = d.card.tmp.clone();
        let patch = tmp.join("gb").join(format!("{GAME}.ips"));
        let theirs = pocket_ui::softpatch::stem_with_key(GAME, &{
            std::fs::write(tmp.join("same.ips"), b"PATCHEOF").unwrap();
            std::fs::create_dir(tmp.join("key")).unwrap();
            let same = tmp.join("key").join(patch.file_name().unwrap());
            std::fs::rename(tmp.join("same.ips"), &same).unwrap();
            pocket_ui::softpatch::patch_key(&[same]).unwrap()
        });
        let save = tmp.join("gb").join(format!("{theirs}.srm"));
        let slot = tmp.join("states/gb").join(format!("{theirs}.pstate"));
        let plays = |d: &mut Driver| {
            let from = presented_frames(&d.card.tmp.join("trace.txt")).len();
            d.wait(|d| status_of(d).contains("game=playing") && presented_frames(&d.card.tmp.join("trace.txt")).len() > from + 90);
        };
        // The pause menu's row that says `label`, chosen.
        let choose = |d: &mut Driver, label: &str| {
            for _ in 0..12 {
                let r = record_until(d, |q| q.at == "pause:Main" && q.placed.iter().any(|(_, s)| s == "‹nav:focus›")).expect("the pause menu");
                if r.selected().iter().any(|s| s == label) {
                    return d.send("a");
                }
                d.send("down");
            }
            panic!("no {label}: {}", d.frame());
        };

        d.sees("Game Boy");
        d.wait(|d| { d.frame(); std::fs::read_dir(&tmp).unwrap().any(|e| { let e = e.unwrap(); e.file_name().to_string_lossy().ends_with(".frame") && e.metadata().is_ok_and(|m| m.len() > 16) }) });
        for _ in 0..4 {
            std::thread::sleep(Duration::from_millis(50));
            d.frame();
        }
        std::fs::write(&patch, b"PATCHEOF").unwrap();
        d.send("a");
        plays(&mut d);
        assert!(d.log().contains("the usual way (there is a patch for it)"), "{}", d.log());

        let foreign = vec![0x5a; 8192];
        std::fs::write(&save, &foreign).unwrap();
        d.send("home");
        d.sees("Continue");
        d.wait(|d| d.log().contains("play paused"));
        choose(&mut d, "Save & quit");
        d.sees("Couldn't save. Quit anyway?");
        // An answer to an order that nobody gave now.
        let game: i32 = status_of(&d).split_whitespace().find_map(|w| w.strip_prefix("game.pid=")?.parse().ok()).unwrap_or(1);
        std::fs::write(tmp.join("pocket-core.exit"), format!("{game} saved - ended 1\n")).unwrap();
        d.send("down");
        d.sees("Another save took");
        d.send("up");
        d.sees("Return to the game");
        assert!(status_of(&d).contains("game=paused"), "{}", d.log());
        d.send("a");
        plays(&mut d);
        assert_eq!(std::fs::read(&save).unwrap(), foreign, "it stays");

        d.send("home");
        d.sees("Continue");
        choose(&mut d, "Save");
        d.wait(|_| pocket_ui::state_file::exists(&slot));
        let kept = pocket_ui::state_file::read(&slot).unwrap();
        assert!(kept.starts_with(b"STUBSTATE"));
        d.wait(|d| { let page = d.frame(); if !page.contains("Continue") && status_of(d).contains("game=playing") { d.send("home") } page.contains("Continue") });
        choose(&mut d, "Save & quit");
        d.sees("Couldn't save. Quit anyway?");
        d.send("down\na");
        // Not `quitting`: the game writes its save once more on its way out.
        d.wait(|d| status_of(d).contains("game=none"));
        let beside = PathBuf::from(format!("{}.conflict", save.display()));
        let ours = std::fs::read(&beside).expect("this session's save");
        assert_eq!((std::fs::read(&save).unwrap() == foreign, ours.len(), ours != foreign), (true, 8192, true));
        let auto = pocket_ui::slots::auto_path(&tmp.join("states/gb").join(&theirs));

        // The shelf says it once more, over the game's page.
        d.sees("Another save arrived while you played.");
        d.send("b");
        d.sees("Tobu Tobu Girl");
        d.wait(|d| { let on = status_of(d).contains("game=playing"); if !on { d.send("a"); std::thread::sleep(Duration::from_millis(500)); } on });
        plays(&mut d);
        d.wait(|d| d.log().contains("not resumed: the battery save is newer"));
        let _ = std::fs::remove_file(&auto);
        d.send("home");
        d.sees("Continue");
        choose(&mut d, "Save & quit");
        test_clock::wait_for(|| pocket_ui::state_file::exists(&auto), Duration::from_secs(30), "the plain quit's moment");
        d.wait(|d| d.log().matches("game exited after").count() == 2);
        let now = std::fs::read(&save).unwrap();
        assert!(now != foreign && now.iter().filter(|b| **b == 0x5a).count() > 8000, "it went on from the save that lay there");
        assert_eq!(std::fs::read(&beside).unwrap(), ours);
        assert_eq!(pocket_ui::state_file::read(&slot).unwrap(), kept);
        assert!(["srm", "rtc"].iter().all(|e| !tmp.join("gb").join(format!("{GAME}.{e}")).exists()), "nothing under the original's names");
    }

    /// Just Play's one button too: the console's first game starts at once.
    #[test]
    fn just_play_starts_a_consoles_first_game_without_a_card() {
        let mut d = Driver::start("first-start-just-play", true, |tmp, cmd| {
            cmd.env("POCKETUI_TEST_PREPARE_MS", "500");
            let cfg = std::fs::read_to_string(tmp.join("es_systems.cfg")).unwrap();
            let only_gb = cfg.lines().filter(|line| !line.contains("<name>segacd</name>")).collect::<Vec<_>>().join("\n");
            std::fs::write(tmp.join("es_systems.cfg"), only_gb).unwrap();
            let host = tmp.join("pocket-core-stand-in");
            std::fs::write(&host, "").unwrap();
            cmd.env("POCKETUI_HOST_BIN", host).env("POCKETUI_STATES", tmp.join("states"));
        });
        d.sees("Game Boy");
        d.wait(|d| d.log().contains("curator: 1 games"));
        d.send("up");
        d.sees("Just Play");
        d.send("a");
        d.wait(|d| d.card.tmp.join("run-game.started").exists());
        let log = d.log();
        assert!(!log.contains("controls card"), "no controls card before the game: {log}");
    }

    /// Each launch origin at half progress, compared with the same view at rest.
    #[test]
    fn romm_progress_and_cancel_cover_every_launch_view() {
        let mut bad = Vec::new();
        for view in ["Search", "Card", "Series", "Switcher", "Home"] {
            let card = Card::new("romm-progress");
            let tmp = &card.tmp;
            let data = tmp.join("data");
            let romm = data.join("romm");
            std::fs::create_dir_all(&romm).unwrap();
            std::fs::write(data.join("settings.json"), r#"{"onboarded":true,"motion":"off","art_off":true}"#).unwrap();
            std::fs::write(romm.join("account.json"), r#"{"server":"http://romm.test:8080","user":"sam"}"#).unwrap();
            std::fs::write(romm.join("token"), "example_token_0123456789abcdef").unwrap();
            std::fs::write(romm.join("catalog.json"),
                r#"{"server":"http://romm.test:8080","fetched":1,"games":[{"id":7,"system":"gb","file":"Homebrew Racer.gb","name":"Homebrew Racer","size":8000000}]}"#).unwrap();
            for n in 1..=4 {
                std::fs::write(tmp.join(format!("gb/Made-up Quest {n}.gb")), "x").unwrap();
            }
            // Leave a real half-written part until the transport receives Stop.
            executable(&tmp.join("curl"), r#"#!/bin/sh
cat >/dev/null
while [ "$#" -gt 1 ]; do
    if [ "$1" = -o ]; then truncate -s 4000000 "$2"; exec sleep 10; fi
    shift
done
exit 7
"#);
            let mut cmd = Command::new(env!("CARGO_BIN_EXE_pocket-ui"));
            if let Some(stub) = &card.stub { cmd.env("WAYLAND_DISPLAY", &stub.path); }
            let png = tmp.join("frame.png");
            let output = cmd.args(["--snapshot", &format!("bench-launch-romm:{}", view.to_lowercase())])
                .arg(&png).env("POCKETUI_MOCK", "1").env("POCKETUI_DATA", &data)
                .env("POCKETUI_SNAPSHOT_SIZE", "1280x720").env("POCKETUI_LANG", "en")
                .env("POCKETUI_VISIBLE_TEXT", tmp.join("words"))
                .env("POCKETUI_ES_SYSTEMS", tmp.join("es_systems.cfg"))
                .env("PATH", format!("{}:{}", tmp.display(), std::env::var("PATH").unwrap()))
                .output().unwrap();
            let log = String::from_utf8_lossy(&output.stdout);
            assert!(output.status.success() && png.exists(), "{view}: {log} {}", String::from_utf8_lossy(&output.stderr));
            let before = pocket_ui::image::load_png(&tmp.join("frame.png.before")).unwrap();
            let after = pocket_ui::image::load_png(&png).unwrap();
            // Count horizontal scanlines with both the bright filled half and the dark unfilled half.
            let bar = |px: &[u32]| px.chunks_exact(1280).skip(450).filter(|row| {
                row[500..630].iter().all(|p| p & 0xff > 140) && row[650..780].iter().all(|p| p & 0xffffff == 0x3a3a3a)
            }).count();
            let words = std::fs::read_to_string(tmp.join("words")).unwrap();
            let result = log.lines().find(|l| l.starts_with("romm-stop ")).unwrap();
            let (off, on) = (bar(&before.px), bar(&after.px));
            println!("{result} bar rows {off} -> {on}");
            if on < off + 8 || !words.contains("Getting the game from RomM, once") || !words.contains("MB") || !words.contains("50%") || !words.contains("Stop")
                || !result.contains(&format!("{view} -> {view} stopped=true pending=false running=false notice=false")) {
                bad.push(format!("{view}: {result}, bar rows {off} -> {on}, text: {words}"));
            }
            assert!(!tmp.join("gb/Homebrew Racer.gb").exists());
        }
        assert!(bad.is_empty(), "{}", bad.join("\n"));
    }

    /// A RomM game on the shelf (paired, its list read) whose file isn't on the card: `curl` is a stand-in that serves it, or
    /// that finds no server (`reachable`).
    fn romm_card(name: &str, reachable: bool) -> Driver {
        Driver::start(name, true, move |tmp, cmd| {
            std::fs::write(tmp.join("data/curator.json"), r#"{"lens":false}"#).unwrap();
            let romm = tmp.join("data/romm");
            std::fs::create_dir_all(&romm).unwrap();
            std::fs::write(romm.join("account.json"), r#"{"server":"http://romm.test:8080","user":"sam"}"#).unwrap();
            std::fs::write(romm.join("token"), "example_token_0123456789abcdef").unwrap();
            std::fs::write(
                romm.join("catalog.json"),
                r#"{"server":"http://romm.test:8080","fetched":1,"games":[{"id":7,"system":"gb","file":"Homebrew Racer.gb","name":"Homebrew Racer","size":9}]}"#,
            )
            .unwrap();
            let bin = tmp.join("bin");
            std::fs::create_dir_all(&bin).unwrap();
            // The download: the file to -o and the status curl's -w prints; the requests (with the token) come on stdin, kept
            // one after another.
            let body = if reachable {
                "#!/bin/sh\nout=; prev=\nfor a in \"$@\"; do [ \"$prev\" = -o ] && out=$a; prev=$a; done\ncat >> \"$0.request\"\nif [ -n \"$out\" ]; then printf 'RACER-ROM' >> \"$out\"; printf 200; exit 0; fi\nprintf '{}\\n404'\n"
            } else {
                "#!/bin/sh\ncat > /dev/null\nexit 7\n"
            };
            executable(&bin.join("curl"), body);
            let host = tmp.join("pocket-core-stand-in");
            std::fs::write(&host, "").unwrap();
            cmd.env("PATH", format!("{}:{}", bin.display(), std::env::var("PATH").unwrap_or_default()))
                .env("POCKETUI_HOST_BIN", host)
                .env("POCKETUI_STATES", tmp.join("states"));
        })
    }

    /// Every reader of `startup::Later` hangs for good (a card that stopped answering): every look still paints Home, a
    /// game's row with its case, moves in it, the open card, the quick settings and the Settings list, and pocket-ui ends when
    /// it is asked to. A value that was not read stays out; nothing waits for it.
    #[test]
    fn late_reads_that_never_end_hold_no_frame() {
        use pocket_ui::achievements::{account::Account, snapshot::Summary};
        for look in ["shelf", "cabinet", "split", "easy"] {
            let mut d = Driver::start(&format!("late-stuck-{look}"), true, |tmp, cmd| {
                let data = tmp.join("data");
                std::fs::write(data.join("settings.json"), format!(r#"{{"onboarded":true,"seen_version":"9.9.9","theme":"{look}","motion":"off","art":"off"}}"#)).unwrap();
                std::fs::write(data.join("curator.json"), r#"{"lens":false}"#).unwrap();
                std::fs::write(data.join("web.json"), r#"{"enabled":true}"#).unwrap();
                std::fs::create_dir_all(data.join("romm")).unwrap();
                std::fs::write(data.join("romm/account.json"), r#"{"server":"http://romm.test:8080","user":"sam","saves":true}"#).unwrap();
                std::fs::write(data.join("romm/token"), "example_token_0123456789abcdef").unwrap();
                std::fs::write(
                    data.join("romm/catalog.json"),
                    r#"{"server":"http://romm.test:8080","fetched":1,"games":[{"id":7,"system":"gb","file":"Tobu Tobu Girl (World).gb","name":"Tobu Tobu Girl","size":9}]}"#,
                )
                .unwrap();
                Account { username: "sam".into(), token: "sample".into(), ..Account::default() }.save(&data).unwrap();
                Summary { game_id: 9, title: "Tobu Tobu Girl".into(), hash: String::new(), total: 40, unlocked: 12, updated: 1 }
                    .save_for(&data, Some("sam"), "gb", &tmp.join("gb/Tobu Tobu Girl (World).gb"));
                cmd.env("POCKETUI_TEST_LATER", "stuck");
            });
            let easy = look == "easy";
            d.sees(if easy { "Tobu Tobu Girl" } else { "Game Boy" });
            // The Cabinet has the games on its shelves: A would start one, and a start may wait.
            let rows = matches!(look, "shelf" | "split");
            if !easy {
                if rows {
                    d.send("a");
                }
                let row = d.sees("Tobu Tobu Girl");
                assert!(!row.contains("12/40"), "{look}: the badge was never read: {row}");
            }
            // Each frame is waited for: it comes, and the process still lives.
            for keys in ["down", "up", "right", "left"] {
                d.send(keys);
                d.frame();
            }
            if !easy {
                if rows {
                    // Round again to the game, whatever the moves left in front.
                    d.send("b");
                    d.sees("Game Boy");
                    d.send("a");
                }
                d.sees("Tobu Tobu Girl");
                d.send("x");
                d.sees("Game details");
                d.send("b");
                d.wait_frame(|f| !f.contains("Game details"));
            }
            d.send("home");
            let panel = d.sees("Brightness");
            assert!(!panel.contains("RomM games"), "{look}: RomM was never read: {panel}");
            d.send("b");
            d.wait_frame(|f| !f.contains("Brightness"));
            d.send("start");
            d.sees("Layout");
            d.send("l1");
            let list = d.sees("Web companion");
            // The row's own value follows its name: only the arrow into its page.
            let after = list.lines().skip_while(|l| *l != "Web companion").nth(1).unwrap_or_default();
            assert!(!["On", "Off"].contains(&after), "{look}: a value nobody read: {list}");
            d.send("quit");
            let until = Instant::now() + test_clock::timeout(Duration::from_secs(30));
            let ended = loop {
                if let Some(status) = d.child.try_wait().unwrap() {
                    break status;
                }
                assert!(Instant::now() < until, "{look}: asked to end, it still runs: {}", d.log());
                std::thread::sleep(Duration::from_millis(5));
            };
            assert!(ended.success() && !d.log().contains("panicked"), "{look}: {ended}: {}", d.log());
        }
    }

    /// Paired with another Pocket, RomM save sync on, and `broken` can't be read after the start: which saves are RomM's is
    /// not known, so none goes out, neither by this Pocket's own sync nor when the other one asks. Once it is repaired,
    /// without a restart, RomM's game stays here and the other game goes over. "refresh": the list is read from the server
    /// while the entry is damaged, and pocket-ui starts once more, before the repair. "gone": the same with the whole entry
    /// missing from a list that is fine otherwise, which nothing warns about; RomM can't be reached at the repair.
    /// "built-in": there is no system list at all, but RomM has no games either: nothing to wait for, every save goes.
    fn pocket_sync_waits_for_romms_games(broken: &str) {
        use pocket_ui::pocket_sync::net::{self, Me, Peer, Peers, Service, Store, SyncError};
        use pocket_ui::pocket_sync::Layout;
        use std::net::TcpListener;
        use std::sync::atomic::{AtomicBool, Ordering};
        use std::sync::Arc;
        let other = tempfile::tempdir().unwrap();
        let roms_of = |root: &Path| {
            for (rel, bytes) in [("roms/gba/Golden Sun.gba", "gs rom"), ("roms/gb/Tetris.gb", "tetris rom")] {
                std::fs::create_dir_all(root.join(rel).parent().unwrap()).unwrap();
                std::fs::write(root.join(rel), bytes).unwrap();
            }
        };
        roms_of(other.path());
        let dir_b = other.path().join("pocket-sync");
        let me_b = Me::load_or_new(&dir_b, Some("B")).unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port_b = listener.local_addr().unwrap().port();
        let port_a = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        let peer = |me: &Me, port: u16| Peer { id: me.id.clone(), name: me.name.clone(), addr: format!("127.0.0.1:{port}"), key: [7; 32], proto: 2 };
        let env = move |tmp: &Path, cmd: &mut Command| {
            cmd.env("PATH", format!("{}:{}", tmp.join("bin").display(), std::env::var("PATH").unwrap_or_default()))
                .env("POCKETUI_TEST_LATER", format!("until:{}", tmp.join("go").display()))
                .env("POCKETUI_BUILT_IN_ROMS", tmp.join("roms"))
                .env("POCKETUI_POCKET_SYNC_LIVE", "1")
                .env("POCKETUI_POCKET_SYNC_PORT", port_a.to_string())
                .env("POCKETUI_POCKET_SYNC_ROMS", tmp.join("roms"));
        };
        let online = matches!(broken, "refresh" | "gone");
        let mut me_a = None;
        let mut repair = None;
        let mut d = Driver::start(&format!("pocket-sync-{}", broken.replace(' ', "-")), true, |tmp, cmd| {
            roms_of(tmp);
            std::fs::write(tmp.join("roms/gba/Golden Sun.srm"), "RomM's").unwrap();
            std::fs::write(tmp.join("roms/gb/Tetris.srm"), "tetris").unwrap();
            let system = |id: &str| format!("<system><name>{id}</name><fullname>{id}</fullname><path>{}</path><extension>.{id}</extension><command>true</command></system>", tmp.join("roms").join(id).display());
            let systems = format!("<systemList>{}{}</systemList>", system("gb"), system("gba"));
            std::fs::write(tmp.join("es_systems.cfg"), &systems).unwrap();
            let romm = tmp.join("data/romm");
            std::fs::create_dir_all(&romm).unwrap();
            std::fs::write(romm.join("account.json"), r#"{"server":"http://romm.test:8080","user":"sam","saves":true}"#).unwrap();
            std::fs::write(romm.join("token"), "example_token_0123456789abcdef").unwrap();
            let games = match broken {
                "built-in" => "",
                // With a Game Boy game the server has deleted since.
                "gone" => r#"{"id":7,"system":"gba","file":"Golden Sun.gba","name":"Golden Sun","size":6},{"id":9,"system":"gb","file":"Deleted.gb","name":"Deleted","size":6}"#,
                _ => r#"{"id":7,"system":"gba","file":"Golden Sun.gba","name":"Golden Sun","size":6}"#,
            };
            let catalog = format!(r#"{{"server":"http://romm.test:8080","fetched":1,"games":[{games}]}}"#);
            std::fs::write(romm.join("catalog.json"), &catalog).unwrap();
            let (file, good) = match broken {
                "catalog" => (romm.join("catalog.json"), catalog),
                _ => (tmp.join("es_systems.cfg"), systems),
            };
            std::fs::remove_file(&file).unwrap();
            match broken {
                "catalog" => std::fs::write(&file, &good[..90]).unwrap(),
                "systems" => std::fs::create_dir(&file).unwrap(),
                "nameless entry" => std::fs::write(&file, good.replace("<name>gba</name>", "")).unwrap(),
                "refresh" => std::fs::write(&file, good.replace(&format!("<path>{}</path>", tmp.join("roms/gba").display()), "")).unwrap(),
                "gone" => {
                    std::fs::write(&file, good.replace(&system("gba"), "")).unwrap();
                    assert!(pocket_ui::library::all_systems_status(&file).is_ok_and(|(s, status)| status.is_clean() && s.len() == 1), "nothing to warn about");
                }
                "built-in" => {}
                _ => unreachable!(),
            }
            assert!(std::fs::read_to_string(&file).map_or(true, |t| t != good), "{broken}: it is broken");
            repair = Some((file, good));
            let sync = tmp.join("data/pocket-sync");
            let me = Me::load_or_new(&sync, Some("A")).unwrap();
            std::fs::write(sync.join("prefs.json"), r#"{"enabled":true}"#).unwrap();
            Peers(vec![peer(&me_b, port_b)]).save(&sync).unwrap();
            me_a = Some(me);
            // Its readers run as at a real start, nothing holds them.
            for f in ["go/achievements", "go/bluetooth", "go/romm", "go/sync", "go/tailscale", "go/web", "go/owned"] {
                std::fs::create_dir_all(tmp.join("go")).unwrap();
                std::fs::write(tmp.join(f), "").unwrap();
            }
            std::fs::create_dir_all(tmp.join("bin")).unwrap();
            // The server: not there, or with one Game Boy and one Game Boy Advance game, and one of a console no Pocket plays.
            let server = "#!/bin/sh\nq=$(cat)\ncase $q in\n\
                */api/platforms*) printf '%s\\n200' '[{\"id\":1,\"slug\":\"gb\",\"fs_slug\":\"gb\",\"name\":\"Game Boy\",\"rom_count\":1},{\"id\":2,\"slug\":\"gba\",\"fs_slug\":\"gba\",\"name\":\"Game Boy Advance\",\"rom_count\":1},{\"id\":3,\"slug\":\"ps5\",\"fs_slug\":\"ps5\",\"name\":\"PlayStation 5\",\"rom_count\":1}]' ;;\n\
                *platform_ids=1\\&*) printf '%s\\n200' '{\"items\":[{\"id\":8,\"fs_name\":\"Homebrew Racer.gb\",\"name\":\"Homebrew Racer\",\"fs_size_bytes\":9}],\"total\":1}' ;;\n\
                *platform_ids=2\\&*) printf '%s\\n200' '{\"items\":[{\"id\":7,\"fs_name\":\"Golden Sun.gba\",\"name\":\"Golden Sun\",\"fs_size_bytes\":6}],\"total\":1}' ;;\n\
                *) printf '{}\\n404' ;;\nesac\n";
            executable(&tmp.join("bin/curl"), if online { server } else { "#!/bin/sh\nexit 7\n" });
            env(tmp, cmd);
        });
        let a = peer(&me_a.unwrap(), port_a);
        Peers(vec![a.clone()]).save(&dir_b).unwrap();
        let store = Arc::new(Store::new(dir_b, Layout::beside(other.path().join("roms")), me_b));
        store.set_owned_if_newest(store.await_owned(), Default::default());
        let stop = Arc::new(AtomicBool::new(false));
        let (svc, off) = (Arc::new(Service::new(store.clone(), Box::new(|| false), port_b)), stop.clone());
        let serving = std::thread::spawn(move || net::serve(listener, svc, off));
        let (golden, tetris) = (other.path().join("roms/gba/Golden Sun.srm"), other.path().join("roms/gb/Tetris.srm"));
        if broken == "built-in" {
            d.wait(|d| {
                d.frame();
                std::fs::read(&tetris).is_ok_and(|b| b == b"tetris") && std::fs::read(&golden).is_ok_and(|b| b == b"RomM's")
            });
            assert!(!d.log().contains("which saves are RomM's is not known"), "{}", d.log());
            stop.store(true, Ordering::Relaxed);
            serving.join().unwrap();
            return;
        }
        // B asks and asks, from before A's service is up; A says why it waits.
        let refuses = |d: &mut Driver| {
            let mut refused = 0;
            d.wait(|d| {
                // A Pocket in the hand has loop turns all the time; the service starts in one.
                d.frame();
                match net::sync_with(&store, &a, &|| false) {
                    Err(SyncError::Busy) => refused += 1,
                    Err(SyncError::Unreachable) => assert_eq!(refused, 0, "{broken}: A stays there"),
                    r => panic!("{broken}: B got an answer: {r:?}: {}", d.log()),
                }
                assert!(!golden.exists() && !tetris.exists(), "{broken}: a save came: {}", d.log());
                std::thread::sleep(Duration::from_millis(50));
                refused >= 5 && d.log().contains("which saves are RomM's is not known")
            });
        };
        refuses(&mut d);
        if online {
            let waits = d.log().matches("which saves are RomM's is not known").count();
            if broken == "refresh" {
                // The note about the damaged entry stands in front and would take the A.
                d.sees("Some systems couldn't be read.");
                d.send("b");
                d.wait_frame(|t| !t.contains("Some systems couldn't be read."));
            }
            d.send("page romm");
            d.sees("Refresh the games");
            d.send("down\na");
            d.wait(|d| {
                assert!(!d.log().contains("romm: list not read"), "{}", d.log());
                d.log().contains("romm: list read") && (d.log().matches("which saves are RomM's is not known").count() > waits || golden.exists())
            });
            refuses(&mut d);
            let kept = std::fs::read_to_string(d.card.tmp.join("data/romm/catalog.json")).unwrap();
            assert!(kept.contains("Golden Sun.gba") && kept.contains("Homebrew Racer.gb"), "the old game stays, the new one came: {kept}");
            assert!(!kept.contains("Deleted.gb"), "a system that is there follows the server: {kept}");
            d.restart(env);
            refuses(&mut d);
            if broken == "gone" {
                assert!(!d.log().contains("couldn't be read"), "{}", d.log());
                // The repair alone does it, from the list on the card.
                let off = d.card.tmp.join("curl-off");
                executable(&off, "#!/bin/sh\nexit 7\n");
                std::fs::rename(&off, d.card.tmp.join("bin/curl")).unwrap();
            }
        }
        let (file, good) = repair.unwrap();
        if file.is_dir() {
            std::fs::remove_dir(&file).unwrap();
        }
        // In one step, as pocket-ui itself writes it.
        let new = d.card.tmp.join("repaired");
        std::fs::write(&new, good).unwrap();
        std::fs::rename(&new, &file).unwrap();
        // A's own sync, which waited all along, brings the free game by itself.
        d.wait(|d| {
            d.frame();
            std::fs::read(&tetris).is_ok_and(|b| b == b"tetris")
        });
        assert!(!golden.exists(), "{broken}: {}", d.log());
        let mut last = Err(SyncError::Busy);
        d.wait(|_| {
            last = net::sync_with(&store, &a, &|| false);
            last != Err(SyncError::Busy)
        });
        let r = last.unwrap();
        assert!(r.fetched.is_empty() && r.failed.is_empty() && !golden.exists(), "{broken}: RomM's game stays: {r:?}");
        assert_eq!(std::fs::read(d.card.tmp.join("roms/gba/Golden Sun.srm")).unwrap(), b"RomM's");
        stop.store(true, Ordering::Relaxed);
        serving.join().unwrap();
    }

    #[test]
    fn pocket_sync_waits_while_romms_list_cant_be_read() {
        pocket_sync_waits_for_romms_games("catalog");
    }

    #[test]
    fn pocket_sync_waits_while_the_system_folders_cant_be_read() {
        pocket_sync_waits_for_romms_games("systems");
    }

    #[test]
    fn pocket_sync_waits_while_a_system_entry_has_lost_its_name() {
        pocket_sync_waits_for_romms_games("nameless entry");
    }

    #[test]
    fn pocket_sync_waits_on_after_romms_list_was_read_with_a_damaged_system_and_after_a_restart() {
        pocket_sync_waits_for_romms_games("refresh");
    }

    #[test]
    fn pocket_sync_waits_on_after_romms_list_was_read_without_a_system_it_had_and_after_a_restart() {
        pocket_sync_waits_for_romms_games("gone");
    }

    #[test]
    fn pocket_sync_opens_with_the_built_in_systems_when_romm_has_no_games() {
        pocket_sync_waits_for_romms_games("built-in");
    }

    /// RomM: a game of the server is on the shelf beside the card's; A downloads it once (into its system's folder, the
    /// token never on curl's command line) and starts it.
    #[test]
    fn a_romm_game_downloads_at_its_first_start_and_plays() {
        let mut d = romm_card("romm-start", true);
        d.sees("Game Boy");
        d.send("a");
        d.sees("Homebrew Racer");
        d.send("a");
        d.wait(|d| d.card.tmp.join("run-game.started").exists());
        assert_eq!(std::fs::read(d.card.tmp.join("gb/Homebrew Racer.gb")).unwrap(), b"RACER-ROM", "the game is on the card");
        assert!(!d.card.tmp.join("gb/.pocket-ui-romm").exists(), "nothing left of the download");
        let request = std::fs::read_to_string(d.card.tmp.join("bin/curl.request")).unwrap();
        assert!(request.contains("/api/roms/7/content/Homebrew%20Racer.gb") && request.contains("Authorization: Bearer example_token"), "{request}");
        // The system's first download asks RomM for its BIOS files too; a server that has none still lets the game start.
        assert!(request.contains("/api/firmware"), "{request}");
        let log = d.log();
        assert!(log.contains("romm: downloading Homebrew Racer.gb") && log.contains("romm: Homebrew Racer.gb downloaded"), "{log}");
        assert!(!log.contains("example_token"), "the token is never in the log");
    }

    /// A real local HTTP server that hard-cuts the TCP connection mid-body on the first download of a RomM game and
    /// serves the remainder cleanly on the next try (HTTP Range resume). Proves the running UI never freezes during or
    /// after the drop, leaves existing card files untouched and no corrupt final ROM behind, and completes cleanly once
    /// the server responds again.
    #[test]
    fn mid_download_network_drop_keeps_shelf_responsive_and_recovers_on_retry() {
        use std::io::{BufRead, BufReader};
        use std::net::{Shutdown, TcpListener, TcpStream};
        use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
        use std::sync::Arc;

        const TOTAL: usize = 32_768;
        const CUT: usize = 12_288;
        let payload: Vec<u8> = (0..TOTAL).map(|i| ((i * 73 + 19) & 0xff) as u8).collect();
        let existing_rom = b"TOBU-ORIGINAL-CARTRIDGE-DATA";
        let existing_save = b"EXISTING-SAVE-DATA";

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        listener.set_nonblocking(true).unwrap();

        let stop = Arc::new(AtomicBool::new(false));
        let mid_body_reached = Arc::new(AtomicBool::new(false));
        let cut_now = Arc::new(AtomicBool::new(false));
        let rom_attempts = Arc::new(AtomicUsize::new(0));
        let resumed_from = Arc::new(AtomicUsize::new(0));

        struct HttpGuard {
            addr: std::net::SocketAddr,
            stop: Arc<AtomicBool>,
            cut_now: Arc<AtomicBool>,
            join: Option<std::thread::JoinHandle<()>>,
        }
        impl Drop for HttpGuard {
            fn drop(&mut self) {
                self.stop.store(true, Ordering::SeqCst);
                self.cut_now.store(true, Ordering::SeqCst);
                let _ = TcpStream::connect(self.addr);
                if let Some(j) = self.join.take() {
                    let _ = j.join();
                }
            }
        }

        let server_payload = payload.clone();
        let (s_stop, s_mid, s_cut, s_att, s_res) = (
            stop.clone(),
            mid_body_reached.clone(),
            cut_now.clone(),
            rom_attempts.clone(),
            resumed_from.clone(),
        );
        let join = std::thread::spawn(move || {
            let deadline = Instant::now() + test_clock::timeout(Duration::from_secs(60));
            while !s_stop.load(Ordering::SeqCst) && Instant::now() < deadline {
                match listener.accept() {
                    Ok((mut stream, _)) => {
                        let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
                        let _ = stream.set_write_timeout(Some(Duration::from_secs(5)));
                        let mut reader = BufReader::new(stream.try_clone().unwrap());
                        let mut request_line = String::new();
                        if reader.read_line(&mut request_line).unwrap_or(0) == 0 {
                            continue;
                        }
                        let mut range_start: Option<usize> = None;
                        let mut auth_ok = false;
                        let mut header = String::new();
                        while reader.read_line(&mut header).is_ok_and(|n| n > 0) {
                            if header == "\r\n" || header == "\n" {
                                break;
                            }
                            let lower = header.to_ascii_lowercase();
                            if let Some(rest) = lower.strip_prefix("range: bytes=") {
                                if let Some((start, _)) = rest.trim().split_once('-') {
                                    range_start = start.parse().ok();
                                }
                            } else if header.trim() == "Authorization: Bearer example_token_0123456789abcdef" {
                                auth_ok = true;
                            }
                            header.clear();
                        }
                        let path = request_line.split_whitespace().nth(1).unwrap_or("");
                        if path.starts_with("/api/roms/7/content/") && auth_ok {
                            let attempt = s_att.fetch_add(1, Ordering::SeqCst) + 1;
                            if attempt == 1 {
                                let head = format!(
                                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nAccept-Ranges: bytes\r\nConnection: close\r\n\r\n",
                                    server_payload.len()
                                );
                                let _ = stream.write_all(head.as_bytes());
                                let _ = stream.write_all(&server_payload[..CUT]);
                                let _ = stream.flush();
                                s_mid.store(true, Ordering::SeqCst);
                                let wait_until = Instant::now() + test_clock::timeout(Duration::from_secs(15));
                                while !s_cut.load(Ordering::SeqCst) && !s_stop.load(Ordering::SeqCst) && Instant::now() < wait_until {
                                    std::thread::sleep(Duration::from_millis(5));
                                }
                                // Hard drop mid-body without sending the remaining bytes.
                                let _ = stream.shutdown(Shutdown::Both);
                            } else if let Some(offset) = range_start.filter(|&o| o < server_payload.len()) {
                                s_res.store(offset, Ordering::SeqCst);
                                let rest = &server_payload[offset..];
                                let head = format!(
                                    "HTTP/1.1 206 Partial Content\r\nContent-Range: bytes {offset}-{}/{}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                                    server_payload.len() - 1,
                                    server_payload.len(),
                                    rest.len()
                                );
                                let _ = stream.write_all(head.as_bytes());
                                let _ = stream.write_all(rest);
                                let _ = stream.flush();
                            } else {
                                let head = format!(
                                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nAccept-Ranges: bytes\r\nConnection: close\r\n\r\n",
                                    server_payload.len()
                                );
                                let _ = stream.write_all(head.as_bytes());
                                let _ = stream.write_all(&server_payload);
                                let _ = stream.flush();
                            }
                        } else if path.starts_with("/api/firmware") {
                            let _ = stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\n[]");
                        } else {
                            let _ = stream.write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}");
                        }
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        std::thread::sleep(Duration::from_millis(5));
                    }
                    Err(_) => break,
                }
            }
        });
        let _guard = HttpGuard { addr, stop: stop.clone(), cut_now: cut_now.clone(), join: Some(join) };

        let server_url = format!("http://{addr}");
        let mut d = Driver::start("mid-download-drop", true, move |tmp, cmd| {
            std::fs::write(tmp.join("gb/Tobu Tobu Girl (World).gb"), existing_rom).unwrap();
            std::fs::create_dir_all(tmp.join("saves/gb")).unwrap();
            std::fs::write(tmp.join("saves/gb/Tobu Tobu Girl (World).srm"), existing_save).unwrap();
            std::fs::write(
                tmp.join("data/settings.json"),
                r#"{"onboarded":true,"seen_version":"9.9.9","motion":"off","art":"off","theme":"split"}"#,
            )
            .unwrap();
            std::fs::write(tmp.join("data/curator.json"), r#"{"lens":false}"#).unwrap();
            let romm = tmp.join("data/romm");
            std::fs::create_dir_all(&romm).unwrap();
            std::fs::write(romm.join("account.json"), format!(r#"{{"server":"{server_url}","user":"sam"}}"#)).unwrap();
            std::fs::write(romm.join("token"), "example_token_0123456789abcdef").unwrap();
            std::fs::write(
                romm.join("catalog.json"),
                format!(
                    r#"{{"server":"{server_url}","fetched":1,"games":[{{"id":7,"system":"gb","file":"Homebrew Racer.gb","name":"Homebrew Racer","size":{TOTAL}}}]}}"#
                ),
            )
            .unwrap();
            let host = tmp.join("pocket-core-stand-in");
            std::fs::write(&host, "").unwrap();
            cmd.env("POCKETUI_HOST_BIN", host)
                .env("POCKETUI_STATES", tmp.join("states"))
                .env("POCKETUI_NAV_PROBE", tmp.join("nav.txt"));
        });

        d.sees("Game Boy");
        d.send("a");
        d.sees("Homebrew Racer");
        d.send("a");

        // Wait until the real HTTP server has delivered the first part of the body and is holding mid-transfer.
        d.wait(|_| mid_body_reached.load(Ordering::SeqCst));
        // The UI thread stays alive and keeps rendering while the download runs on its worker thread.
        let _ = d.frame();

        // Cut the TCP connection hard mid-body.
        cut_now.store(true, Ordering::SeqCst);
        let notice = d.sees("The download stopped");
        assert!(notice.contains("go on from where it stopped"), "calm recovery hint shown: {notice}");

        // Aborted download must leave no broken final ROM and never touch existing card files.
        assert!(!d.card.tmp.join("gb/Homebrew Racer.gb").exists(), "aborted download must not write a partial final ROM");
        assert!(!d.card.tmp.join("run-game.started").exists(), "aborted download must not launch the game");
        assert_eq!(std::fs::read(d.card.tmp.join("gb/Tobu Tobu Girl (World).gb")).unwrap(), existing_rom, "existing ROM untouched");
        assert_eq!(std::fs::read(d.card.tmp.join("saves/gb/Tobu Tobu Girl (World).srm")).unwrap(), existing_save, "existing save untouched");

        // Dismiss the notice and prove the shelf stays responsive: navigate to the neighbour, open its card, and return.
        d.send("b");
        d.wait_frame(|f| !f.contains("The download stopped") && f.contains("Homebrew Racer") && f.contains("Tobu Tobu Girl"));
        d.send("down");
        let on_tobu = record_until(&mut d, |r| r.selected().iter().any(|s| s.contains("Tobu Tobu Girl")));
        assert!(on_tobu.is_some(), "shelf navigation responds after mid-download drop");
        d.send("x");
        d.sees("Game details");
        assert!(status_of(&d).contains("place=card"), "game card opened: {}", status_of(&d));
        d.send("b");
        d.wait_frame(|f| f.contains("Homebrew Racer") && !f.contains("Game details"));
        d.send("up");
        let on_racer = record_until(&mut d, |r| r.selected().iter().any(|s| s.contains("Homebrew Racer")));
        assert!(on_racer.is_some(), "shelf returns focus to the RomM game");

        // Retry now that the server responds cleanly: resumes from the partial bytes and launches the game.
        d.send("a");
        d.wait(|d| d.card.tmp.join("run-game.started").exists());
        assert_eq!(rom_attempts.load(Ordering::SeqCst), 2, "expected exactly two HTTP download attempts");
        assert_eq!(resumed_from.load(Ordering::SeqCst), CUT, "second attempt resumed via HTTP Range from the cut point");
        assert_eq!(std::fs::read(d.card.tmp.join("gb/Homebrew Racer.gb")).unwrap(), payload, "completed download matches full payload");
        assert!(!d.card.tmp.join("gb/.pocket-ui-romm").exists(), "staging folder removed after clean completion");
        assert_eq!(std::fs::read(d.card.tmp.join("gb/Tobu Tobu Girl (World).gb")).unwrap(), existing_rom, "existing ROM stays intact");
        assert_eq!(std::fs::read(d.card.tmp.join("saves/gb/Tobu Tobu Girl (World).srm")).unwrap(), existing_save, "existing save stays intact");
        assert!(!d.log().contains("example_token"), "bearer token never reaches the log");
    }

    /// A card paired with a RomM (when `paired`) whose list has a Game Boy game not on the card, "Tobu Tobu Racer", beside
    /// the card's "Tobu Tobu Girl", with Settings → Games → RomM → Show games: Downloaded. Search remembers "tobu".
    fn romm_downloaded_only(name: &str, paired: bool) -> Driver {
        Driver::start(name, true, move |tmp, cmd| {
            std::fs::write(tmp.join("data/curator.json"), r#"{"lens":false}"#).unwrap();
            std::fs::write(tmp.join("data/search.json"), r#"{"list":["tobu"]}"#).unwrap();
            let romm = tmp.join("data/romm");
            std::fs::create_dir_all(&romm).unwrap();
            if paired {
                std::fs::write(romm.join("account.json"), r#"{"server":"http://romm.test:8080","user":"sam"}"#).unwrap();
                std::fs::write(romm.join("token"), "example_token_0123456789abcdef").unwrap();
            }
            std::fs::write(
                romm.join("catalog.json"),
                r#"{"server":"http://romm.test:8080","fetched":1,"games":[{"id":8,"system":"gb","file":"Tobu Tobu Racer.gb","name":"Tobu Tobu Racer","size":9}]}"#,
            )
            .unwrap();
            std::fs::write(romm.join("shelf.json"), r#"{"games":"downloaded","art":"all"}"#).unwrap();
            let bin = tmp.join("bin");
            std::fs::create_dir_all(&bin).unwrap();
            executable(
                &bin.join("curl"),
                "#!/bin/sh\nout=; prev=\nfor a in \"$@\"; do [ \"$prev\" = -o ] && out=$a; prev=$a; done\ncat > \"$0.request\"\nif [ -n \"$out\" ]; then printf 'RACER-ROM' >> \"$out\"; printf 200; exit 0; fi\nprintf '{}\\n404'\n",
            );
            let host = tmp.join("pocket-core-stand-in");
            std::fs::write(&host, "").unwrap();
            cmd.env("PATH", format!("{}:{}", bin.display(), std::env::var("PATH").unwrap_or_default()))
                .env("POCKETUI_HOST_BIN", host)
                .env("POCKETUI_STATES", tmp.join("states"));
        })
    }

    /// From Home's first system up to the Search row and into the search (its recent searches).
    fn open_search(d: &mut Driver) -> String {
        d.sees("Game Boy");
        for _ in 0..8 {
            d.send("up");
        }
        d.send("a");
        d.sees("Recent searches")
    }

    /// The Game Boy shelf's second game, if it has one (the shelf names the selected game), then back to Home.
    fn game_boy_shelf(d: &mut Driver) -> String {
        d.sees("Game Boy");
        d.send("a");
        d.sees("Tobu Tobu Girl");
        d.send("down");
        std::thread::sleep(Duration::from_millis(400));
        let shelf = d.frame();
        d.send("b");
        d.wait(|d| std::fs::read_to_string(d.card.tmp.join("ui.status")).unwrap_or_default().contains("place=shelf:Home"));
        shelf
    }

    #[test]
    fn b_during_a_romm_search_download_keeps_the_result_selected_and_responsive() {
        let mut d = romm_downloaded_only("romm-search-cancel", true);
        let curl = d.card.tmp.join("bin/curl");
        let normal = std::fs::read(&curl).unwrap();
        executable(&curl, "#!/bin/sh\ncat >/dev/null\nexec sleep 12\n");
        std::fs::write(d.card.tmp.join("data/last-game.json"), serde_json::json!({"path": d.card.tmp.join("gb/Before.gb"), "ended": "ok"}).to_string()).unwrap();
        open_search(&mut d);
        d.send("start\na");
        d.sees("1 game");
        d.send("r2");
        d.sees("2 games");
        d.send("down\na");
        d.sees("Getting the game from RomM, once");
        d.send("b");
        d.wait_frame(|f| f.contains("2 games") && !f.contains("Getting the game from RomM"));
        assert!(!d.card.tmp.join("run-game.started").exists());
        assert!(last_is_the_one_before(&d), "a start taken back never says that the game plays");
        assert!(!d.card.tmp.join("gb/Tobu Tobu Racer.gb").exists());
        // A second A acts on the same search result without having to dismiss a dialog.
        std::fs::write(&curl, normal).unwrap();
        d.send("a");
        d.wait(|d| d.card.tmp.join("run-game.started").exists());
        assert_eq!(std::fs::read(d.card.tmp.join("gb/Tobu Tobu Racer.gb")).unwrap(), b"RACER-ROM");
    }

    /// Show games: Downloaded. Search finds the card's games, and R2 ("All RomM") finds the RomM game that isn't
    /// downloaded too: X opens its card, A downloads and starts it, as on a shelf that shows every RomM game.
    #[test]
    fn romm_search_finds_the_games_not_downloaded_after_r2() {
        let mut d = romm_downloaded_only("romm-search-all", true);
        assert!(!game_boy_shelf(&mut d).contains("Tobu Tobu Racer"), "Downloaded: not on the shelf");
        let page = open_search(&mut d);
        assert!(page.contains("All RomM"), "R2's hint: {page}");
        d.send("start");
        d.send("a");
        let found = d.sees("1 game");
        assert!(found.contains("Tobu Tobu Girl") && !found.contains("Tobu Tobu Racer"), "only the card's games first: {found}");
        d.send("r2");
        let all = d.sees("2 games");
        assert!(all.contains("Tobu Tobu Racer") && all.contains("Search all RomM games") && all.contains("Downloaded"), "{all}");
        // The RomM game is the second result: its card, then back to the results.
        d.send("down");
        d.send("x");
        d.wait(|d| d.log().contains("card ") && d.log().contains("Tobu Tobu Racer.gb"));
        d.send("b");
        d.sees("2 games");
        d.send("a");
        d.wait(|d| d.card.tmp.join("run-game.started").exists());
        assert_eq!(std::fs::read(d.card.tmp.join("gb/Tobu Tobu Racer.gb")).unwrap(), b"RACER-ROM", "downloaded and started");
        let log = d.log();
        assert!(log.contains("romm: downloading Tobu Tobu Racer.gb") && log.contains("launch gb"), "{log}");
        // Show games stays as the player chose it.
        assert!(std::fs::read_to_string(d.card.tmp.join("data/romm/shelf.json")).unwrap().contains("downloaded"));
    }

    /// Quick settings' RomM games row is Show games: Right shows every RomM game on the shelf, and back to the downloaded
    /// ones, kept where Settings › Games › RomM keeps it.
    #[test]
    fn quick_settings_switches_romm_show_games_and_the_shelf_follows() {
        let mut d = romm_downloaded_only("romm-quick", true);
        assert!(!game_boy_shelf(&mut d).contains("Tobu Tobu Racer"));
        let shelf_json = d.card.tmp.join("data/romm/shelf.json");
        for (reads, (now, shows)) in [("All", true), ("Downloaded", false)].into_iter().enumerate() {
            d.send("home");
            d.sees("RomM games");
            // Down to the row: its line under the rows says what Show games does.
            let mut on_row = false;
            for _ in 0..12 {
                let f = d.frame();
                if f.contains("Only games on this Pocket are on the shelf") || f.contains("Every RomM game is on the shelf") {
                    on_row = true;
                    break;
                }
                d.send("down");
            }
            assert!(on_row, "the RomM games row: {}", d.frame());
            d.send("right");
            d.wait(|d| d.frame().contains(now));
            d.wait(|d| std::fs::read_to_string(&shelf_json).is_ok_and(|t| t.contains(&now.to_lowercase())));
            d.send("b");
            d.wait(|d| d.log().matches("library: read again (RomM show games)").count() > reads);
            let mut shelf = String::new();
            d.wait(|d| {
                shelf = game_boy_shelf(d);
                shelf.contains("Tobu Tobu Racer") == shows
            });
        }
    }

    /// Not paired: Quick settings has no RomM row, and Search no R2 hint (R2 there changes nothing), whatever
    /// list or choices an old pairing left on the card.
    #[test]
    fn without_a_romm_pairing_quick_settings_and_search_stay_as_they_were() {
        let mut d = romm_downloaded_only("romm-unpaired", false);
        d.sees("Game Boy");
        d.send("home");
        let quick = d.sees("Quick settings");
        assert!(!quick.contains("RomM"), "{quick}");
        d.send("b");
        let page = open_search(&mut d);
        assert!(!page.contains("All RomM"), "{page}");
        d.send("start");
        d.send("a");
        let found = d.sees("1 game");
        d.send("r2");
        std::thread::sleep(Duration::from_millis(300));
        let after = d.frame();
        assert!(!after.contains("Tobu Tobu Racer") && after.contains("Tobu Tobu Girl") && !after.contains("Search all RomM games"), "{found}\n{after}");
    }

    /// RomM save sync: the save another Pocket left on RomM comes right before the start (whole, as RomM's MD5 says) and
    /// lands where pocket-core reads it; the token only ever on curl's stdin.
    #[test]
    fn a_romm_save_from_another_pocket_comes_before_the_start() {
        let mut d = Driver::start("romm-saves", true, move |tmp, cmd| {
            std::fs::write(tmp.join("data/curator.json"), r#"{"lens":false}"#).unwrap();
            let romm = tmp.join("data/romm");
            std::fs::create_dir_all(&romm).unwrap();
            std::fs::write(romm.join("account.json"), r#"{"server":"http://romm.test:8080","user":"sam","device_id":"dev-a","saves":true}"#).unwrap();
            std::fs::write(romm.join("token"), "example_token_0123456789abcdef").unwrap();
            std::fs::write(
                romm.join("catalog.json"),
                r#"{"server":"http://romm.test:8080","fetched":1,"games":[{"id":7,"system":"gb","file":"Homebrew Racer.gb","name":"Homebrew Racer","size":9}]}"#,
            )
            .unwrap();
            std::fs::create_dir_all(tmp.join("gb")).unwrap();
            std::fs::write(tmp.join("gb/Homebrew Racer.gb"), b"RACER-ROM").unwrap();
            let bin = tmp.join("bin");
            std::fs::create_dir_all(&bin).unwrap();
            // A RomM of one save ("OTHER-SAVE", from the Brick): its list, the Brick's name, the save's bytes, and an
            // upload's answer. Every request (with the token) is kept from stdin; the arguments too, to show none has it.
            let script = r#"#!/bin/sh
out=; prev=
for a in "$@"; do [ "$prev" = -o ] && out=$a; prev=$a; done
echo "ARGS $*" >> "$0.args"
req=$(cat)
printf '%s\n--\n' "$req" >> "$0.requests"
case "$req" in
*'/api/saves/9/content'*) printf 'OTHER-SAVE' > "$out"; printf 200 ;;
*'form = '*) printf '{"id": 10}\n200' ;;
*'/api/saves?rom_id=7'*) printf '[{"id":9,"rom_id":7,"file_size_bytes":10,"updated_at":"2026-11-01T10:00:00+00:00","content_hash":"8d667fc364abc722d62665a2ca7883f3","slot":"autosave","origin_device_id":"dev-b"}]\n200' ;;
*'/api/roms/7'*) printf '{"id":7,"fs_name":"Homebrew Racer.gb"}\n200' ;;
*'/api/devices/dev-b'*) printf '{"name":"pocket-ui (TrimUI Brick)"}\n200' ;;
*) printf '{}\n404' ;;
esac
"#;
            executable(&bin.join("curl"), script);
            let host = tmp.join("pocket-core-stand-in");
            std::fs::write(&host, "").unwrap();
            cmd.env("PATH", format!("{}:{}", bin.display(), std::env::var("PATH").unwrap_or_default()))
                .env("POCKETUI_HOST_BIN", host)
                .env("POCKET_CORE_SAVE_DIR", tmp.join("saves"))
                .env("POCKETUI_STATES", tmp.join("states"));
        });
        d.sees("Game Boy");
        d.send("a");
        d.sees("Homebrew Racer");
        d.send("a");
        d.wait(|d| d.card.tmp.join("run-game.started").exists());
        let save = d.card.tmp.join("saves/gb/Homebrew Racer.srm");
        let log = d.log();
        let requests = std::fs::read_to_string(d.card.tmp.join("bin/curl.requests")).unwrap_or_default();
        assert_eq!(std::fs::read(&save).ok().as_deref(), Some(&b"OTHER-SAVE"[..]), "the save from RomM is in place before the game\n{log}\n{requests}");
        assert!(log.contains("romm: save of Homebrew Racer.srm (game 7): Fetched"), "{log}");
        assert!(!log.contains("example_token"), "the token is never in the log");
        let args = std::fs::read_to_string(d.card.tmp.join("bin/curl.args")).unwrap();
        assert!(!args.contains("example_token"), "never on curl's command line: {args}");
        assert!(requests.contains("/api/saves/9/content?device_id=dev-a"), "{requests}");
    }

    /// The start's look for newer saves begins by itself once RomM's state was read: Home paints and answers before that,
    /// and nothing is asked of the server.
    #[test]
    fn the_start_syncs_waiting_romm_saves_once_romm_was_read() {
        let mut d = Driver::start("romm-start-wake", true, move |tmp, cmd| {
            let data = tmp.join("data");
            std::fs::write(data.join("curator.json"), r#"{"lens":false}"#).unwrap();
            let romm = data.join("romm");
            std::fs::create_dir_all(&romm).unwrap();
            std::fs::write(romm.join("account.json"), r#"{"server":"http://romm.test:8080","user":"sam","saves":true}"#).unwrap();
            std::fs::write(romm.join("token"), "example_token_0123456789abcdef").unwrap();
            std::fs::write(
                romm.join("catalog.json"),
                r#"{"server":"http://romm.test:8080","fetched":1,"games":[{"id":7,"system":"gb","file":"Homebrew Racer.gb","name":"Homebrew Racer","size":9}]}"#,
            )
            .unwrap();
            pocket_ui::romm_saves::update_book(&data, |b| b.games.entry(7).or_default().waiting = true);
            for (rel, bytes) in [("gb/Homebrew Racer.gb", "RACER-ROM"), ("saves/gb/Homebrew Racer.srm", "earned offline")] {
                std::fs::create_dir_all(tmp.join(rel).parent().unwrap()).unwrap();
                std::fs::write(tmp.join(rel), bytes).unwrap();
            }
            std::fs::create_dir_all(tmp.join("go")).unwrap();
            for f in ["achievements", "bluetooth", "sync", "tailscale", "web", "owned"] {
                std::fs::write(tmp.join("go").join(f), "").unwrap();
            }
            std::fs::create_dir_all(tmp.join("bin")).unwrap();
            // A RomM without a save of the game.
            let script = r#"#!/bin/sh
req=$(cat)
printf '%s\n--\n' "$req" >> "$0.requests"
case "$req" in
*'form = '*) printf '{"id": 10}\n200' ;;
*'/api/saves?rom_id=7'*) printf '[]\n200' ;;
*'/api/roms/7'*) printf '{"id":7,"fs_name":"Homebrew Racer.gb"}\n200' ;;
*) printf '{}\n404' ;;
esac
"#;
            executable(&tmp.join("bin/curl"), script);
            cmd.env("PATH", format!("{}:{}", tmp.join("bin").display(), std::env::var("PATH").unwrap_or_default()))
                .env("POCKETUI_TEST_LATER", format!("until:{}", tmp.join("go").display()))
                .env("POCKET_CORE_SAVE_DIR", tmp.join("saves"))
                .env("POCKETUI_STATES", tmp.join("states"));
        });
        d.sees("Game Boy");
        for keys in ["right", "left"] {
            d.send(keys);
            d.frame();
        }
        let requests = d.card.tmp.join("bin/curl.requests");
        assert!(!requests.exists(), "nothing before RomM was read: {}", d.log());
        std::fs::write(d.card.tmp.join("go/romm"), "").unwrap();
        d.wait(|d| {
            d.frame();
            d.log().contains("romm: save of Homebrew Racer.srm (game 7)")
        });
        let asked = std::fs::read_to_string(&requests).unwrap();
        assert!(asked.contains("form = ") && asked.contains("rom_id=7"), "the waiting save goes up: {asked}");
    }

    /// RomM save sync at a game's very first start on this Pocket (kubrick89, 0.9.0): the game isn't on the card yet, so the
    /// start downloads it, and the save another Pocket left on RomM must come down before the game starts, as on every
    /// later start. RomM's checksum of the file is not the file's own here (a zipped game's is of the ROM inside), so only
    /// the note "downloaded from RomM" says the file is RomM's; that note was written on a thread and came too late, and the
    /// first start skipped the save ("it isn't RomM's file").
    #[test]
    fn a_romm_save_from_another_pocket_comes_before_the_first_start_after_the_download() {
        let mut d = Driver::start("romm-first-save", true, move |tmp, cmd| {
            std::fs::write(tmp.join("data/curator.json"), r#"{"lens":false}"#).unwrap();
            let romm = tmp.join("data/romm");
            std::fs::create_dir_all(&romm).unwrap();
            std::fs::write(romm.join("account.json"), r#"{"server":"http://romm.test:8080","user":"sam","device_id":"dev-a","saves":true}"#).unwrap();
            std::fs::write(romm.join("token"), "example_token_0123456789abcdef").unwrap();
            // Not on the card; RomM's MD5 for the file is the one of its contents, not of the bytes that arrive.
            std::fs::write(
                romm.join("catalog.json"),
                r#"{"server":"http://romm.test:8080","fetched":1,"games":[{"id":7,"system":"gb","file":"Homebrew Racer.gb","name":"Homebrew Racer","size":9}],"md5s":{"7":[["Homebrew Racer.gb","0123456789abcdef0123456789abcdef"]]}}"#,
            )
            .unwrap();
            let bin = tmp.join("bin");
            std::fs::create_dir_all(&bin).unwrap();
            let script = r#"#!/bin/sh
out=; prev=
for a in "$@"; do [ "$prev" = -o ] && out=$a; prev=$a; done
req=$(cat)
printf '%s
--
' "$req" >> "$0.requests"
case "$req" in
*'/api/roms/7/content'*) printf 'RACER-ROM' >> "$out"; printf 200 ;;
*'/api/roms/7'*) printf '{"id":7,"fs_name":"Homebrew Racer.gb"}
200' ;;
*'/api/saves/9/content'*) printf 'OTHER-SAVE' > "$out"; printf 200 ;;
*'form = '*) printf '{"id": 10}
200' ;;
*'/api/saves?rom_id=7'*) printf '[{"id":9,"rom_id":7,"file_size_bytes":10,"updated_at":"2026-11-01T10:00:00+00:00","content_hash":"8d667fc364abc722d62665a2ca7883f3","slot":"autosave","origin_device_id":"dev-b"}]
200' ;;
*'/api/devices/dev-b'*) printf '{"name":"pocket-ui (TrimUI Brick)"}
200' ;;
*) printf '{}
404' ;;
esac
"#;
            executable(&bin.join("curl"), script);
            let host = tmp.join("pocket-core-stand-in");
            std::fs::write(&host, "").unwrap();
            cmd.env("PATH", format!("{}:{}", bin.display(), std::env::var("PATH").unwrap_or_default()))
                .env("POCKETUI_HOST_BIN", host)
                .env("POCKET_CORE_SAVE_DIR", tmp.join("saves"))
                .env("POCKETUI_STATES", tmp.join("states"));
        });
        d.sees("Game Boy");
        d.send("a");
        d.sees("Homebrew Racer");
        d.send("a");
        d.wait(|d| d.card.tmp.join("run-game.started").exists());
        let log = d.log();
        let requests = std::fs::read_to_string(d.card.tmp.join("bin/curl.requests")).unwrap_or_default();
        assert_eq!(std::fs::read(d.card.tmp.join("gb/Homebrew Racer.gb")).ok().as_deref(), Some(&b"RACER-ROM"[..]), "downloaded at this start\n{log}");
        assert_eq!(
            std::fs::read(d.card.tmp.join("saves/gb/Homebrew Racer.srm")).ok().as_deref(),
            Some(&b"OTHER-SAVE"[..]),
            "the save from RomM is in place before the first start\n{log}\n{requests}"
        );
        assert!(log.contains("romm: save of Homebrew Racer.srm (game 7): Fetched"), "{log}");
        assert!(!log.contains("it isn't RomM's file"), "{log}");
    }

    /// RomM: the server is gone at the start. The start ends with plain words, no half game lands on the card, and the game
    /// stays on the shelf for a later try.
    #[test]
    fn a_romm_game_without_its_server_says_so_and_stays() {
        let mut d = romm_card("romm-gone", false);
        d.sees("Game Boy");
        d.send("a");
        d.sees("Homebrew Racer");
        d.send("a");
        let text = d.sees("Can't reach your RomM server");
        assert!(text.contains("Check Wi-Fi"), "{text}");
        assert!(!d.card.tmp.join("gb/Homebrew Racer.gb").exists());
        assert!(!d.card.tmp.join("run-game.started").exists(), "nothing started");
        d.send("b");
        d.sees("Homebrew Racer");
    }

    /// 15.11.2026 (0.5 candidate on the RG35XX Plus): the first SNES start showed the controls card instead of the Cozy
    /// insert scene. A never-played console's first game, not sealed: A plays the insert scene (the picture moves frame
    /// after frame), the game starts after it, and nothing called the card at any frame.
    #[test]
    fn a_consoles_first_start_plays_the_insert_scene_and_no_card() {
        let mut d = Driver::start("first-start-insert-scene", true, |tmp, cmd| {
            std::fs::write(tmp.join("Game.rom"), b"game").unwrap();
            std::fs::write(tmp.join("es_systems.cfg"), format!("<systemList><system><name>snes</name><fullname>Super Nintendo</fullname><path>{}</path><extension>.rom</extension><command>true</command></system></systemList>", tmp.display())).unwrap();
            std::fs::write(tmp.join("host"), b"").unwrap();
            std::fs::write(tmp.join("data/settings.json"), r#"{"onboarded":true,"seen_version":"9.9.9","theme":"shelf","motion":"full","animations":"cozy","frames":"every","art":"off"}"#).unwrap();
            cmd.env("POCKETUI_HOST_BIN", tmp.join("host")).env("POCKETUI_STATES", tmp.join("states")).env("POCKETUI_SEALED", "0")
                .env("POCKETUI_TEST_PREPARE_MS", "50");
            std::fs::write(tmp.join("take.txt"), "# open the console, let the case turn, A on the game\n40 a\n120 a\nend 420\n").unwrap();
            cmd.env("POCKETUI_MOCK_NOW", FIXTURE_NOW)
                .env("POCKETUI_FRAME_DUMP", tmp.join("dump"))
                .env("POCKETUI_FRAME_DUMP_SCRIPT", tmp.join("take.txt"));
            executable(&tmp.join("run-game"), "#!/bin/sh\nprintf 'started\\n' > \"$0.started\"\nsleep 30\n");
        });
        let dir = d.card.tmp.join("dump");
        let log = || std::fs::read_to_string(dir.join("events.log")).unwrap_or_default();
        d.wait(|_| log().lines().any(|l| l.starts_with("end ")));
        let events = log();
        let asked = events.lines().filter_map(|l| l.split_once(' ')).filter(|(_, l)| *l == "script a").nth(1)
            .and_then(|(t, _)| t.parse::<u64>().ok()).unwrap_or_else(|| panic!("A on the game was expected: {events}"));
        let frames = pocket_ui::frame_dump::read(&dir.join("frames.pfd")).unwrap();
        // The insert scene: the picture moves in most of the half second after A.
        let moving = (asked + 2..asked + 32).filter(|&k| frames[k as usize].pixels != frames[k as usize - 1].pixels).count();
        assert!(moving >= 20, "the insert scene plays after A: {moving} of 30 frames moved: {events}");
        assert!(!events.contains("controls-card"), "no controls card at any frame: {events}");
        d.wait(|d| d.card.tmp.join("run-game.started").exists());
        let after = d.log();
        assert!(!after.contains("controls card"), "{after}");
    }

    /// 15.11.2026 (Android night, also Linux): at the first start of a console the sealed game's tear was covered within
    /// 50 ms of A (its sound dropped with it). The tear plays in full and with its sound, once, and the game starts after it.
    #[test]
    fn a_sealed_games_first_start_tears_its_film_in_full_and_then_starts_the_game() {
        let mut d = Driver::start("sealed-tear-then-game", true, |tmp, cmd| {
            std::fs::write(tmp.join("Game.rom"), b"game").unwrap();
            std::fs::write(tmp.join("es_systems.cfg"), format!("<systemList><system><name>gb</name><fullname>Fixture console</fullname><path>{}</path><extension>.rom</extension><command>true</command></system></systemList>", tmp.display())).unwrap();
            std::fs::write(tmp.join("host"), b"").unwrap();
            // As a player has it: Cozy, Motion Full, the shelf; a library nobody played, so every game is in its film.
            std::fs::write(tmp.join("data/settings.json"), r#"{"onboarded":true,"seen_version":"9.9.9","theme":"shelf","motion":"full","animations":"cozy","frames":"every","art":"off"}"#).unwrap();
            cmd.env("POCKETUI_HOST_BIN", tmp.join("host")).env("POCKETUI_STATES", tmp.join("states")).env("POCKETUI_SEALED", "1")
                // About what the real preparation takes: ready well before the tear is over.
                .env("POCKETUI_TEST_PREPARE_MS", "50");
            std::fs::write(tmp.join("take.txt"), "# open the console, let the case turn, A on the game\n40 a\n120 a\nend 420\n").unwrap();
            cmd.env("POCKETUI_MOCK_NOW", FIXTURE_NOW)
                .env("POCKETUI_FRAME_DUMP", tmp.join("dump"))
                .env("POCKETUI_FRAME_DUMP_SCRIPT", tmp.join("take.txt"));
            executable(&tmp.join("run-game"), "#!/bin/sh\nprintf 'started\\n' > \"$0.started\"\nsleep 30\n");
        });
        let dir = d.card.tmp.join("dump");
        let log = || std::fs::read_to_string(dir.join("events.log")).unwrap_or_default();
        d.wait(|_| log().lines().any(|l| l.starts_with("end ")));
        let events = log();
        let lines: Vec<(u64, &str)> = events.lines().filter_map(|l| l.split_once(' ')).filter_map(|(t, rest)| Some((t.parse().ok()?, rest))).collect();
        let tick = |what: &str| lines.iter().find(|(_, l)| l.contains(what)).map(|(t, _)| *t);
        let asked = lines.iter().filter(|(_, l)| *l == "script a").nth(1).map(|(t, _)| *t)
            .unwrap_or_else(|| panic!("A on the game was expected: {events}\n{}", d.log()));
        let tear = tick("sound WrapTear").unwrap_or_else(|| panic!("the film's tear sound was never asked for: {events}"));
        assert!(tear <= asked + 2, "the tear's sound starts with A: A at {asked}, sound at {tear}: {events}");
        let frames = pocket_ui::frame_dump::read(&dir.join("frames.pfd")).unwrap();
        // The tear (`shrink_wrap::TEAR`, 560 ms = 34 frames) is seen in full: the picture moves in nearly every frame of it.
        let torn = pocket_ui::shrink_wrap::TEAR.as_secs_f64() * 60.0;
        let moving = (asked + 2..asked + torn as u64 - 2).filter(|&k| frames[k as usize].pixels != frames[k as usize - 1].pixels).count();
        assert!(moving >= torn as usize - 8, "the film tears in {moving} different pictures of {torn:.0}: {events}");
        // Nothing stopped the sound while it played.
        let cut = lines.iter().filter(|(t, l)| *l == "sound stop" && *t > tear && *t <= asked + torn as u64).count();
        assert_eq!(cut, 0, "the sound was stopped while the film tore: {events}");
        // The one A started the game, with no card on the way.
        let after = d.log();
        d.wait(|d| d.card.tmp.join("run-game.started").exists());
        assert!(!after.contains("controls card"), "{after}");
        assert_eq!(events.lines().filter(|l| l.contains("sound WrapTear")).count(), 1, "{events}");
    }

    /// A Kids Mode card whose one game is the Game Boy one, routed to pocket-core (a stand-in), `run-game` exiting with an error.
    fn kids_card_with_failing_game(name: &str, prepare: impl FnOnce(&Path)) -> Driver {
        Driver::start(name, true, |tmp, cmd| {
            let game = tmp.join("gb/Tobu Tobu Girl (World).gb");
            let games = serde_json::json!({"on": true, "pin": "0000", "games": [game], "theme": "blue"});
            std::fs::write(tmp.join("data/kids.json"), games.to_string()).unwrap();
            cmd.env("POCKETUI_HOST_BIN", tmp.join("pocket-core-stand-in"));
            std::fs::write(tmp.join("pocket-core-stand-in"), "").unwrap();
            prepare(tmp);
        })
    }

    /// Kids Mode: no way to delete a game (21.11. brief). X, Y, SELECT and START on the child's shelf open no card, no
    /// Delete row and no sheet; the game file stays.
    #[test]
    fn a_child_can_t_reach_delete_from_the_kids_shelf() {
        let mut d = kids_card_with_failing_game("kids-no-delete", |_| {});
        d.sees("Tobu Tobu Girl");
        let rom = d.card.tmp.join("gb/Tobu Tobu Girl (World).gb");
        for keys in ["x", "y", "select", "start", "x\nright\nselect\ndown\ndown\ndown"] {
            d.send(keys);
            std::thread::sleep(std::time::Duration::from_millis(300));
            let f = d.frame();
            assert!(!f.contains("Delete from the card") && !f.contains("Delete Tobu") && !f.contains("Hide from the shelf"), "{keys}: {f}");
        }
        assert!(rom.exists());
    }

    fn fail_at_once(tmp: &Path) {
        let _ = std::fs::remove_file(tmp.join("run-game"));
        executable(&tmp.join("run-game"), "#!/bin/sh\nprintf 'x' >> \"$0.starts\"\nexit 1\n");
    }

    /// pocket-core fails on a child's game: no RetroArch, no second start, nothing in `fallback.json`; the picture, and a
    /// press is the shelf again.
    #[test]
    fn a_childs_game_that_fails_stops_on_the_picture_and_never_falls_back() {
        let mut d = kids_card_with_failing_game("kids-fail", |_| {});
        d.sees("Tobu Tobu Girl");
        fail_at_once(&d.card.tmp.clone());
        d.send("a");
        let picture = d.sees("Please ask a grown-up");
        assert!(picture.contains("won't start right now"), "{picture}");
        assert_eq!(std::fs::read_to_string(d.card.tmp.join("run-game.starts")).unwrap(), "x", "one start, no retry");
        assert!(!d.card.tmp.join("data/fallback.json").exists(), "the normal shelf's list stays as it was");
        assert!(d.log().contains("(emulator pocket-core"), "{}", d.log());
        d.send("a");
        let shelf = d.sees("Tobu Tobu Girl");
        assert!(!shelf.contains("Please ask a grown-up"), "{shelf}");
    }

    #[test]
    fn rotate_guard_rejected_games_never_replace_continue() {
        for (id, system, file) in [
            ("segacd", "Sega CD", "bios_CD_U.bin"), ("saturn", "Saturn", "saturn_bios.bin"),
            ("pcenginecd", "PC Engine CD", "syscard3.pce"), ("fds", "Famicom Disk System", "disksys.rom"),
        ] {
            let mut ui = Driver::start("rejected-start", true, |tmp, cmd| {
                let phone = tmp.join("phone.json");
                std::fs::write(&phone, r#"{"apps":{},"cores":["mgba","picodrive","yabasanshiro","mednafen_pce_fast","nestopia"],"offers":[],"channel_open":false}"#).unwrap();
                cmd.env("POCKETUI_PHONE", phone).env("POCKETUI_ANDROID_PROFILE", "1");
                let cfg = tmp.join("es_systems.cfg");
                std::fs::write(cfg, "<?xml version=\"1.0\"?>\n<systemList>\n</systemList>").unwrap();
                let ext = if id == "fds" { ".fds" } else { ".chd" };
                add_system(tmp, id, system, ext, &[&format!("Test game{ext}")]);
                // A BIOS refusal can arrive even if the frame pipe never opened.
                let error = tmp.join("pocket-core.error");
                executable(&tmp.join("run-game"), &format!("#!/bin/sh\necho '{system} needs a BIOS. Put {file} in ROMs/bios.' > {error:?}\nexit 1\n"));
            });
            ui.sees("1 game");
            ui.send("a");
            ui.sees("Test game");
            ui.send("a");
            let notice = ui.sees("BIOS");
            assert!(notice.contains(file), "{system}: {notice}");
            ui.send("b");
            let shelf = ui.sees("Test game");
            assert!(!shelf.contains("Last played"), "{system}: {shelf}");
            assert!(ui.log().contains(&format!("launch {id} ")), "{}", ui.log());
            assert!(!ui.card.tmp.join("data/recents.json").exists(), "{system} created a history file");
            assert_eq!(launches(&ui), 1);
        }
    }

    /// A real launch handoff pipe distinguishes a failed start from a game which showed a frame
    /// and then crashed. A time-only guess used to reroute Continue to another emulator.
    #[test]
    fn a_crash_after_a_picture_keeps_continue_and_a_failed_start_retries_only_once() {
        for (evidence, saved_moment, retry) in [("starting\n", false, true), ("starting\nframe\n", false, false), ("starting\n", true, false), ("", false, false), ("starting\npresenting\n", false, false)] {
            let mut d = Driver::start("crash-route", true, |tmp, cmd| {
                let cfg = tmp.join("es_systems.cfg");
                let text = std::fs::read_to_string(&cfg).unwrap().replace("</command>",
                    "</command><emulators><emulator name=\"retroarch\"><cores><core default=\"true\">gambatte</core></cores></emulator></emulators>");
                std::fs::write(cfg, text).unwrap();
                std::fs::write(tmp.join("host"), "").unwrap();
                std::fs::write(tmp.join("data/controls-card-seen"), "gb\n").unwrap();
                let states = tmp.join("states/gb");
                std::fs::create_dir_all(&states).unwrap();
                if saved_moment {
                    std::fs::write(states.join("Tobu Tobu Girl (World).pstate.auto"), b"my progress").unwrap();
                }
                cmd.env("POCKETUI_HOST_BIN", tmp.join("host")).env("POCKETUI_STATES", tmp.join("states"))
                    .env("POCKETUI_NAV_PROBE", tmp.join("nav.tsv"));
                // Each attempt reports first-frame evidence over the same inherited descriptor as pocket-core.
                // Python's explicit os.write avoids shell-specific numeric-fd redirection limits.
                executable(&tmp.join("run-game"), &format!(r#"#!/usr/bin/env python3
import os, pathlib
p = pathlib.Path(__file__ + '.starts')
n = len(p.read_text()) if p.exists() else 0
p.write_text('x' * (n + 1))
fd = os.environ.get('POCKET_HANDOFF_FD')
if fd:
    os.write(int(fd), {evidence:?}.encode())
    os.close(int(fd))
raise SystemExit(1)
"#));
            });
            d.sees("Game Boy");
            d.send("a");
            d.sees("Tobu Tobu Girl");
            d.send("a");
            d.wait(|d| d.log().contains("game exited after"));
            if retry {
                d.wait(|d| d.log().matches("game exited after").count() == 2);
                assert!(d.log().contains(": retroarch for this launch"), "{}", d.log());
                let notice = d.sees("didn't start");
                assert!(notice.contains("Tobu Tobu Girl"), "{notice}");
                assert_eq!(launches(&d), 2, "one fallback, no loop: {}", d.log());
                assert!(d.log().contains("(emulator retroarch"), "{}", d.log());
            } else {
                // The visible shelf/notice is requested after the exit is handled, not merely reaped.
                d.frame();
                assert_eq!(launches(&d), 1, "never change the route of a played game or an existing moment: {}", d.log());
                assert!(!d.log().contains("(emulator retroarch"), "{}", d.log());
            }
            if saved_moment {
                assert_eq!(std::fs::read(d.card.tmp.join("states/gb/Tobu Tobu Girl (World).pstate.auto")).unwrap(), b"my progress");
            }
            // Whichever of the starts was the last one: it has ended, and nothing says that it still plays.
            let last = pocket_ui::on_start::last_game(&d.card.tmp.join("data"));
            assert!(last.as_ref().is_none_or(|l| l.ended != pocket_ui::on_start::Ended::Playing), "{last:?}");
            d.send("b");
            // A played game returns to Home; a failed start can stay in its game list.
            // A title mentioned in Home's recents is not proof that the game list is open.
            let nav = d.card.tmp.join("nav.tsv");
            let _ = std::fs::remove_file(&nav);
            d.send("nav");
            d.wait(|_| std::fs::read_to_string(&nav).is_ok_and(|s| s.ends_with("@end\n")));
            let before = std::fs::read_to_string(&nav).unwrap();
            if before.contains("@where\tshelf:Home") {
                let _ = std::fs::remove_file(&nav);
                d.send("a\nnav");
                d.wait(|_| std::fs::read_to_string(&nav).is_ok_and(|s| s.ends_with("@end\n")));
            }
            let shelf = d.sees("Tobu Tobu Girl");
            assert!(!shelf.contains("didn't start"), "B gets back to the game list: {shelf}");
            // A second explicit start always tries pocket-core again, including after the one-launch fallback.
            d.send("a");
            d.wait(|d| launches(d) >= if retry { 3 } else { 2 });
            let log = d.log();
            let requested = log.lines().filter(|l| l.starts_with("launch ") && l.contains("(emulator")).nth(if retry { 2 } else { 1 }).unwrap();
            assert!(requested.contains("(emulator pocket-core"), "{requested}");
        }
    }

    /// A pocket-core game on `system`: "pcengine", whose core doesn't hand over, "gb", whose core does, or "snes" with HD Mode 7, played by a stand-in that answers on the real pipe
    /// and the real command FIFO. On Quit it does what `mode` says: `closed` (the line, then it lives until `let-go`),
    /// `hang` (the line, then it ignores SIGTERM), `killed` (SIGKILL before the line). With `by-itself` in the card's
    /// folder it closes without any Quit. Every start notes its pid, and whether the one before was still there.
    fn closing_game(name: &str, mode: &str, system: &str) -> Driver {
        let title = match system { "gb" => "Game Boy", "snes" => "Super Nintendo", _ => "PC Engine" };
        let mut d = Driver::start(name, true, |tmp, cmd| {
            std::fs::write(tmp.join("es_systems.cfg"), "<?xml version=\"1.0\"?>\n<systemList>\n</systemList>").unwrap();
            let _ = std::fs::remove_dir_all(tmp.join(system));
            if system == "snes" {
                add_system(tmp, system, title, ".sfc", &["Test game.sfc", "Zebra game.sfc"]);
                let cores = tmp.join("cores");
                std::fs::create_dir_all(&cores).unwrap();
                std::fs::write(cores.join("bsnes_hd_beta_libretro.so"), "x").unwrap();
                std::fs::create_dir_all(tmp.join("data/game-settings")).unwrap();
                std::fs::write(tmp.join("data/game-settings/snes.json"), r#"{"mode7":"hd"}"#).unwrap();
                cmd.env("POCKETUI_DEVICE", "miniv2").env("POCKETUI_CORES", cores);
            } else {
                add_system(tmp, system, title, ".rom", if system == "gb" { &["Test game.rom", "Zebra game.rom"] } else { &["Test game.rom"] });
            }
            std::fs::write(tmp.join("host"), "").unwrap();
            std::fs::write(tmp.join("mode"), mode).unwrap();
            if system == "gb" {
                // Settings > Continue where I quit off: Quit leaves the moment out (`quit nosave`), so this core closes too.
                std::fs::write(tmp.join("data/settings.json"), r#"{"onboarded":true,"seen_version":"9.9.9","theme":"shelf","motion":"off","art":"off","forget_where_quit":true}"#).unwrap();
            }
            std::fs::write(tmp.join("data/controls-card-seen"), format!("{system}\n")).unwrap();
            cmd.env("POCKETUI_HOST_BIN", tmp.join("host")).env("POCKETUI_STATES", tmp.join("states"))
                .env("POCKET_CORE_TEST", "1").env("TMPDIR", tmp).env("POCKETUI_TRACE", tmp.join("trace"));
            executable(&tmp.join("run-game"), r#"#!/usr/bin/env python3
import os, pathlib, select, signal, sys, time
d = pathlib.Path(__file__).parent
starts = d / 'starts'
before = starts.read_text().split() if starts.exists() else []
def alive(pid):
    try: return open(f'/proc/{pid}/stat').read().rsplit(')', 1)[1].split()[0] != 'Z'
    except OSError: return False
if any(alive(p) for p in before): (d / 'overlapped').touch()
mode = (d / 'mode').read_text()
(d / 'env').write_text('\n'.join(f'{k}={v}' for k, v in os.environ.items() if k.startswith('POCKET_')))
save = pathlib.Path(sys.argv[1]).with_suffix('.srm')
if before and save.exists(): (d / 'resumed').write_bytes(save.read_bytes())
def term(*_):
    with (d / 'term').open('a') as f: f.write('TERM\n')
    if mode not in ('hang', 'early', 'silent', 'deaf', 'stays', 'receipt-only', 'pipe-only'): os._exit(1)
signal.signal(signal.SIGTERM, term)
fifo = d / 'pocket-core.cmd'
if not fifo.exists(): os.mkfifo(fifo)
cmds = os.open(fifo, os.O_RDWR | os.O_NONBLOCK)
pipe = int(os.environ['POCKET_HANDOFF_FD'])
say = lambda line: os.write(pipe, line.encode() + b'\n')
for line in ('starting', 'presenting', 'frame'): say(line)
with starts.open('a') as f: f.write(f'{os.getpid()}\n')
end = time.monotonic() + 120
receipt = d / 'pocket-core.exit'
if mode == 'deaf': fifo.unlink()
def closed(token):
    marker = d / 'pocket-core.saving'
    if mode == 'early':
        start = pathlib.Path('/proc/self/stat').read_text().rsplit(')', 1)[1].split()[19]
        marker.write_text(f'{os.getpid()} {start}')
        # Even a plausible receipt cannot release a writer that is still active.
        receipt.write_text(f'{os.getpgrp()} saved - ended {token}\n')
    elif mode == 'missing':
        pass
    elif mode in ('failed', 'alive', 'foreign', 'unnumbered', 'older'):
        receipt.write_text({'failed': f'{os.getpgrp()} failed full ended {token}\n',
                            'alive': f'{os.getpgrp()} saved - alive {token}\n',
                            'foreign': f'{os.getpgrp()+1} saved - ended {token}\n',
                            'unnumbered': f'{os.getpgrp()} saved - ended\n',
                            'older': f'{os.getpgrp()} saved - ended {token - 1}\n'}[mode])
    else:
        if mode == 'hang': save.write_bytes(b'last good save')
        receipt.write_text(f'{os.getpgrp()} saved - ended {token}\n')
    say('closed'); os.close(pipe)
    (d / 'said').touch()
    while time.monotonic() < end and (mode == 'hang' or not (d / 'let-go').exists()): time.sleep(0.01)
    if mode == 'early':
        save.write_bytes(b'completed after closed')
        marker.unlink()
        receipt.write_text(f'{os.getpgrp()} saved - ended {token}\n')
    os._exit(0)
def stays(token):
    if mode != 'pipe-only': receipt.write_text(f'{os.getpgrp()} failed full alive {token}\n')
    if mode != 'receipt-only': say(f'stays {token}')
unfinished = b''
while time.monotonic() < end:
    if (d / 'by-itself').exists(): closed(1)
    if (d / 'own-wish').exists():
        (d / 'own-wish').unlink()
        receipt.write_text(f'{os.getpgrp()} failed full alive 77\n')
        say('stays 77')
    if (d / 'again').exists():
        started = pathlib.Path('/proc/self/stat').read_text().rsplit(')', 1)[1].split()[19]
        (d / 'pocket-core.again').write_text(f"{os.getpgrp()} {started} {(d / 'again').read_text()}\n")
        (d / 'again').unlink()
        os._exit(0)
    if (d / 'writable').exists(): mode = 'closed'
    if not select.select([cmds], [], [], 0.02)[0]: continue
    *lines, unfinished = (unfinished + os.read(cmds, 4096)).split(b'\n')
    for line in (raw.decode() for raw in lines):
        with (d / 'said-to-it').open('a') as f: f.write(line + '\n')
        if line == 'pause': say('paused')
        if line.startswith('quit'):
            with (d / 'quits').open('a') as f: f.write(line + '\n')
            if mode == 'killed': os.kill(os.getpid(), signal.SIGKILL)
            token = int(line.split()[2])
            if mode in ('stays', 'receipt-only', 'pipe-only'): stays(token)
            elif mode not in ('silent', 'deaf'): closed(token)
"#);
        });
        d.sees(title);
        d.send("a");
        d.sees("Test game");
        d.send("a");
        d.wait(|d| starts_of(d).len() == 1);
        // Long enough for a session that counts seconds.
        std::thread::sleep(Duration::from_millis(1300));
        d
    }

    /// The orders the game got: their word and number.
    fn orders_of(d: &Driver) -> Vec<(String, u64)> {
        orders(&std::fs::read_to_string(d.card.tmp.join("quits")).unwrap_or_default())
    }

    fn orders(text: &str) -> Vec<(String, u64)> {
        text.lines().filter(|l| l.starts_with("quit")).map(|l| match l.split(' ').collect::<Vec<_>>()[..] {
            ["quit", kind, token] => (kind.to_string(), token.parse().ok().filter(|t| *t > 0).unwrap_or_else(|| panic!("{l}"))),
            _ => panic!("an order without a number: {l:?}"),
        }).collect()
    }

    fn kinds_of(d: &Driver) -> Vec<String> {
        orders_of(d).into_iter().map(|(kind, _)| kind).collect()
    }

    fn starts_of(d: &Driver) -> Vec<i32> {
        std::fs::read_to_string(d.card.tmp.join("starts")).unwrap_or_default().split_inclusive('\n').filter_map(|l| l.strip_suffix('\n')?.parse().ok()).collect()
    }

    fn lives(pid: i32) -> bool {
        std::fs::read_to_string(format!("/proc/{pid}/stat")).is_ok_and(|s| s.rsplit_once(')').is_some_and(|(_, r)| !r.trim_start().starts_with('Z')))
    }

    /// Quit in the pause menu.
    fn quit_the_game(d: &mut Driver) {
        d.send("home");
        d.sees("Continue");
        d.send("up\na");
    }

    /// What the game's session came to: the ends pocket-ui handled, its time in the recent games and in the library.
    fn session_of(d: &Driver) -> (usize, Vec<u64>, String) {
        let library = std::fs::read_to_string(d.card.tmp.join("data/library.json")).unwrap_or_default();
        (d.log().matches("game exited after").count(), pocket_ui::recents::Recents::load(&d.card.tmp.join("data")).list.iter().map(|r| r.play_secs).collect(), library)
    }

    /// A core that doesn't hand over (armGBA on the Brick, every 3D core) held the shelf back until the kernel had ended its
    /// process, 77 to 111 ms after everything was closed. The shelf is back on `closed`, with the process still there; the
    /// game counts once, also when the process ends; and the same game doesn't start before that.
    #[test]
    fn the_shelf_is_back_once_the_game_has_closed_and_the_same_game_waits_for_its_process() {
        let mut d = closing_game("closed-shelf", "closed", "pcengine");
        quit_the_game(&mut d);
        let shelf = d.wait_frame(|f| f.contains("Test game") && !f.contains("Continue") && !f.contains("Quit"));
        assert!(!shelf.contains("closed before its save"), "{shelf}");
        let old = starts_of(&d)[0];
        assert!(lives(old), "the shelf came back before the process ended\n{}", d.log());
        assert_eq!(kinds_of(&d), ["save"], "this core gets no hand-over");
        d.wait(|d| { let (ends, recents, library) = session_of(d); ends == 1 && recents.len() == 1 && library.contains("secs") });
        let counted = session_of(&d);
        assert!(counted.1[0] >= 1, "{counted:?}");
        // The same game again, with the old process still there: asked for, not started.
        d.send("a");
        d.wait(|d| std::fs::read_to_string(d.card.tmp.join("trace")).unwrap_or_default().matches("launch preparation queued").count() == 2);
        std::thread::sleep(Duration::from_millis(1200));
        assert_eq!(starts_of(&d).len(), 1, "the same game waits for the old process\n{}", d.log());
        assert!(lives(old));
        std::fs::write(d.card.tmp.join("let-go"), "").unwrap();
        d.wait(|d| starts_of(d).len() == 2);
        assert!(!d.card.tmp.join("overlapped").exists(), "two processes on the same saves");
        d.wait(|d| d.log().contains("old game's process ended"));
        assert_eq!(session_of(&d), counted, "the process's own end counts nothing again\n{}", d.log());
    }

    /// After `closed` the process is still watched: one that never ends is stopped as after any Quit, and that is no second
    /// end of the game.
    #[test]
    fn a_game_that_hangs_after_it_closed_is_stopped_and_counts_once() {
        let mut d = closing_game("closed-hang", "hang", "pcengine");
        quit_the_game(&mut d);
        d.wait_frame(|f| f.contains("Test game") && !f.contains("Continue") && !f.contains("Quit"));
        let old = starts_of(&d)[0];
        assert!(lives(old), "the shelf came back before the process ended\n{}", d.log());
        d.wait(|d| { let (ends, recents, library) = session_of(d); ends == 1 && recents.len() == 1 && library.contains("secs") });
        let counted = session_of(&d);
        d.wait(|_| !lives(old));
        assert!(d.card.tmp.join("term").exists(), "SIGTERM first, then SIGKILL\n{}", d.log());
        d.wait(|d| d.log().contains("old game's process ended"));
        let shelf = d.frame();
        assert!(shelf.contains("Test game") && !shelf.contains("didn't start"), "{shelf}");
        assert_eq!(session_of(&d), counted, "{}", d.log());
    }

    #[test]
    fn relaunch_after_a_hung_quit_reads_the_whole_save_after_the_old_process_ends() {
        let mut d = closing_game("closed-relaunch", "hang", "pcengine");
        quit_the_game(&mut d);
        d.wait_frame(|f| f.contains("Test game") && !f.contains("Continue") && !f.contains("Quit"));
        let old = starts_of(&d)[0];
        assert!(lives(old));
        d.send("a");
        d.wait(|d| starts_of(d).len() == 2);
        assert!(!lives(old) && !d.card.tmp.join("overlapped").exists(), "parallel save access\n{}", d.log());
        assert_eq!(std::fs::read(d.card.tmp.join("resumed")).unwrap(), b"last good save");
        assert_eq!(std::fs::read(d.card.tmp.join("pcengine/Test game.srm")).unwrap(), b"last good save");
        d.wait(|d| d.log().contains("old game's process ended"));
        assert_eq!(session_of(&d).0, 1);
    }

    #[test]
    fn closed_requires_a_successful_final_receipt_for_this_game() {
        for mode in ["missing", "failed", "alive", "foreign", "unnumbered", "older"] {
            let mut d = closing_game(&format!("closed-{mode}"), mode, "pcengine");
            quit_the_game(&mut d);
            d.wait(|d| d.card.tmp.join("said").exists());
            std::thread::sleep(Duration::from_millis(400));
            assert_eq!(session_of(&d).0, 0, "{mode}: {}", d.log());
            std::fs::write(d.card.tmp.join("let-go"), "").unwrap();
            d.wait(|d| session_of(d).0 == 1);
            assert!(!d.log().contains("hand-over received (closed)"), "{mode}: {}", d.log());
        }
    }

    #[test]
    fn premature_closed_keeps_the_writer_alive_past_both_quit_deadlines() {
        let mut d = closing_game("early-closed", "early", "pcengine");
        quit_the_game(&mut d);
        d.wait(|d| d.card.tmp.join("said").exists());
        let old = starts_of(&d)[0];
        std::thread::sleep(pocket_ui::quit::WINDOW_GRACE + pocket_ui::quit::KILL_AFTER + Duration::from_secs(1));
        assert_eq!(session_of(&d).0, 0, "still writing the save\n{}", d.log());
        assert!(lives(old) && !d.card.tmp.join("term").exists(), "writer interrupted\n{}", d.log());
        std::fs::write(d.card.tmp.join("let-go"), "").unwrap();
        d.wait(|d| session_of(d).0 == 1);
        assert_eq!(std::fs::read(d.card.tmp.join("pcengine/Test game.srm")).unwrap(), b"completed after closed");
    }

    #[test]
    fn changing_mode7_does_not_let_another_game_overlap_the_running_hd_core() {
        let mut d = closing_game("closed-mode7", "closed", "snes");
        // The next launch will use Snes9x. The current game is still using bsnes-hd.
        std::fs::write(d.card.tmp.join("data/game-settings/snes.json"), r#"{"mode7":"original"}"#).unwrap();
        quit_the_game(&mut d);
        d.wait_frame(|f| f.contains("Test game") && !f.contains("Continue") && !f.contains("Quit"));
        assert_eq!(kinds_of(&d), ["save"], "{}", d.log());
        d.send("right");
        d.sees("Zebra game");
        d.send("a");
        d.wait(|d| std::fs::read_to_string(d.card.tmp.join("trace")).unwrap_or_default().matches("launch preparation queued").count() == 2);
        std::thread::sleep(Duration::from_millis(1200));
        assert_eq!(starts_of(&d).len(), 1);
        std::fs::write(d.card.tmp.join("let-go"), "").unwrap();
        d.wait(|d| starts_of(d).len() == 2);
        assert!(!d.card.tmp.join("overlapped").exists(), "the HD core must finish first");
    }

    /// Quit without saving the moment, then another game at once: this core may still end beside it, and its end is not the
    /// new game's.
    #[test]
    fn the_end_of_a_closed_game_never_ends_the_next_one() {
        let mut d = closing_game("closed-next", "closed", "gb");
        quit_the_game(&mut d);
        d.wait_frame(|f| f.contains("Test game") && !f.contains("Continue") && !f.contains("Quit"));
        assert_eq!(kinds_of(&d), ["battery"]);
        let old = starts_of(&d)[0];
        assert!(lives(old), "the shelf came back before the process ended\n{}", d.log());
        d.send("right");
        d.sees("Zebra game");
        d.send("a");
        d.wait(|d| starts_of(d).len() == 2);
        assert!(d.card.tmp.join("overlapped").exists(), "both processes at once");
        let next = starts_of(&d)[1];
        d.wait(|d| session_of(d).0 == 1);
        std::fs::write(d.card.tmp.join("let-go"), "").unwrap();
        d.wait(|d| !lives(old) && d.log().contains("old game's process ended"));
        std::thread::sleep(Duration::from_millis(300));
        assert!(lives(next));
        assert_eq!(session_of(&d).0, 1, "one game has ended, the other plays on\n{}", d.log());
        d.send("home");
        let menu = d.sees("Continue");
        assert!(menu.contains("Zebra game"), "the pause menu of the game that runs: {menu}");
    }

    /// What the game was told since the last look, without the orders to end.
    fn told(d: &Driver) -> String {
        std::fs::read_to_string(d.card.tmp.join("said-to-it")).unwrap_or_default()
    }

    /// The question with both its answers, Keep playing chosen: what "Quit without saving" says when it is looked at.
    fn asked_before_quitting(d: &mut Driver) -> String {
        let keep = |f: &str| f.contains("Return to the game") || f.contains("Back to the game");
        let page = d.sees(pocket_ui::save_trouble::QUESTION);
        assert!(page.contains("Keep playing") && page.contains("Quit without saving") && !page.contains("Saving"), "{page}\n{}", d.log());
        assert!(keep(&page), "Keep playing is chosen first: {page}");
        d.send("down");
        let quit = d.wait_frame(|f| f.contains(pocket_ui::save_trouble::QUESTION) && !keep(f));
        d.send("up");
        d.wait_frame(keep);
        // The text is wrapped to the screen.
        quit.split_whitespace().collect::<Vec<_>>().join(" ")
    }

    /// The card refuses the save only now, at the Quit: the game stays, paused, and the menu asks, whichever of its two ways
    /// the answer took (the pipe, the receipt). Keep playing goes back into it, and the next Quit, with the card working
    /// again, is a new order that ends it.
    #[test]
    fn a_game_whose_save_fails_at_the_quit_stays_and_the_menu_asks() {
        for mode in ["stays", "receipt-only", "pipe-only"] {
            let mut d = closing_game(&format!("stays-{mode}"), mode, "pcengine");
            let game = starts_of(&d)[0];
            quit_the_game(&mut d);
            let page = asked_before_quitting(&mut d);
            assert_eq!(page.contains("SD card is full"), mode != "pipe-only", "{mode}: {page}");
            assert_eq!(kinds_of(&d), ["save"], "{mode}: one try");
            assert!(lives(game) && session_of(&d).0 == 0, "{mode}: {}", d.log());
            d.send("a");
            d.wait(|d| told(d).lines().last() == Some("resume"));
            d.wait(|d| !d.frame().contains("Keep playing"));
            std::fs::write(d.card.tmp.join("writable"), "").unwrap();
            std::fs::write(d.card.tmp.join("let-go"), "").unwrap();
            quit_the_game(&mut d);
            d.wait(|d| session_of(d).0 == 1);
            let orders = orders_of(&d);
            assert!(orders.len() == 2 && orders[0].1 != orders[1].1, "{mode}: {orders:?}");
            assert!(!d.card.tmp.join("term").exists(), "{mode}: {}", d.log());
        }
    }

    /// A game that says nothing, or can't even be asked: the same order twice at most, then the question. No time that goes by
    /// ends it. Only "Quit without saving" does: that order first, SIGTERM and SIGKILL after it, and the shelf doesn't
    /// complain about a save the player gave up.
    #[test]
    fn a_game_that_does_not_answer_is_never_ended_without_the_players_word() {
        for mode in ["silent", "deaf"] {
            let mut d = closing_game(&format!("quit-{mode}"), mode, "pcengine");
            let game = starts_of(&d)[0];
            quit_the_game(&mut d);
            let page = asked_before_quitting(&mut d);
            assert!(page.contains("doesn't answer"), "{mode}: {page}");
            let orders = orders_of(&d);
            assert!(if mode == "deaf" { orders.is_empty() } else { orders.len() == 2 && orders[0] == orders[1] }, "{mode}: {orders:?}");
            // Longer than any deadline a Quit had, with the question open.
            std::thread::sleep(pocket_ui::quit::WINDOW_GRACE + pocket_ui::quit::KILL_AFTER * 2);
            assert!(lives(game) && !d.card.tmp.join("term").exists(), "{mode}: ended by a deadline\n{}", d.log());
            assert_eq!(orders_of(&d).len(), orders.len(), "{mode}: asked on under the question");
            d.send("down\na");
            d.wait(|_| !lives(game));
            d.wait(|d| session_of(d).0 == 1);
            if mode == "silent" {
                let last = orders_of(&d).pop().unwrap();
                assert!(last.0 == "nosave" && last.1 != orders[0].1, "{last:?}");
            }
            assert_eq!(std::fs::read_to_string(d.card.tmp.join("term")).unwrap(), "TERM\n", "{mode}: SIGTERM once, then SIGKILL\n{}", d.log());
            let shelf = d.wait_frame(|f| f.contains("Test game") && !f.contains("Quit"));
            assert!(!shelf.contains("before its save"), "{mode}: {shelf}");
        }
    }

    /// The game wants to end by itself (SELECT + START, its window closed) and its save fails: nobody asked it, and the menu
    /// opens for the same question.
    #[test]
    fn a_games_own_wish_to_end_that_fails_opens_the_question() {
        let mut d = closing_game("own-wish", "stays", "pcengine");
        std::fs::write(d.card.tmp.join("own-wish"), "").unwrap();
        let page = asked_before_quitting(&mut d);
        assert!(page.contains("SD card is full"), "{page}");
        assert!(orders_of(&d).is_empty() && lives(starts_of(&d)[0]));
        d.send("a");
        d.wait(|d| told(d).lines().last() == Some("resume"));
        std::thread::sleep(Duration::from_millis(500));
        assert!(!d.frame().contains("Keep playing"), "asked once: {}", d.frame());
    }

    /// The switcher's next game waits for this one's save. When that fails, the next one doesn't start, now or later, no second
    /// Quit goes out by itself, and the menu of the game that stayed asks.
    #[test]
    fn a_switch_whose_first_game_can_not_save_starts_nothing() {
        let mut d = closing_game("switch-stays", "closed", "gb");
        std::fs::write(d.card.tmp.join("let-go"), "").unwrap();
        quit_the_game(&mut d);
        d.wait_frame(|f| f.contains("Test game") && !f.contains("Continue") && !f.contains("Quit"));
        std::fs::write(d.card.tmp.join("mode"), "stays").unwrap();
        d.send("right");
        d.sees("Zebra game");
        d.send("a");
        d.wait(|d| starts_of(d).len() == 2);
        let _ = std::fs::remove_file(d.card.tmp.join("quits"));
        d.send("home");
        d.sees("Continue");
        d.send("select");
        d.sees("Now playing");
        d.send("right\na");
        let page = asked_before_quitting(&mut d);
        assert!(page.contains("SD card is full"), "{page}");
        assert_eq!(kinds_of(&d), ["handoff"], "{}", d.log());
        std::fs::write(d.card.tmp.join("writable"), "").unwrap();
        d.send("a");
        d.wait(|d| told(d).lines().last() == Some("resume"));
        // Ended from its own menu now: the shelf, not the game that was wanted then.
        quit_the_game(&mut d);
        d.wait(|d| session_of(d).0 == 2);
        std::thread::sleep(Duration::from_secs(1));
        assert_eq!(starts_of(&d).len(), 2, "{}", d.log());
    }

    /// A core that goes on only in a new process asks for one before it ends: the same game starts again once, told what became
    /// of its moment, and that is no crash and no failed start. Another game's request does nothing.
    #[test]
    fn a_game_that_asks_for_a_new_start_gets_exactly_one() {
        for (word, note) in [("refused", pocket_ui::frozen::REFUSED), ("1", pocket_ui::pause_list::FROM_START_DONE)] {
            let mut d = closing_game(&format!("again-{word}"), "closed", "pcengine");
            std::fs::write(d.card.tmp.join("again"), word).unwrap();
            d.wait(|d| starts_of(d).len() == 2);
            let env = || std::fs::read_to_string(d.card.tmp.join("env")).unwrap_or_default();
            assert!(env().contains(&format!("POCKET_START_OVER={word}\n")) || env().ends_with(&format!("POCKET_START_OVER={word}")), "{}", env());
            assert!(env().contains(note), "{}", env());
            assert!(!d.card.tmp.join("overlapped").exists() && !d.card.tmp.join("pocket-core.again").exists());
            std::thread::sleep(Duration::from_secs(1));
            assert_eq!(starts_of(&d).len(), 2, "{}", d.log());
            // The new one ends like any other.
            std::fs::write(d.card.tmp.join("let-go"), "").unwrap();
            quit_the_game(&mut d);
            d.wait_frame(|f| f.contains("Test game") && !f.contains("Continue") && !f.contains("Quit"));
            std::thread::sleep(Duration::from_millis(500));
            assert_eq!(starts_of(&d).len(), 2);
        }
        let mut d = closing_game("again-foreign", "closed", "pcengine");
        std::fs::write(d.card.tmp.join("pocket-core.again"), "1 1 refused\n").unwrap();
        std::fs::write(d.card.tmp.join("let-go"), "").unwrap();
        quit_the_game(&mut d);
        d.wait(|d| session_of(d).0 == 1);
        std::thread::sleep(Duration::from_secs(1));
        assert_eq!(starts_of(&d).len(), 1, "{}", d.log());
    }

    /// `closed` from a game nobody asked to quit (SELECT + START in the game) and a game killed before the line: both end with
    /// their process, once.
    #[test]
    fn a_game_we_did_not_quit_or_that_died_before_its_line_ends_with_its_process() {
        let mut d = closing_game("closed-unasked", "closed", "pcengine");
        std::fs::write(d.card.tmp.join("by-itself"), "").unwrap();
        d.wait(|d| d.card.tmp.join("said").exists());
        std::thread::sleep(Duration::from_millis(500));
        assert!(lives(starts_of(&d)[0]));
        assert_eq!(session_of(&d).0, 0, "not our Quit: the game runs until its process ends\n{}", d.log());
        std::fs::write(d.card.tmp.join("let-go"), "").unwrap();
        d.wait(|d| session_of(d).0 == 1);
        assert!(!d.log().contains("hand-over received"), "{}", d.log());

        let mut d = closing_game("closed-killed", "killed", "pcengine");
        quit_the_game(&mut d);
        d.wait(|d| session_of(d).0 == 1);
        assert!(!lives(starts_of(&d)[0]) && !d.log().contains("hand-over received"), "{}", d.log());
        d.wait_frame(|f| f.contains("Test game") && !f.contains("Quit"));
        assert_eq!(session_of(&d).0, 1);
    }

    /// New-player walk 2026-11-02: HOME did nothing in Settings. It now leaves for Home from the plain pages, and keeps
    /// out of a page that has something under way (the Updates page while it checks or downloads).
    #[test]
    fn home_in_settings_goes_home_unless_something_is_under_way() {
        let mut d = Driver::new("home-in-settings", true);
        d.sees("Game Boy");
        d.send("start");
        d.sees("Layout");
        // Two levels down: a plain page of a category's list (Look's Cozy extras, its eighth row).
        d.send("down\ndown\ndown\ndown\ndown\ndown\ndown\na");
        d.sees("TV on the cabinet");
        d.send("home");
        let shelf = d.sees("Game Boy");
        assert!(!shelf.contains("TV on the cabinet") && !shelf.contains("Layout"), "HOME leaves Settings for Home: {shelf}");
        // Quick settings are still HOME's on the shelf itself.
        d.send("home");
        d.sees("Brightness");
    }

    /// Without pocket-core installed, the system routes to RetroArch: Kids Mode still cannot start it there.
    #[test]
    fn a_childs_game_routed_to_retroarch_does_not_start() {
        let mut d = kids_card_with_failing_game("kids-routed", |tmp| {
            std::fs::remove_file(tmp.join("pocket-core-stand-in")).unwrap();
            let cfg = tmp.join("es_systems.cfg");
            let text = std::fs::read_to_string(&cfg).unwrap().replace(
                "<extension>.gb .zip</extension>",
                "<extension>.gb .zip</extension><emulators><emulator name=\"retroarch\"><cores><core default=\"true\">gambatte</core></cores></emulator></emulators>");
            std::fs::write(cfg, text).unwrap();
        });
        d.sees("Tobu Tobu Girl");
        d.send("a");
        d.sees("Please ask a grown-up");
        assert!(!d.card.tmp.join("run-game.started").exists(), "{}", d.log());
        assert!(d.log().contains("kids mode: stopped"), "{}", d.log());
    }

    /// Old automatic guesses are retired in Kids Mode too: the next start tries the safe own host again.
    #[test]
    fn an_old_early_crash_does_not_send_a_childs_game_to_retroarch() {
        let mut d = kids_card_with_failing_game("kids-old-fallback", |tmp| {
            let game = tmp.join("gb/Tobu Tobu Girl (World).gb");
            std::fs::write(tmp.join("data/fallback.json"), serde_json::json!([game]).to_string()).unwrap();
        });
        d.sees("Tobu Tobu Girl");
        d.send("a");
        d.wait(|d| d.card.tmp.join("run-game.started").exists());
        assert!(d.log().contains("(emulator pocket-core"), "{}", d.log());
        assert!(!d.log().contains("(emulator retroarch"), "{}", d.log());
        // Retirement is asynchronous; launching the safe player must not wait for a card write.
        d.wait(|d| std::fs::read_to_string(d.card.tmp.join("data/fallback.json")).is_ok_and(|s| s.trim() == "[]"));
        assert_eq!(std::fs::read_to_string(d.card.tmp.join("data/fallback.json")).unwrap().trim(), "[]");
    }

    /// The dialog with Open EmulationStation isn't there in Kids Mode, however it is asked for (a keyboard's Escape comes the
    /// same way as the command pipe's `leave`).
    #[test]
    fn a_child_cannot_open_the_leave_dialog() {
        let mut d = kids_card_with_failing_game("kids-leave", |_| {});
        d.sees("Tobu Tobu Girl");
        d.send("leave");
        let frame = d.frame();
        assert!(!frame.contains("EmulationStation"), "{frame}");
    }

    /// New-player walk 2026-11-02, the first start of 0.2: a parent with no games presses "For a child…". Kids Mode's steps
    /// need games it can start, so they don't come: the look stage says where to set the mode up later, and Finish ends on
    /// the normal shelf, never on a locked, empty one.
    #[test]
    fn a_first_start_for_a_child_with_no_games_never_locks_an_empty_shelf() {
        let mut d = Driver::start("kids-first", false, |tmp, _| {
            std::fs::remove_file(tmp.join("gb/Tobu Tobu Girl (World).gb")).unwrap();
            std::fs::remove_file(tmp.join("segacd/Pocket CD Demo (USA).cue")).unwrap();
        });
        d.sees("Welcome to your Pocket");
        d.send("y");
        d.sees("Kids Mode is set up right after your games");
        // Wi-Fi, and the time zone when it is asked: their rows go on.
        d.first_start_to_games("Add your games");
        d.sees("Kids Mode needs a few games first");
        // I'll add games later, the second row.
        d.send("down\na");
        d.sees("Kids Mode needs games it can start");
        d.send("a");
        // How cozy: A finishes.
        d.sees("How cozy should it be?");
        d.send("a");
        // The normal empty Home with its ways to games, not the child's "No games here yet".
        let shelf = d.sees("No games yet");
        assert!(!shelf.contains("No games here yet"), "the normal shelf: {shelf}");
        let file = d.card.tmp.join("data/kids.json");
        assert!(std::fs::read_to_string(&file).map_or(true, |t| !t.contains("\"on\": true") && !t.contains("\"on\":true")), "Kids Mode stays off");
    }

    /// The first start for a child with games on the card: after "Your games" Kids Mode's own steps take the look's place,
    /// and the setup ends on the child's shelf. B on their first page goes on to the look instead.
    #[test]
    fn a_first_start_for_a_child_sets_up_kids_mode_after_the_games() {
        let mut d = Driver::start("kids-first-games", false, |_, _| {});
        d.sees("Welcome to your Pocket");
        d.send("y");
        d.sees("Kids Mode is set up right after your games");
        d.first_start_to_games("Your games");
        d.sees("Kids Mode is next");
        d.send("a");
        // B goes on to the look, and its hint says so (it said "Back", first-start walk 2026-11-06).
        let intro = d.sees("Set it up for a child");
        assert!(intro.lines().any(|l| l == "Skip") && !intro.lines().any(|l| l == "Back"), "{intro}");
        d.send("b");
        let look = d.sees("How your games stand");
        assert!(look.contains("Settings › System › Kids mode"), "where Kids Mode is later: {look}");
        // B again, as somebody going back would: back to your games, never the shelf (first-start walk 2026-11-06).
        d.send("b");
        d.sees("Found 2 games");
        assert!(d.card.tmp.join("data/setup-step").exists(), "still in the first start");
        // On again: the look (Kids Mode was skipped), how cozy, and A there finishes.
        d.send("a");
        d.sees("How your games stand");
        d.send("a");
        d.sees("How cozy should it be?");
        d.send("a");
        d.sees("Game Boy");
        // Again, all the way: the PIN twice, a game, the colour, the time, the volume, done.
        let mut d = Driver::start("kids-first-games-2", false, |_, _| {});
        d.sees("Welcome to your Pocket");
        d.send("y");
        d.sees("Kids Mode is set up right after your games");
        d.first_start_to_games("Your games");
        d.sees("Kids Mode is next");
        d.send("a");
        d.sees("Set it up for a child");
        d.send("a");
        d.sees("Pick a PIN");
        for _ in 0..4 {
            d.send("a");
        }
        d.sees("Once more");
        for _ in 0..4 {
            d.send("a");
        }
        d.sees("Tobu Tobu Girl");
        // Both Pocket CD Demo (Sega CD) and Tobu Tobu Girl (Game Boy) run in pocket-core now, so Kids Mode asks for at least 2 picks.
        d.send("a");
        d.send("down");
        d.send("a");
        d.send("start");
        d.sees("Blue or Pink?");
        d.send("a");
        d.sees("How long per day?");
        d.send("a");
        d.sees("How loud at most?");
        d.send("a");
        d.send("a");
        let file = d.card.tmp.join("data/kids.json");
        d.wait(|_| std::fs::read_to_string(&file).is_ok_and(|t| t.contains("\"on\": true") || t.contains("\"on\":true")));
        assert!(!d.sees("Pocket CD Demo").contains("Skip tips"));
        d.send("right");
        assert!(!d.sees("Tobu Tobu Girl").contains("Skip tips"));
        assert!(!d.card.tmp.join("data/setup-step").exists(), "the first start is over");
    }

    /// Kids Mode on an empty card, with the real buttons' way through: the child's shelf says so; a grown-up holds SELECT and
    /// START, enters the PIN, goes to Games, is sent to Add games and comes back; turning the mode off brings the normal shelf.
    #[test]
    fn kids_mode_with_no_games_goes_to_add_games_and_back_and_turns_off() {
        let mut d = Driver::start("kids", true, |tmp, _| {
            std::fs::remove_file(tmp.join("gb/Tobu Tobu Girl (World).gb")).unwrap();
            std::fs::remove_file(tmp.join("segacd/Pocket CD Demo (USA).cue")).unwrap();
            std::fs::write(tmp.join("data/kids.json"), r#"{"on":true,"pin":"0000","games":[],"theme":"pink","minutes":45}"#).unwrap();
        });
        d.sees("No games here yet");
        // Nothing of the normal shelf reaches a child.
        d.send("start");
        d.send("home");
        d.sees("No games here yet");
        d.send("holddown");
        d.sees("Enter your PIN");
        d.send("holdup");
        for _ in 0..4 {
            d.send("a");
        }
        d.sees("30 more minutes today");
        d.send("down");
        d.send("down");
        d.send("a");
        d.sees("No games to pick yet");
        d.send("a");
        let add = d.sees("Add your games");
        assert!(!add.contains("No games to pick yet"), "{add}");
        d.send("b");
        d.sees("No games to pick yet");
        d.send("start");
        d.sees("30 more minutes today");
        for _ in 0..5 {
            d.send("down");
        }
        d.send("a");
        let file = d.card.tmp.join("data/kids.json");
        d.wait(|_| std::fs::read_to_string(&file).is_ok_and(|t| t.contains("\"on\": false") || t.contains("\"on\":false")));
        // The card has no games: the normal shelf's empty page, not the child's.
        let shelf = d.sees("No games yet");
        assert!(!shelf.contains("No games here yet"), "{shelf}");
    }

    #[test]
    fn changing_case_stickers_refreshes_the_standing_shelf_spine_in_the_same_list() {
        let mut ui = Driver::start("live-case-stickers", true, |tmp, cmd| {
            let data = tmp.join("data");
            std::fs::write(tmp.join("gb/Zeta (World).gb"), b"").unwrap();
            std::fs::write(data.join("settings.json"), r#"{"onboarded":true,"seen_version":"9.9.9","motion":"off","art":"off","theme":"shelf","details_page":true}"#).unwrap();
            std::fs::write(data.join("curator.json"), r#"{"lens":false,"echoes":false,"stickers":false,"history":false}"#).unwrap();
            cmd.env("POCKETUI_SNAPSHOT_SIZE", "1240x1080");
        });
        // Keep the first game standing rather than lifted: select the second game before comparing its neighbour.
        ui.sees("Game Boy");
        ui.send("a\ndown");
        ui.sees("Zeta");
        let spine_pixels = |ui: &mut Driver| {
            let mut decoded = None;
            ui.wait(|d| {
                // frame() observes creation of the output file; compression may still be writing it. Wait only
                // for a complete PNG, never for particular colours (which would hide a stale-cache failure).
                decoded = (|| {
                    let mut reader = png::Decoder::new(std::fs::File::open(d.card.tmp.join("frame.png")).ok()?).read_info().ok()?;
                    let mut pixels = vec![0; reader.output_buffer_size()];
                    let info = reader.next_frame(&mut pixels).ok()?;
                    reader.finish().ok()?;
                    Some((info, pixels))
                })();
                decoded.is_some()
            });
            let (info, pixels) = decoded.unwrap();
            assert_eq!(info.color_type, png::ColorType::Rgb);
            assert_eq!((info.width, info.height), (1240, 1080));
            let x = pocket_ui::palette::MARGIN as usize;
            // The first GB spine occupies x=72..132 at this canvas size; neither the selected second spine nor
            // the large front/title above the row enters this rectangle. Compare actual rendered row/tile pixels.
            (540..968).flat_map(|y| pixels[(y * 1240 + x) * 3..(y * 1240 + x + 60) * 3].iter().copied()).collect::<Vec<_>>()
        };
        let before = spine_pixels(&mut ui);
        for on in [true, false] {
            ui.send("up");
            ui.sticker_sheet();
            ui.send("a"); // Completed on/off; no restart and no navigation out of the system's list.
            ui.wait(|d| {
                let value: serde_json::Value = std::fs::read_to_string(d.card.tmp.join("data/library.json"))
                    .ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default();
                value["games"].as_object().is_some_and(|games| {
                    games.iter().find(|(path, _)| path.ends_with("Tobu Tobu Girl (World).gb"))
                        .is_some_and(|(_, g)| g["case"]["completed"].as_bool().unwrap_or(false)) == on
                })
            });
            ui.send("b\nb\nb\ndown");
            ui.sees("Details");
            let after = spine_pixels(&mut ui);
            if on {
                assert!(after != before, "adding a sticker must change the already-cached standing spine");
            } else {
                assert!(after == before, "removing it must restore that same spine without leaving the list");
            }
        }
    }

    #[test]
    fn sticker_save_errors_reach_the_shelf_after_the_sheet_is_closed() {
        let mut ui = Driver::start("case-sticker-save-error", true, |tmp, _| {
            let data = tmp.join("data");
            std::fs::write(data.join("settings.json"), r#"{"onboarded":true,"seen_version":"9.9.9","motion":"off","art":"off","theme":"shelf","details_page":true}"#).unwrap();
            std::fs::write(data.join("curator.json"), r#"{"lens":false,"echoes":false,"stickers":false,"history":false}"#).unwrap();
            // Atomic replacement cannot rename a file over this directory: deterministic SD-write failure.
            std::fs::create_dir(data.join("library.json")).unwrap();
        });
        ui.sees("Game Boy");
        ui.send("a");
        ui.sees("Details");
        ui.sticker_sheet();
        ui.send("a\nb\nb\nb");
        // The shelf is back with the error still on it. While the notice is up it owns A and B, so the game's bar (Y Star,
        // A Play) gives way (0.8.2: "Press A to close." stood over "A Play"); B closes the notice and the bar is back.
        let mut text = String::new();
        ui.wait(|d| {
            text = d.frame();
            text.contains("Could not save: is the SD card full?")
        });
        assert!(!text.lines().any(|l| l == "Star" || l == "Play"), "no hint bar under the notice: {text}");
        ui.send("b");
        ui.wait(|d| {
            text = d.frame();
            !text.contains("Could not save") && text.contains("Star")
        });
    }

    #[test]
    fn select_on_an_unclean_shutdown_explains_the_restart_and_b_returns_to_the_notice() {
        let mut ui = Driver::start("shutdown-manual", true, |tmp, _| {
            pocket_ui::crash::record_unclean(&tmp.join("data"), 100, 90, &[], None);
        });
        let notice = ui.sees("shut down unexpectedly");
        assert!(notice.contains("More about this"), "{notice}");
        ui.send("select");
        let page = ui.wait_frame(|t| t.lines().any(|line| line == "Manual"));
        let words = page.split_whitespace().collect::<Vec<_>>().join(" ");
        assert!(words.contains("Unexpected shutdowns and crashes") && words.contains("restart pocket-ui"), "{words}");
        assert!(!words.contains("Known limits"), "{words}");
        ui.send("b");
        assert!(ui.sees("More about this").contains("shut down unexpectedly"));
    }

    /// 0.9 (A2 + A7): every notice leads on, not only the ones written for it. "Your system list can't be read; using
    /// defaults. See Settings › Games › Game check." (`App::warn`, at the start) gets its own hint bar from the one
    /// table (`notice::lead_for`): A to Game check, SELECT the manual's Game check page, B away; B in the manual comes
    /// back to the card; a tap on the bar's A key (bottom right, A is last) is A. Red before: the card only said "Press
    /// A to close.", A only closed it, and a tap anywhere closed it.
    #[test]
    fn a_warning_leads_to_its_page_and_select_to_the_manual() {
        let mut ui = Driver::start("warn-leads", true, |tmp, cmd| {
            std::fs::remove_file(tmp.join("es_systems.cfg")).unwrap();
            cmd.env("POCKETUI_BUILT_IN_ROMS", tmp);
        });
        let card = ui.sees("can't be read");
        assert!(card.contains("Game check"), "{card}");
        for key in ["Check closely", "More about this", "Close"] {
            assert!(card.lines().any(|l| l == key), "the notice's bar has {key}: {card}");
        }
        assert!(!card.contains("Press A to close"), "the keys are the bar's, not a line of the card: {card}");
        // SELECT: the manual's Game check page; B back to the card, still up.
        ui.send("select");
        ui.wait(|d| {
            d.frame();
            d.log().contains("notice: SELECT opens the manual at game-check")
        });
        ui.send("b");
        let back = ui.sees("can't be read");
        assert!(back.lines().any(|l| l == "Check closely"), "the card is back with its keys: {back}");
        // A tap on the bar's A key (the last, at the bottom right): Game check.
        ui.send("tap 0.93 0.95");
        ui.wait(|d| {
            d.frame();
            d.log().contains("notice: A goes to GameCheckAll")
        });
        // The key the finger found is A's own (the face button A is, `CONFIRM`), not a tap that only closed the card.
        assert!(ui.log().contains("notice: a tap on its key East"), "{}", ui.log());
        ui.wait(|d| {
            d.frame();
            std::fs::read_to_string(d.card.tmp.join("ui.status")).unwrap_or_default().contains("place=settings:")
        });
    }

    /// The quick settings and the power menu paint over a notice, but the notice took A and B first. B
    /// closed the hidden notice instead of the panel, A on the power menu's Sleep only closed the notice (under the
    /// update notice A opened Updates). Missed before: the notice journeys never opened anything over a notice. Now the
    /// panel and the menu keep their own A and B, and the notice is still up when they close.
    #[test]
    fn quick_settings_and_the_power_menu_over_a_notice_keep_their_a_and_b() {
        let mut ui = Driver::start("notice-under-quick", true, |tmp, _| {
            let data = tmp.join("data");
            std::fs::write(data.join("settings.json"), r#"{"onboarded":true,"seen_version":"9.9.9","motion":"off","art":"off","theme":"shelf","details_page":true}"#).unwrap();
            std::fs::write(data.join("curator.json"), r#"{"lens":false,"echoes":false,"stickers":false,"history":false}"#).unwrap();
            // Atomic replacement cannot rename a file over this directory: a sure "Could not save" notice.
            std::fs::create_dir(data.join("library.json")).unwrap();
        });
        ui.sees("Game Boy");
        ui.send("a");
        ui.sees("Details");
        ui.sticker_sheet();
        ui.send("a\nb\nb\nb");
        ui.sees("Could not save: is the SD card full?");
        // HOME: the quick settings over the notice. Up wraps to Power…, A opens the power menu.
        ui.send("home");
        let panel = ui.sees("Brightness");
        assert!(!panel.contains("Could not save") && !panel.lines().any(|l| l == "More about this"), "the notice waits behind the panel: {panel}");
        // The menu's entries are lines of their own ("Power…"'s note under the panel names them in a sentence).
        let entry = |f: &str, e: &str| f.lines().any(|l| l == e);
        ui.send("up");
        ui.sees("Sleep, Restart, Power off");
        ui.send("a");
        let mut menu = String::new();
        ui.wait(|d| {
            menu = d.frame();
            entry(&menu, "Power off") && !menu.contains("Brightness")
        });
        assert!(entry(&menu, "Sleep"), "A on Power… opens the power menu: {menu}");
        assert!(!menu.lines().any(|l| l == "More about this" || l == "See what takes space"), "no notice key over the menu that owns A: {menu}");
        // B back to the panel, B closes the panel: the notice is still there, unread presses never reached it.
        ui.send("b");
        ui.wait(|d| {
            let f = d.frame();
            f.contains("Brightness") && !entry(&f, "Power off")
        });
        ui.send("b");
        let mut text = String::new();
        ui.wait(|d| {
            text = d.frame();
            !text.contains("Brightness") && text.contains("Could not save: is the SD card full?")
        });
        // Now B is the notice's again.
        ui.send("b");
        ui.wait(|d| {
            text = d.frame();
            !text.contains("Could not save") && text.contains("Star")
        });
    }

    /// First-start walk 2026-11-06, on a clock nobody set (UTC, no Wi-Fi region): the time zone came up every time the
    /// Wi-Fi stage was left, also after Skip (three times in one first start), and Wi-Fi opened from the phone page
    /// ("Connect to Wi-Fi first") led on to "Your games" instead of back to the phone page.
    #[test]
    fn the_time_zone_is_asked_once_and_wifi_from_the_phone_page_leads_back_to_it() {
        let mut ui = Driver::start("first-start-zone-once-phone", false, |tmp, cmd| {
            wifi_programs(tmp, cmd);
            // No country from the Wi-Fi chip either: nothing to guess from.
            executable(&tmp.join("bin/iw"), "#!/bin/sh\necho 'global'\necho 'country 00: DFS-UNSET'\n");
            cmd.env("POCKETUI_MOCK_ZONE", "UTC");
        });
        ui.sees("Welcome to your Pocket");
        ui.send("a");
        ui.sees("Neighbour");
        // Offline: the time zone is asked, and kept as it is (Keep UTC, its first row).
        ui.wifi_continue();
        ui.sees("More in Settings › System › Advanced › Time.");
        ui.send("a");
        ui.sees("Your games");
        // B back to Wi-Fi and on offline again: straight to your games.
        ui.send("b");
        ui.sees("Neighbour");
        ui.wifi_continue();
        let games = ui.sees("Your games");
        assert!(!games.contains("More in Settings › System › Advanced › Time"), "{games}");
        // Add more…, Y: the phone page without Wi-Fi, whose A opens the Wi-Fi page.
        ui.send("down\na");
        ui.sees("One folder per system");
        ui.send("y");
        ui.sees("Connect to Wi-Fi first");
        ui.send("a");
        ui.sees("Neighbour");
        ui.send("a");
        ui.sees("Password for Wifi");
        ui.send(&("right\n".to_string() + &"a\n".repeat(8) + "start"));
        ui.sees("Connected to Wifi");
        // On by itself, past the time zone (asked once already) and back to the phone page, now with an address.
        let phone = ui.sees("Send from your phone");
        assert!(!phone.contains("Connect to Wi-Fi first"), "{phone}");
        std::thread::sleep(Duration::from_millis(300));
        let still = ui.frame();
        assert!(still.contains("Send from your phone") && !still.contains("More in Settings › System › Advanced › Time"), "{still}");
    }

    /// First-start walk 2026-11-06: Down on the welcome did nothing (and then Right changed the language), Back was in no
    /// hint, and L1 on the time zone skipped its Wi-Fi page.
    #[test]
    fn the_first_start_says_back_and_the_welcome_reaches_text_size() {
        let mut ui = Driver::start("first-start-l1", false, |tmp, cmd| {
            let bin = tmp.join("bin");
            std::fs::create_dir_all(&bin).unwrap();
            executable(&bin.join("iw"), "#!/bin/sh\necho 'global'\necho 'country 00: DFS-UNSET'\n");
            cmd.env("PATH", format!("{}:{}", bin.display(), std::env::var("PATH").unwrap_or_default()));
            cmd.env("POCKETUI_MOCK_ZONE", "UTC");
        });
        let welcome = ui.sees("Welcome to your Pocket");
        assert!(!welcome.lines().any(|l| l == "L1"), "nothing before the welcome: {welcome}");
        ui.send("down\nright");
        let on = ui.sees("Aa  Large");
        assert!(on.contains("English"), "the language stays: {on}");
        ui.send("left\nup\na");
        // One scheme (2026-11-07): Continue offline is the Wi-Fi page's last row, B goes back, and the bar says so.
        let wifi = ui.sees("Continue offline");
        assert!(wifi.lines().any(|l| l == "Back"), "{wifi}");
        ui.send("b");
        ui.sees("Welcome to your Pocket");
        ui.send("a");
        ui.wifi_continue();
        ui.sees("More in Settings › System › Advanced › Time.");
        ui.send("l1");
        ui.sees("Continue offline");
    }

    /// First-start walk 2026-11-06: games sent from the phone during the first start were counted on "Your games", but
    /// the look after it said "Shown with sample games until yours are here" and showed sample games.
    #[test]
    fn games_that_arrive_during_the_first_start_stand_in_the_look() {
        let mut d = Driver::start("first-start-games-arrive", false, |tmp, _| {
            std::fs::remove_file(tmp.join("gb/Tobu Tobu Girl (World).gb")).unwrap();
            std::fs::remove_file(tmp.join("segacd/Pocket CD Demo (USA).cue")).unwrap();
        });
        d.sees("Welcome to your Pocket");
        d.first_start_to_games("Add your games");
        // A game arrives while the page is up, as the phone page puts it there; Add games… and back counts again.
        std::fs::write(d.card.tmp.join("gb/Tobu Tobu Girl (World).gb"), "x").unwrap();
        d.send("a");
        d.sees("One folder per system");
        d.send("b");
        d.sees("Found 1 game");
        d.send("a");
        let look = d.sees("How your games stand");
        assert!(look.contains("with your own games"), "{look}");
        assert!(!look.contains("sample games"), "{look}");
    }

    /// First-start walk 2026-11-06: games sent during the first start were greeted on the first shelf with "2 new
    /// games. Settings › Games › Game check looks them over.": the player had just sent them, and knows no Game check.
    #[test]
    fn games_sent_during_the_first_start_get_no_toast_on_the_first_shelf() {
        let mut ui = Driver::start("first-start-no-toast", false, |tmp, _| {
            std::fs::remove_file(tmp.join("gb/Tobu Tobu Girl (World).gb")).unwrap();
            std::fs::remove_file(tmp.join("segacd/Pocket CD Demo (USA).cue")).unwrap();
        });
        ui.sees("Welcome to your Pocket");
        ui.first_start_to_games("Add your games");
        std::fs::write(ui.card.tmp.join("gb/Tobu Tobu Girl (World).gb"), "x").unwrap();
        ui.send("a");
        ui.sees("One folder per system");
        ui.send("b");
        ui.sees("Found 1 game");
        ui.send("a");
        ui.sees("How your games stand");
        ui.send("a");
        ui.sees("How cozy should it be?");
        ui.send("a");
        ui.sees("Game Boy");
        for _ in 0..10 {
            let shelf = ui.frame();
            assert!(!shelf.contains("new game") && !shelf.contains("Game check"), "{shelf}");
            std::thread::sleep(Duration::from_millis(100));
        }
    }

    #[test]
    fn easy_start_saves_the_four_choices_without_resetting_the_style() {
        let mut ui = Driver::start("first-easy", false, |tmp, _| {
            std::fs::write(tmp.join("data/settings.json"),
                r#"{"onboarded":false,"theme":"split","animations":"cozy","forget_where_quit":true,"appearance":"light"}"#).unwrap();
        });
        ui.sees("Welcome to your Pocket");
        ui.first_start_to_games("Found ");
        ui.send("a");
        ui.sees("Easy + Quick");
        ui.send("x");
        ui.wait(|d| settings_json(d)["onboarded"] == true);
        let saved = settings_json(&ui);
        assert_eq!(saved["theme"], "big");
        assert_eq!(saved["animations"], "quick");
        assert_eq!(saved["on_start"], "continue");
        assert_ne!(saved["forget_where_quit"], true);
        assert_eq!(saved["appearance"], "light");
    }

    #[test]
    fn fresh_card_through_setup_to_a_visible_game() {
        let mut ui = Driver::new("first-start", false);
        let first = ui.frame();
        assert!(first.contains("Welcome to your Pocket"), "first start should explain setup: {first}");
        // The language, Wi-Fi left by its Continue row (and the time zone when it is asked), Your games: Continue, the look:
        // Continue, how cozy: Finish.
        ui.first_start_to_games("Your games");
        // Each console with its name, not only a picture (first-start walk 2026-11-06: Game Gear, Master System).
        let found = ui.sees("Found 2 games");
        assert!(found.contains("Game Boy"), "{found}");
        ui.send("a");
        // The style is a row of the look, with Retro among its choices (2026-11-07: shown, not behind a key).
        let look = ui.sees("How your games stand");
        assert!(look.lines().any(|l| l == "Style") && look.lines().any(|l| l == "Retro"), "{look}");
        ui.send("a");
        // How cozy names its three levels; A takes Cozy, as pocket-ui ships, and the shelf is next.
        let cozy = ui.sees("How cozy should it be?");
        assert!(["Plain", "Cozy", "Everything"].iter().all(|l| cozy.lines().any(|x| x == *l)), "{cozy}");
        ui.send("a");
        // First start now defaults to Cabinet, which opens directly onto the Game Boy shelf with its game selected.
        let text = ui.sees("Tobu Tobu Girl");
        assert!(text.contains("Game Boy"), "{text}");
        assert!(!text.contains("Ghost") && !text.contains("README"), "{text}");
        assert_eq!(settings_json(&ui)["theme"], "cabinet");
        ui.sees("Skip tips");
        ui.send("x");
        ui.sees("Set status and stars");
        ui.send("y");
        ui.wait_frame(|f| f.contains("Not started") && !f.contains("Skip tips"));
        ui.send("b");
        ui.sees("Options and emulator");
        ui.send("start");
        ui.sees("All set!");
        ui.wait_frame(|f| f.contains("Runs on") && !f.contains("All set!"));
        ui.send("b");
        assert!(!ui.sees("Tobu Tobu Girl").contains("Skip tips"));
    }

    /// A cold first start on an empty card in a handheld without Wi-Fi (the R36S: no Wi-Fi step, the clock set by hand):
    /// by the pad alone through every step to a shelf that says it has no games and what to do, its A, X and START each
    /// opening a page with a way back; the next start (a reboot) goes straight to that shelf.
    #[test]
    fn a_cold_first_start_on_an_empty_card_without_wifi_ends_on_a_usable_shelf_and_comes_once() {
        {
            let device = "r36s";
            let prepare = |tmp: &Path, cmd: &mut Command| {
                // An empty card: the console folders and nothing in them. No network interface at all on the R36S.
                std::fs::remove_file(tmp.join("gb/Tobu Tobu Girl (World).gb")).unwrap();
                std::fs::remove_file(tmp.join("segacd/Pocket CD Demo (USA).cue")).unwrap();
                std::fs::remove_file(tmp.join("segacd/Pocket CD Demo (USA).bin")).unwrap();
                std::fs::create_dir_all(tmp.join("net")).unwrap();
                // The Wi-Fi region as a card without Wi-Fi has it (none set), not the test machine's: a country of several
                // zones would ask for one.
                std::fs::create_dir_all(tmp.join("bin")).unwrap();
                executable(&tmp.join("bin/iw"), "#!/bin/sh\necho 'global'\necho 'country 00: DFS-UNSET'\n");
                cmd.env("POCKETUI_DEVICE", device).env("POCKETUI_NET_CLASS", tmp.join("net"))
                    .env("PATH", format!("{}:{}", tmp.join("bin").display(), std::env::var("PATH").unwrap_or_default()));
            };
            let again = |tmp: &Path, cmd: &mut Command| {
                cmd.env("POCKETUI_DEVICE", device).env("POCKETUI_NET_CLASS", tmp.join("net"))
                    .env("PATH", format!("{}:{}", tmp.join("bin").display(), std::env::var("PATH").unwrap_or_default()));
            };
            let mut ui = Driver::start(&format!("cold-{device}"), false, prepare);
            assert!(!ui.card.tmp.join("data/settings.json").exists(), "{device}: a card that never ran pocket-ui");
            ui.sees("Welcome to your Pocket");
            ui.send("a");
            // No Wi-Fi: no Wi-Fi step, the clock comes next and says why it asks; its first row (Looks right) is the
            // clock it found.
            let next = ui.wait_frame(|f| (f.contains("Time zone") && !f.contains("Looking at your time zone")) || f.lines().any(|l| l == "Wi-Fi"));
            assert!(!next.lines().any(|l| l == "Wi-Fi"), "{device}: a Wi-Fi step on a handheld with no Wi-Fi: {next}");
            assert!(next.contains("No Wi-Fi here"), "{device}: the clock page says why it asks: {next}");
            ui.send("a");
            let games = ui.sees("I'll add games later");
            assert!(games.contains("Add games"), "{device}: an empty card is offered the way to add games: {games}");
            ui.send("down\na");
            ui.sees("How your games stand");
            ui.send("a");
            ui.sees("How cozy should it be?");
            ui.send("a");
            // The shelf: no blank page, it says there are no games and what to do.
            let shelf = ui.sees("No games yet");
            assert!(shelf.contains("Add games"), "{device}: the empty shelf names the way to add games: {shelf}");
            assert!(status_of(&ui).contains("\tplace=shelf:"), "{device}: {}", status_of(&ui));
            // The choices are kept as the shelf comes: a power cut now doesn't bring the first start back.
            let settings = ui.card.tmp.join("data/settings.json");
            test_clock::wait_for(|| std::fs::read_to_string(&settings).unwrap_or_default().contains("\"onboarded\": true"), Duration::from_secs(5),
                &format!("{device}: the finished first start kept in settings.json, for the next start"));
            // A, X and START as the shelf offers them, and the starter pack beside Add games, each open a page with its way
            // back (B), never a dead end.
            for (key, opens) in [("a", "One folder per system"), ("x", "One folder per system"), ("right\na", "Starter pack"), ("start", "place=settings:")] {
                ui.send(key);
                // Without a network the starter pack says so (once it has looked at the card's folders); START opens
                // Settings on a category of its own (the status names the page), its rows and the keys to the others.
                ui.wait(|d| {
                    let page = d.frame();
                    let on_settings = status_of(d).contains(opens) && ["L1", "R1", "Back"].iter().all(|k| page.lines().any(|l| l == *k))
                        && page.lines().filter(|l| !l.starts_with('‹')).count() > 8;
                    (page.contains(opens) || on_settings) && (key != "right\na" || page.contains("Needs a network"))
                });
                let page = ui.frame();
                assert!(!page.contains("No games yet"), "{device}: {key} on the empty shelf opened nothing: {page}");
                ui.send("b");
                ui.sees("No games yet");
            }
            // The next start: the shelf, never the first start's welcome on the way.
            ui.restart(again);
            let next_boot = ui.wait_frame(|f| f.contains("No games yet") || f.contains("Welcome to your Pocket"));
            assert!(!next_boot.contains("Welcome to your Pocket"), "{device}: the first start came back: {next_boot}");
            assert!(next_boot.contains("Add games"), "{device}: {next_boot}");
            assert!(status_of(&ui).contains("\tplace=shelf:"), "{device}: the next start opens on the shelf: {}", status_of(&ui));
        }
    }

    /// H700 0.2.0 shipped slow GBA with mGBA. Fresh games must launch the lighter bundled gpSP;
    /// an existing mGBA Continue must keep its owner. Real fps/audio remain a device release check.
    #[test]
    fn h700_fresh_gba_uses_gpsp_and_an_old_continue_keeps_mgba() {
        for (suffix, expected) in [(None, "gpsp"), (Some(".pstate.auto"), "mgba")] {
            let mut ui = Driver::start("h700-default-core", true, |tmp, cmd| {
                let folder = tmp.join("gba");
                std::fs::create_dir(&folder).unwrap();
                std::fs::write(folder.join("Clock Demo.gba"), vec![0u8; 32768]).unwrap();
                std::fs::write(tmp.join("es_systems.cfg"), format!("<systemList><system><name>gba</name><fullname>Game Boy Advance</fullname><path>{}</path><extension>.gba</extension><command>true</command><emulators><emulator name=\"retroarch\"><cores><core default=\"true\">mgba</core></cores></emulator></emulators></system></systemList>", folder.display())).unwrap();
                std::fs::write(tmp.join("host"), "").unwrap();
                std::fs::write(tmp.join("gpsp_libretro.so"), "bundled core").unwrap();
                std::fs::write(tmp.join("data/controls-card-seen"), "gba\n").unwrap();
                let states = tmp.join("states/gba");
                std::fs::create_dir_all(&states).unwrap();
                if let Some(suffix) = suffix {
                    std::fs::write(states.join(format!("Clock Demo{suffix}")), b"old mGBA moment retained").unwrap();
                }
                cmd.env("POCKETUI_DEVICE", "rg35xx-plus").env("POCKETUI_HOST_BIN", tmp.join("host"))
                    .env("POCKETUI_GBA_CORE", tmp.join("gpsp_libretro.so")).env("POCKETUI_STATES", tmp.join("states"));
            });
            ui.sees("Game Boy Advance");
            ui.send("a");
            ui.sees("Clock Demo");
            ui.send("a");
            ui.wait(|d| d.card.tmp.join("run-game.started").exists());
            assert!(ui.log().contains(&format!("(emulator pocket-core, core {expected})")), "{}", ui.log());
            if let Some(suffix) = suffix {
                assert_eq!(std::fs::read(ui.card.tmp.join(format!("states/gba/Clock Demo{suffix}"))).unwrap(), b"old mGBA moment retained");
            }
        }
    }

    /// A pocket-ui card's host for a journey (`tests/common/hosts.rs` has the same five): PaperPlaneOS, BaseOS and dArkOS name
    /// themselves, `brick-card` is a TrimUI Brick on pocket-ui's own card, `linux` names no host.
    #[cfg(feature = "brick")]
    fn on_host(cmd: &mut Command, host: &str) {
        for key in ["POCKETUI_HOST", "POCKETUI_BRICK_CARD", "POCKETUI_BRICK_STANDALONE", "POCKETUI_PAPERPLANE_NO_GAMES", "POCKETUI_SWAY_IPC", "POCKETUI_POCKET_GRAB"] {
            cmd.env_remove(key);
        }
        cmd.env("POCKETUI_DEVICE", if host == "brick-card" { "brick" } else { "rg35xx-sp" });
        match host {
            "brick-card" => { cmd.env("POCKETUI_BRICK_STANDALONE", "1"); }
            "linux" => {}
            host => { cmd.env("POCKETUI_HOST", host); }
        }
    }

    /// pocket-fb's socket: answers every request, and writes a picture of four known pixels for `pocket_grab`.
    #[cfg(feature = "brick")]
    fn screen_bridge(socket: &Path) -> std::sync::Arc<std::sync::atomic::AtomicUsize> {
        use std::io::Read;
        let grabs = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let listener = std::os::unix::net::UnixListener::bind(socket).unwrap();
        let counted = grabs.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let (Ok(mut stream), counted) = (stream, counted.clone()) else { return };
                std::thread::spawn(move || {
                    let mut head = [0; 14];
                    while stream.read_exact(&mut head).is_ok() {
                        let mut body = vec![0; u32::from_ne_bytes(head[6..10].try_into().unwrap()) as usize];
                        if stream.read_exact(&mut body).is_err() { return; }
                        if let Some(file) = String::from_utf8_lossy(&body).strip_prefix("pocket_grab ") {
                            let mut picture = png::Encoder::new(std::fs::File::create(file).unwrap(), 2, 2);
                            picture.set_color(png::ColorType::Rgb);
                            picture.write_header().unwrap().write_image_data(&SCREEN).unwrap();
                            counted.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                        }
                        let reply = br#"[{"success":true}]"#;
                        let mut message = b"i3-ipc".to_vec();
                        message.extend_from_slice(&(reply.len() as u32).to_ne_bytes());
                        message.extend_from_slice(&head[10..14]);
                        message.extend_from_slice(reply);
                        if stream.write_all(&message).is_err() { return; }
                    }
                });
            }
        });
        grabs
    }

    #[cfg(feature = "brick")]
    const SCREEN: [u8; 12] = [255, 0, 0, 0, 255, 0, 0, 0, 255, 9, 8, 7];

    /// The pictures in the folder HOME + A fills outside a game.
    #[cfg(feature = "brick")]
    fn ui_shots(ui: &Driver) -> Vec<PathBuf> {
        let Ok(dir) = std::fs::read_dir(ui.card.tmp.join("shots/pocket-ui")) else { return Vec::new() };
        dir.map(|e| e.unwrap().path()).filter(|p| p.extension().is_some_and(|x| x == "png")).collect()
    }

    #[cfg(feature = "brick")]
    fn shelf_on(host: &str, settings: &str, kids: bool) -> (Driver, std::sync::Arc<std::sync::atomic::AtomicUsize>) {
        let mut grabs = None;
        let ui = Driver::start("home-a", true, |tmp, cmd| {
            on_host(cmd, host);
            if !settings.is_empty() { std::fs::write(tmp.join("data/settings.json"), settings).unwrap(); }
            if kids {
                let game = tmp.join("gb/Tobu Tobu Girl (World).gb");
                std::fs::write(tmp.join("data/kids.json"), serde_json::json!({"on": true, "pin": "0000", "games": [game], "theme": "pink", "minutes": 45}).to_string()).unwrap();
            }
            let socket = tmp.join("screen.sock");
            grabs = Some(screen_bridge(&socket));
            // Any `grim` here would be the wrong way to the screen on these cards; elsewhere HOME + A must not ask for one.
            let bin = tmp.join("bin");
            std::fs::create_dir(&bin).unwrap();
            executable(&bin.join("grim"), "#!/bin/sh\nexit 1\n");
            // A player and its core, so that A has a game to start.
            std::fs::write(tmp.join("host"), "").unwrap();
            std::fs::write(tmp.join("gambatte_libretro.so"), "core").unwrap();
            cmd.env("POCKETUI_HOST_BIN", tmp.join("host")).env("POCKETUI_CORES", tmp).env("POCKETUI_STATES", tmp.join("states"));
            cmd.env("SWAYSOCK", socket).env("POCKETUI_SCREENSHOTS", tmp.join("shots"))
                .env("PATH", format!("{}:{}", bin.display(), std::env::var("PATH").unwrap()));
        });
        (ui, grabs.unwrap())
    }

    /// HOME + A on the shelf, as the pad sends it (HOME down, A down, A up, HOME up): one picture of the screen on every card
    /// of our own, no game started by the A and no quick settings opened by HOME. A alone and HOME alone still do their own.
    #[cfg(feature = "brick")]
    #[test]
    fn home_and_a_on_the_shelf_take_one_picture_and_nothing_else() {
        use std::sync::atomic::Ordering;
        for (host, layout, a) in [
            ("paperplane", "", "a"), ("baseos", "", "a"), ("brick-card", "", "a"),
            // The button printed A is B's role in the other Button layout.
            ("paperplane", r#","button_layout":"xbox""#, "b"),
        ] {
            let at = format!("{host} {layout}");
            let settings = format!(r#"{{"onboarded":true,"seen_version":"9.9.9","theme":"shelf","motion":"off","art":"off"{layout}}}"#);
            let (mut ui, grabs) = shelf_on(host, &settings, false);
            ui.sees("Game Boy");
            // Into the list, where A starts a game.
            ui.send("a");
            let list = ui.sees("Tobu Tobu Girl");
            for shot in 1..=2 {
                let before = ui.log().matches("screenshot: saved ").count();
                ui.send(&format!("tbtn 0 home down\ntbtn 0 {a} down\ntbtn 0 {a} up\ntbtn 0 home up"));
                ui.wait(|d| d.log().matches("screenshot: saved ").count() > before);
                ui.sees("Screenshot saved");
                assert_eq!(grabs.load(Ordering::SeqCst), shot, "{at}: one picture each time");
            }
            let shots = ui_shots(&ui);
            assert_eq!(shots.len(), 2, "{at}: {shots:?}");
            for shot in &shots {
                let picture = pocket_ui::image::load_png(shot).unwrap();
                assert_eq!((picture.w, picture.h), (2, 2), "{at}");
                assert_eq!(picture.px.iter().map(|p| p & 0xffffff).collect::<Vec<_>>(), [0xff0000, 0x00ff00, 0x0000ff, 0x090807], "{at}");
            }
            let after = ui.frame();
            assert!(after.contains("Tobu Tobu Girl") && !after.contains("Brightness"), "{at}: still in the list, no quick settings\nbefore: {list}\nafter: {after}");
            assert!(!ui.log().contains("test game pid") && !ui.log().contains("launch gb "), "{at}: {}", ui.log());
            // HOME alone opens the quick settings, A alone starts the game.
            ui.send("tbtn 0 home down\ntbtn 0 home up");
            ui.sees("Brightness");
            ui.send("tbtn 0 home down\ntbtn 0 home up");
            ui.wait_frame(|f| !f.contains("Brightness"));
            ui.send("tbtn 0 a down\ntbtn 0 a up");
            ui.wait(|d| d.log().contains("test game pid"));
            assert_eq!(grabs.load(Ordering::SeqCst), 2, "{at}");
        }
    }

    /// Where another system owns the screen, and in Kids Mode, HOME + A takes no picture: A does what it does alone.
    #[cfg(feature = "brick")]
    #[test]
    fn home_and_a_stay_a_plain_a_in_kids_mode_and_on_other_systems() {
        for (host, kids) in [("linux", false), ("darkos", false), ("paperplane", true), ("brick-card", true)] {
            let (mut ui, grabs) = shelf_on(host, "", kids);
            if !kids {
                ui.sees("Game Boy");
                ui.send("a");
            }
            ui.sees("Tobu Tobu Girl");
            ui.send("tbtn 0 home down\ntbtn 0 a down\ntbtn 0 a up\ntbtn 0 home up");
            ui.wait(|d| d.log().contains("test game pid"));
            assert_eq!(grabs.load(std::sync::atomic::Ordering::SeqCst), 0, "{host}");
            assert!(ui_shots(&ui).is_empty(), "{host}");
        }
    }

    /// A port in the card's `ports` folder, with PaperPlaneOS's own list of systems or one that names Ports and Game Boy.
    #[cfg(feature = "brick")]
    fn ports_card(tmp: &Path, own_list: bool) -> PathBuf {
        let ports = tmp.join("ports");
        std::fs::create_dir(&ports).unwrap();
        let port = ports.join("Example.sh");
        std::fs::write(&port, "#!/bin/sh\nexit 0\n").unwrap();
        let list = if own_list {
            std::fs::read_to_string(format!("{ROOT}/deploy/paperplane/frontend/overlay/frontend/pocket-ui/app/es_systems.cfg")).unwrap()
                .replace("/storage/roms/", &format!("{}/", tmp.display()))
        } else {
            let system = |id: &str, name: &str, ext: &str| format!("<system><name>{id}</name><fullname>{name}</fullname><path>{}</path><extension>{ext}</extension><command>true</command></system>", tmp.join(id).display());
            format!("<systemList>{}{}</systemList>", system("ports", "Ports", ".sh"), system("gb", "Game Boy", ".gb"))
        };
        std::fs::write(tmp.join("es_systems.cfg"), list).unwrap();
        port
    }

    /// PaperPlaneOS's own list of systems puts no shelf up for a script in Roms/ports. A list that names Ports does, so the
    /// walk along the shelves would meet it.
    #[cfg(feature = "brick")]
    #[test]
    fn a_ports_folder_has_no_shelf_on_paperplane() {
        for own_list in [true, false] {
            let mut ui = Driver::start("ports-shelf", true, |tmp, cmd| {
                on_host(cmd, "paperplane");
                ports_card(tmp, own_list);
            });
            let mut seen = ui.sees("Game Boy");
            for _ in 0..6 {
                ui.send("right");
                seen.push_str(&ui.frame());
            }
            assert_eq!(seen.contains("Ports"), !own_list, "the card's own list: {own_list}\n{seen}");
        }
    }

    /// A port left in Recent games on PaperPlaneOS says why it doesn't start, before PortMaster's setup or ROCKNIX's
    /// `runemu.sh` is asked, whatever the list of systems names. On the other hosts the same entry still starts their own way.
    #[cfg(feature = "brick")]
    #[test]
    fn a_port_starts_everywhere_but_on_paperplane() {
        for (host, own_list) in [("paperplane", true), ("paperplane", false), ("baseos", false), ("brick-card", false), ("darkos", false), ("linux", false)] {
            let at = format!("{host}, the card's own list: {own_list}");
            let mut ui = Driver::start("ports", true, |tmp, cmd| {
                on_host(cmd, host);
                let port = ports_card(tmp, own_list);
                let recent = serde_json::json!([{"system": "ports", "name": "Example", "path": port, "last_played": pocket_ui::recents::now_secs() - 60, "play_secs": 600}]);
                std::fs::write(tmp.join("data/recents.json"), recent.to_string()).unwrap();
                // Everything a port start asks for, written down instead of done: `sh` runs PortMaster's setup and the cards'
                // own helper, `nsenter` goes into dArkOS.
                let bin = tmp.join("bin");
                std::fs::create_dir(&bin).unwrap();
                let asked = tmp.join("asked").display().to_string();
                executable(&bin.join("sh"), &format!("#!/bin/sh\ncase \"$1\" in *portmaster*) echo \"$*\" >>'{asked}'; exit 0;; esac\nexec /bin/sh \"$@\"\n"));
                executable(&bin.join("nsenter"), &format!("#!/bin/sh\necho \"nsenter $*\" >>'{asked}'\n"));
                executable(&tmp.join("runemu.sh"), &format!("#!/bin/sh\necho \"runemu.sh $*\" >>'{asked}'\n"));
                executable(&tmp.join("pocket-core"), "#!/bin/sh\nexit 0\n");
                cmd.env("PATH", format!("{}:{}", bin.display(), std::env::var("PATH").unwrap()))
                    .env("POCKETUI_HOST_BIN", tmp.join("pocket-core")).env("POCKETUI_RUNEMU", tmp.join("runemu.sh"))
                    .env("BRICK_PORTMASTER_HELPER", tmp.join("portmaster-helper"))
                    .env("DARKOS_LAUNCHER_PID", "1").env("DARKOS_ROOT", tmp)
                    .env("POCKETUI_TEST_REAL_CORE", "1");
            });
            // Home: Continue is the port.
            ui.sees("Example");
            ui.send("a");
            if host == "paperplane" {
                let said = ui.sees("Ports can't start on this system");
                assert!(said.contains("The game itself is fine."), "{at}: {said}");
                assert!(!ui.log().contains("test game pid"), "{at}: {}", ui.log());
                assert_eq!(std::fs::read_to_string(ui.card.tmp.join("asked")).unwrap_or_default(), "", "{at}");
                continue;
            }
            let port = ui.card.tmp.join("ports/Example.sh").display().to_string();
            ui.wait(|d| std::fs::read_to_string(d.card.tmp.join("asked")).is_ok_and(|t| t.lines().any(|l| l.contains(&port))));
            let asked = std::fs::read_to_string(ui.card.tmp.join("asked")).unwrap();
            let way = asked.lines().find(|l| l.contains(&port)).unwrap();
            match host {
                "baseos" | "brick-card" => assert!(way.contains("portmaster-helper run"), "{at}: {asked}"),
                "darkos" => assert!(way.starts_with("nsenter "), "{at}: {asked}"),
                _ => assert!(way.starts_with("runemu.sh ") && asked.contains("portmaster-setup.sh"), "{at}: {asked}"),
            }
        }
    }

    /// Runs on when the system starts no thread to write the choice: the player is told, the game still plays as before, and
    /// the same page saves it once there is a thread. The next start finds what was saved.
    #[cfg(feature = "brick")]
    #[test]
    fn a_choice_without_a_writer_thread_is_told_and_can_be_saved_again() {
        // The notice's first line; the rest of it wraps.
        const REFUSED: &str = "The emulator choice couldn't be saved on the card.";
        let prepare = |tmp: &Path, cmd: &mut Command| {
            on_host(cmd, "paperplane");
            cmd.env("POCKETUI_HOST_BIN", tmp.join("host")).env("POCKETUI_CORES", tmp).env("POCKETUI_SYSTEM_CFG", tmp.join("system.cfg"))
                .env("POCKETUI_STATES", tmp.join("states"));
        };
        // FCEUmm for this game, from Runs on's first row: Right, Save changes, This game.
        let save = |ui: &mut Driver| {
            ui.sees("Default (pocket-core · Nestopia)");
            ui.send("right");
            ui.sees("pocket-core · FCEUmm");
            ui.send("down\na\ndown\na");
        };
        for again in [false, true] {
            let mut ui = Driver::start("no-writer-thread", true, |tmp, cmd| {
                std::fs::create_dir(tmp.join("nes")).unwrap();
                std::fs::write(tmp.join("nes/Block Demo.nes"), vec![1; 32768]).unwrap();
                let list = std::fs::read_to_string(format!("{ROOT}/deploy/paperplane/frontend/overlay/frontend/pocket-ui/app/es_systems.cfg")).unwrap();
                std::fs::write(tmp.join("es_systems.cfg"), list.replace("/storage/roms/", &format!("{}/", tmp.display()))).unwrap();
                std::fs::remove_dir_all(tmp.join("gb")).unwrap();
                std::fs::remove_dir_all(tmp.join("segacd")).unwrap();
                for core in ["nestopia", "fceumm"] { std::fs::write(tmp.join(format!("{core}_libretro.so")), "core").unwrap(); }
                std::fs::write(tmp.join("host"), "").unwrap();
                std::fs::write(tmp.join("system.cfg"), "audio.volume=60\n").unwrap();
                std::fs::write(tmp.join("no-writer-thread"), "").unwrap();
                prepare(tmp, cmd);
            });
            ui.sees("Nintendo");
            ui.send("a");
            ui.sees("Block Demo");
            ui.send("x");
            ui.wait_frame(|f| f.contains("START") || f.contains("Turn over"));
            ui.send("start");
            ui.sees("Game options");
            // Down to Runs on, the row whose line asks which emulator plays.
            for _ in 0..12 {
                if ui.frame().contains("Which emulator plays this game or this console") { break; }
                ui.send("down");
            }
            ui.send("a");
            save(&mut ui);
            ui.sees(REFUSED);
            assert!(ui.log().contains("no thread to write it"), "{}", ui.log());
            let cfg = ui.card.tmp.join("system.cfg");
            assert_eq!(std::fs::read_to_string(&cfg).unwrap(), "audio.volume=60\n");
            // A closes the notice; the page under it is back on what the file says.
            ui.send("a");
            let page = ui.wait_frame(|f| !f.contains(REFUSED));
            assert!(page.contains("Default (pocket-core · Nestopia)") && page.contains("Not saved."), "{page}");
            if again {
                std::fs::remove_file(ui.card.tmp.join("no-writer-thread")).unwrap();
                ui.send("up");
                save(&mut ui);
                ui.wait(|d| d.log().contains("emulator choice: wrote "));
                let saved = std::fs::read_to_string(&cfg).unwrap();
                assert!(saved.contains("audio.volume=60\n") && saved.contains("nes[\"Block Demo.nes\"].core=fceumm\n"), "{saved}");
                ui.restart(prepare);
                ui.sees("Nintendo");
                ui.send("a");
            } else {
                // Off Runs on, Game options and the card.
                ui.send("b");
                ui.wait_frame(|f| f.contains("Game options") && !f.contains("Save changes"));
                ui.send("b");
                ui.wait_frame(|f| !f.contains("Game options ·"));
                ui.send("b");
            }
            ui.sees("Block Demo");
            ui.send("a");
            ui.wait(|d| d.log().contains("test game pid"));
            let core = if again { "fceumm" } else { "nestopia" };
            assert!(ui.log().contains(&format!("(emulator pocket-core, core {core})")), "{core}: {}", ui.log());
        }
    }

    /// gpSP chosen for Game Boy Advance, with only gpSP in the package.
    #[cfg(feature = "brick")]
    const GPSP_CHOSEN: &str = "gba.emulator=pocket-core\ngba.core=gpsp\n";

    #[cfg(feature = "brick")]
    fn gba_moment_env(tmp: &Path, cmd: &mut Command) {
        on_host(cmd, "paperplane");
        cmd.env("POCKETUI_HOST_BIN", tmp.join("pocket-core")).env("POCKETUI_CORES", tmp).env("POCKETUI_SYSTEM_CFG", tmp.join("system.cfg"))
            .env("POCKETUI_STATES", tmp.join("states")).env("POCKETUI_TEST_REAL_CORE", "1");
    }

    /// A card with two Game Boy Advance games: Clock Demo, and Played Demo, which plays only because gpSP was chosen for the
    /// console (its moment is mGBA's, and mGBA isn't in the package). `more` changes the card before the start.
    #[cfg(feature = "brick")]
    fn gba_moment_card(name: &str, more: impl FnOnce(&Path)) -> Driver {
        Driver::start(name, true, |tmp, cmd| {
            for folder in ["gba", "states/gba"] { std::fs::create_dir_all(tmp.join(folder)).unwrap(); }
            for game in ["Clock Demo.gba", "Played Demo.gba"] { std::fs::write(tmp.join("gba").join(game), vec![1; 32768]).unwrap(); }
            std::fs::write(tmp.join("states/gba/Played Demo.pstate.auto"), vec![7u8; 397_888]).unwrap();
            let list = std::fs::read_to_string(format!("{ROOT}/deploy/paperplane/frontend/overlay/frontend/pocket-ui/app/es_systems.cfg")).unwrap();
            std::fs::write(tmp.join("es_systems.cfg"), list.replace("/storage/roms/", &format!("{}/", tmp.display()))).unwrap();
            std::fs::remove_dir_all(tmp.join("gb")).unwrap();
            std::fs::remove_dir_all(tmp.join("segacd")).unwrap();
            std::fs::write(tmp.join("gpsp_libretro.so"), "core").unwrap();
            std::fs::write(tmp.join("system.cfg"), GPSP_CHOSEN).unwrap();
            std::fs::write(tmp.join("data/controls-card-seen"), "gba\n").unwrap();
            executable(&tmp.join("pocket-core"), "#!/bin/sh\n[ \"$1\" != --restore-system ] || exit 0\nexec \"$POCKETUI_CORES/run-game\"\n");
            more(tmp);
            gba_moment_env(tmp, cmd);
        })
    }

    /// The words on screen, however their lines wrap.
    #[cfg(feature = "brick")]
    fn words_on_screen(ui: &mut Driver) -> String {
        ui.frame().split_whitespace().collect::<Vec<_>>().join(" ")
    }

    /// Runs on from the open card of Clock Demo, then Save changes: for this console, or back to the defaults. gpSP stays the
    /// console's choice either way, the defaults refused with mGBA's name. `asked`: while the save question is open.
    #[cfg(feature = "brick")]
    fn save_clock_demos_runs_on(ui: &mut Driver, defaults: bool, at: &str, asked: impl FnOnce(&mut Driver)) {
        ui.wait_frame(|f| f.contains("START") || f.contains("Turn over"));
        ui.send("start");
        ui.sees("Game options");
        for _ in 0..12 {
            if ui.frame().contains("Which emulator plays this game or this console") { break; }
            ui.send("down");
        }
        ui.send("a");
        ui.sees("Save changes");
        ui.send(if defaults { "down\na\ndown\ndown" } else { "down\na" });
        ui.frame();
        asked(ui);
        ui.send("a");
        if defaults {
            ui.sees("Not saved: ");
            assert!(ui.log().contains("mGBA isn't installed on this Pocket"), "{at}: {}", ui.log());
            assert!(!ui.log().contains("emulator choice: wrote"), "{at}: {}", ui.log());
        } else {
            ui.sees("Saved for this console.");
            ui.wait(|d| d.log().contains("emulator choice: wrote"));
        }
        assert_eq!(std::fs::read_to_string(ui.card.tmp.join("system.cfg")).unwrap(), GPSP_CHOSEN, "{at}");
    }

    /// Off Runs on, Game options and the card.
    #[cfg(feature = "brick")]
    fn from_runs_on_to_the_shelf(ui: &mut Driver) {
        ui.send("b");
        ui.wait_frame(|f| f.contains("Game options") && !f.contains("Save changes"));
        ui.send("b");
        ui.wait_frame(|f| !f.contains("Game options ·"));
        ui.send("b");
        ui.wait(|d| { d.frame(); status_of(d).contains("\tplace=shelf:") });
    }

    /// Settings › System › Storage › Hidden games, Played Demo shown again, and back on the shelf. `shown`: before the way back.
    #[cfg(feature = "brick")]
    fn show_played_demo_again(ui: &mut Driver, shown: impl FnOnce(&mut Driver)) {
        // Settings opens on Look, System is three to the left.
        ui.send("start\nl1\nl1\nl1");
        for _ in 0..12 {
            if words_on_screen(ui).contains("What takes up space on the SD card") { break; }
            ui.send("down");
        }
        ui.send("a");
        for _ in 0..12 {
            if words_on_screen(ui).contains("Games hidden from your shelf") { break; }
            ui.send("down");
        }
        ui.send("a");
        ui.sees("Show again");
        ui.send("a");
        ui.sees("No hidden games");
        ui.wait(|d| d.log().contains("Played Demo.gba shown again"));
        shown(ui);
        ui.send("b\nb\nb");
        ui.wait(|d| { d.frame(); status_of(d).contains("\tplace=shelf:") });
    }

    /// Played Demo, on the open shelf, starts with gpSP, its moment untouched.
    #[cfg(feature = "brick")]
    fn played_demo_starts(ui: &mut Driver, at: &str) {
        for _ in 0..4 {
            if ui.frame().lines().any(|l| l == "Played Demo") { break; }
            ui.send("right");
        }
        ui.sees("Played Demo");
        ui.send("a");
        ui.wait(|d| d.log().contains("test game pid"));
        let log = ui.log();
        let started = log.lines().rfind(|l| l.contains("(emulator pocket-core, core ")).unwrap_or_default();
        assert!(started.contains("Played Demo") && started.contains("core gpsp)"), "{at}: {started}\n{log}");
        assert_eq!(std::fs::read(ui.card.tmp.join("states/gba/Played Demo.pstate.auto")).unwrap(), vec![7u8; 397_888], "{at}: the moment stays");
        assert_eq!(std::fs::read_to_string(ui.card.tmp.join("system.cfg")).unwrap(), GPSP_CHOSEN, "{at}");
    }

    /// Played Demo hidden from the shelf with its card. Runs on of the other game then saves gpSP for the console again,
    /// or goes back to the defaults: in the same run and after a restart the choice stays. Shown again under Settings ›
    /// System › Storage, the game starts.
    #[cfg(feature = "brick")]
    #[test]
    fn a_hidden_game_keeps_the_consoles_choice_and_starts_when_shown_again() {
        for (defaults, restart) in [(false, false), (false, true), (true, false), (true, true)] {
            let at = format!("back to the defaults: {defaults}, after a restart: {restart}");
            let mut ui = gba_moment_card("hidden-choice", |_| {});
            ui.sees("Game Boy Advance");
            ui.send("a");
            ui.sees("Clock Demo");
            ui.send("right");
            ui.sees("Played Demo");
            ui.send("x\nup\na");
            // The last row, below the edge of this screen until it is chosen.
            ui.sees("Delete from the card");
            ui.send("up");
            ui.sees("Hide from the shelf");
            ui.send("a");
            ui.sees("Hidden: Played Demo");
            ui.wait(|d| std::fs::read_to_string(d.card.tmp.join("data/library.json")).is_ok_and(|t| t.contains("\"hidden\": true")));
            if restart {
                ui.restart(gba_moment_env);
                ui.sees("Game Boy Advance");
                ui.send("a");
            }
            let shelf = ui.wait_frame(|f| f.contains("Clock Demo") && !f.contains("Hide from the shelf"));
            assert!(restart || !shelf.lines().any(|l| l == "Played Demo"), "{at}: {shelf}");

            ui.send("x");
            save_clock_demos_runs_on(&mut ui, defaults, &at, |_| {});
            from_runs_on_to_the_shelf(&mut ui);
            show_played_demo_again(&mut ui, |ui| {
                ui.wait(|d| d.log().split_once("Played Demo.gba shown again").is_some_and(|(_, after)| after.contains("library: the list read again is on the shelf")));
            });
            played_demo_starts(&mut ui, &at);
        }
    }

    /// Played Demo shown again, and the new list slow to come: the other game's card is opened from the list without it. The
    /// list is read while the card is open, where it has to wait, or only after the save. Saving gpSP for the console again
    /// keeps the lines, the defaults are refused, and once the card is closed the game is there and starts.
    #[cfg(feature = "brick")]
    #[test]
    fn a_game_shown_again_counts_before_the_shelf_has_it() {
        const ON_SHELF: &str = "library: the list read again is on the shelf";
        const WAITS: &str = "library: the list read again waits for what is open";
        for (defaults, read_first) in [(false, true), (true, true), (false, false), (true, false)] {
            let at = format!("back to the defaults: {defaults}, the list read while the card is open: {read_first}");
            let mut ui = gba_moment_card("shown-again-late", |tmp| {
                let hidden = serde_json::json!({"version": 1, "games": {tmp.join("gba/Played Demo.gba").to_string_lossy(): {"hidden": true}}});
                std::fs::write(tmp.join("data/library.json"), hidden.to_string()).unwrap();
                std::fs::write(tmp.join("hold-library-read"), "").unwrap();
            });
            let hold = ui.card.tmp.join("hold-library-read");
            ui.sees("Game Boy Advance");
            ui.send("a");
            ui.sees("Clock Demo");
            show_played_demo_again(&mut ui, |_| {});
            let after = |d: &Driver| d.log().split_once("Played Demo.gba shown again").map(|(_, after)| after.to_string()).unwrap();
            let shelf = ui.sees("Clock Demo");
            assert!(!shelf.contains("Played Demo"), "{at}: {shelf}");
            ui.send("x");
            ui.wait_frame(|f| f.contains("START") || f.contains("Turn over"));
            assert!(!after(&ui).contains(ON_SHELF) && !after(&ui).contains(WAITS), "{at}: {}", ui.log());
            if read_first {
                std::fs::remove_file(&hold).unwrap();
                ui.wait(|d| after(d).contains(WAITS));
            }
            save_clock_demos_runs_on(&mut ui, defaults, &at, |_| {});
            assert!(!after(&ui).contains(ON_SHELF), "{at}: the list was swapped under the card: {}", ui.log());
            if !read_first {
                std::fs::remove_file(&hold).unwrap();
                ui.wait(|d| after(d).contains(WAITS));
            }
            from_runs_on_to_the_shelf(&mut ui);
            ui.wait(|d| after(d).contains(ON_SHELF));
            played_demo_starts(&mut ui, &at);
        }
    }

    /// Played Demo in Shelf space's crate, there from the start or shown again into it with the new list still waiting: it
    /// counts as on the shelf. Taken out of the crate afterwards, it starts.
    #[cfg(feature = "brick")]
    #[test]
    fn a_game_in_the_crate_keeps_the_consoles_choice_it_needs() {
        for (defaults, shown_again) in [(false, false), (true, false), (false, true), (true, true)] {
            let at = format!("back to the defaults: {defaults}, shown again: {shown_again}");
            let mut ui = gba_moment_card("crate-choice", |tmp| {
                // A third game keeps the crate from being empty while Played Demo is hidden.
                std::fs::write(tmp.join("gba/Zebra Demo.gba"), vec![1; 32768]).unwrap();
                let space = serde_json::json!({"limit": 10, "shelf": [tmp.join("gba/Clock Demo.gba").to_string_lossy()]});
                std::fs::write(tmp.join("data/shelf_space.json"), space.to_string()).unwrap();
                if shown_again {
                    let hidden = serde_json::json!({"version": 1, "games": {tmp.join("gba/Played Demo.gba").to_string_lossy(): {"hidden": true}}});
                    std::fs::write(tmp.join("data/library.json"), hidden.to_string()).unwrap();
                    std::fs::write(tmp.join("hold-library-read"), "").unwrap();
                }
            });
            let to_home_item = |ui: &mut Driver, want: &str| {
                ui.send(&"left\n".repeat(8));
                for _ in 0..8 {
                    if ui.frame().contains(want) { break; }
                    ui.send("right");
                }
                ui.sees(want);
            };
            ui.sees("Crate");
            to_home_item(&mut ui, "Game Boy Advance");
            ui.send("a");
            ui.sees("Clock Demo");
            if shown_again { show_played_demo_again(&mut ui, |_| {}); }
            let shelf = ui.sees("Clock Demo");
            assert!(!shelf.contains("Played Demo"), "{at}: {shelf}");
            ui.send("x");
            save_clock_demos_runs_on(&mut ui, defaults, &at, |_| {});
            if shown_again {
                std::fs::remove_file(ui.card.tmp.join("hold-library-read")).unwrap();
                ui.wait(|d| d.log().contains("library: the list read again waits for what is open"));
            }
            from_runs_on_to_the_shelf(&mut ui);
            if shown_again { ui.wait(|d| d.log().split_once("waits for what is open").is_some_and(|(_, after)| after.contains("library: the list read again is on the shelf"))); }
            ui.send("b");
            to_home_item(&mut ui, "in the crate");
            ui.send("a");
            ui.wait(|d| { d.frame(); status_of(d).contains("\tplace=shelf:Crate") });
            for _ in 0..4 {
                if ui.frame().contains("Played Demo") { break; }
                ui.send("right");
            }
            ui.sees("Played Demo");
            ui.send("a");
            ui.sees("Played Demo is on the shelf now");
            ui.send("b");
            to_home_item(&mut ui, "Game Boy Advance");
            ui.send("a");
            ui.wait(|d| { d.frame(); status_of(d).contains("\tplace=shelf:") });
            played_demo_starts(&mut ui, &at);
        }
    }

    /// Played Demo comes onto the card while the save question on Runs on is open (its moment was there already): the card is
    /// read when the save is confirmed, not only when the page opened.
    #[cfg(feature = "brick")]
    #[test]
    fn a_game_copied_while_runs_on_is_open_keeps_the_consoles_choice_it_needs() {
        for defaults in [false, true] {
            let at = format!("back to the defaults: {defaults}");
            let mut ui = gba_moment_card("copied-choice", |tmp| std::fs::remove_file(tmp.join("gba/Played Demo.gba")).unwrap());
            ui.sees("Game Boy Advance");
            ui.send("a");
            ui.sees("Clock Demo");
            ui.send("x");
            save_clock_demos_runs_on(&mut ui, defaults, &at, |ui| std::fs::write(ui.card.tmp.join("gba/Played Demo.gba"), vec![1; 32768]).unwrap());
            ui.restart(gba_moment_env);
            ui.sees("Game Boy Advance");
            ui.send("a");
            ui.sees("Clock Demo");
            played_demo_starts(&mut ui, &at);
        }
    }

    #[cfg(feature = "brick")]
    fn paperplane_game(disabled: bool, player: bool, core: bool) -> Driver {
        let mut ui = Driver::start("paperplane-game", true, |tmp, cmd| {
            let bin = tmp.join("pocket-core");
            if player {
                executable(&bin, r#"#!/bin/sh
[ "$1" != --restore-system ] || exit 0
printf '%s\n' "$@" > "$0.new"
mv "$0.new" "$0.args"
exec "$POCKETUI_CORES/run-game"
"#);
            }
            if core { std::fs::write(tmp.join("gambatte_libretro.so"), "fixture").unwrap(); }
            cmd.env("POCKETUI_HOST", "paperplane").env("POCKETUI_DEVICE", "rg35xx-plus")
                .env("POCKETUI_HOST_BIN", bin).env("POCKETUI_CORES", tmp)
                .env("POCKETUI_TEST_REAL_CORE", "1").env("POCKETUI_STATES", tmp.join("states"))
                .env_remove("POCKETUI_PAPERPLANE_NO_GAMES");
            if disabled { cmd.env("POCKETUI_PAPERPLANE_NO_GAMES", "1"); }
        });
        ui.sees("Game Boy");
        ui.send("a");
        ui.sees("Tobu Tobu Girl");
        ui.send("a");
        ui
    }

    #[cfg(feature = "brick")]
    #[test]
    fn paperplane_launches_game_boy_through_the_card_player() {
        let mut ui = paperplane_game(false, true, true);
        assert!(!ui.frame().contains("Games can't start in this preview."));
        let args = ui.written("pocket-core.args");
        let dir = ui.card.tmp.display();
        assert_eq!(args, format!("{dir}/gambatte_libretro.so\n{dir}/gb/Tobu Tobu Girl (World).gb\n--system\ngb\n"));
    }

    #[cfg(feature = "brick")]
    #[test]
    fn paperplane_preview_requires_explicit_opt_out() {
        let mut ui = paperplane_game(true, true, true);
        assert!(ui.frame().contains("Games can't start in this preview."));
        assert!(!ui.log().contains("test game pid"));
    }

    #[cfg(feature = "brick")]
    #[test]
    fn paperplane_names_the_missing_player() {
        let mut ui = paperplane_game(false, false, true);
        assert!(ui.frame().contains("pocket-core (not installed)"));
        assert!(!ui.log().contains("test game pid"));
    }

    #[cfg(feature = "brick")]
    #[test]
    fn paperplane_names_the_missing_core() {
        let mut ui = paperplane_game(false, true, false);
        ui.wait(|d| d.log().contains("test game pid") || d.frame().to_lowercase().contains("gambatte"));
        assert!(!ui.log().contains("test game pid"));
    }

    /// The start script gives the menu a second malloc arena (`start_ui`). No game may inherit it, on either way to one: the
    /// player, and the official PICO-8 that a choice saved in system.cfg starts directly, past the player's start script.
    #[cfg(feature = "brick")]
    #[test]
    fn paperplane_games_start_with_one_arena() {
        let shipped = std::fs::read_to_string(format!("{ROOT}/deploy/paperplane/frontend/overlay/frontend/pocket-ui/app/es_systems.cfg")).unwrap();
        let shelf = shipped.lines().find(|l| l.contains("<name>pico-8</name>")).expect("the card has a PICO-8 shelf");
        for (choice, starts) in [("pico-8.emulator=pico-8\n", "roms/pico-8/pico8_64"), ("", "pocket-core")] {
            let mut ui = Driver::start("paperplane-arenas", true, |tmp, cmd| {
                let folder = tmp.join("roms/pico-8");
                std::fs::create_dir_all(&folder).unwrap();
                std::fs::create_dir_all(tmp.join("roms/bios")).unwrap();
                std::fs::write(folder.join("Celeste.p8"), "pico-8 cartridge // http://www.pico-8.com\nversion 41\n__lua__\n").unwrap();
                std::fs::write(tmp.join("es_systems.cfg"), format!("<systemList>{}</systemList>", shelf.replace("/storage/roms", tmp.join("roms").to_str().unwrap()))).unwrap();
                std::fs::write(tmp.join("system.cfg"), choice).unwrap();
                std::fs::write(tmp.join("data/controls-card-seen"), "pico-8\n").unwrap();
                std::fs::write(tmp.join("fake08_libretro.so"), "fixture").unwrap();
                for game in ["pocket-core", "roms/pico-8/pico8_64"] {
                    executable(&tmp.join(game), r#"#!/bin/sh
[ "$1" != --restore-system ] || exit 0
printf '%s\n' "arenas=$MALLOC_ARENA_MAX" "$@" > "$0.new"
mv "$0.new" "$0.started"
exec "$POCKETUI_CORES/run-game"
"#);
                }
                cmd.env("MALLOC_ARENA_MAX", "2").env("POCKETUI_HOST", "paperplane").env("POCKETUI_DEVICE", "rg35xx-plus")
                    .env("POCKETUI_HOST_BIN", tmp.join("pocket-core")).env("POCKETUI_CORES", tmp)
                    .env("POCKETUI_SYSTEM_CFG", tmp.join("system.cfg")).env("POCKETUI_BIOS", tmp.join("roms/bios"))
                    .env("POCKETUI_TEST_REAL_CORE", "1").env("POCKETUI_STATES", tmp.join("states"))
                    .env_remove("POCKETUI_PAPERPLANE_NO_GAMES").env_remove("POCKETUI_RUNEMU").env_remove("POCKETUI_PICO8_BIN");
            });
            ui.sees("PICO-8");
            ui.send("a");
            ui.sees("Celeste");
            ui.send("a");
            ui.wait(|d| d.log().contains("test game pid"));
            let (dir, started) = (ui.card.tmp.display().to_string(), ui.written(&format!("{starts}.started")));
            let cart = format!("{dir}/roms/pico-8/Celeste.p8");
            let command = if choice.is_empty() { format!("{dir}/fake08_libretro.so\n{cart}\n--system\npico-8\n") } else { format!("-run\n{cart}\n") };
            assert_eq!(started, format!("arenas=1\n{command}"), "{starts}");
        }
    }

    /// Decision of 05.12.2026: on the Brick a new Game Boy Advance game starts on armGBA; one whose Continue
    /// gpSP or mGBA made starts on that core (no core loads another's moment), and the moment stays as it was (an explicit
    /// choice still wins: `emu_choice`'s armgba test). Real fps/sound stay a device check.
    #[cfg(feature = "brick")]
    #[test]
    fn brick_fresh_gba_uses_armgba_and_an_old_continue_keeps_its_core() {
        let gpsp = {
            let mut state = vec![0u8; 416 * 1024];
            state[4..20].copy_from_slice(b"\x10info-magic\0\xde\xc0\xba\x06");
            state
        };
        // mGBA's moments are 397,888 bytes without gpSP's header; a few bytes would be a cut-off file that gives way.
        let mgba = vec![7u8; 397_888];
        let cases: [(Option<&[u8]>, &str); 3] = [(None, "armgba"), (Some(&gpsp), "gpsp"), (Some(&mgba), "mgba")];
        for (moment, expected) in cases {
            let mut ui = Driver::start("brick-gba-default", true, |tmp, cmd| {
                let folder = tmp.join("gba");
                std::fs::create_dir(&folder).unwrap();
                std::fs::write(folder.join("Clock Demo.gba"), vec![0u8; 32768]).unwrap();
                std::fs::write(tmp.join("es_systems.cfg"), format!("<systemList><system><name>gba</name><fullname>Game Boy Advance</fullname><path>{}</path><extension>.gba</extension><command>true</command><emulators><emulator name=\"pocket-core\"><cores><core default=\"true\">gpsp</core><core>mgba</core></cores></emulator></emulators></system></systemList>", folder.display())).unwrap();
                std::fs::write(tmp.join("host"), "").unwrap();
                std::fs::write(tmp.join("armgba_libretro.so"), "bundled core").unwrap();
                std::fs::write(tmp.join("data/controls-card-seen"), "gba\n").unwrap();
                let states = tmp.join("states/gba");
                std::fs::create_dir_all(&states).unwrap();
                if let Some(moment) = moment {
                    std::fs::write(states.join("Clock Demo.pstate.auto"), moment).unwrap();
                }
                cmd.env("POCKETUI_DEVICE", "brick").env("POCKETUI_BRICK_STANDALONE", "1").env("POCKETUI_HOST_BIN", tmp.join("host"))
                    .env("POCKETUI_ARMGBA_CORE", tmp.join("armgba_libretro.so")).env("POCKETUI_STATES", tmp.join("states"));
            });
            ui.sees("Game Boy Advance");
            ui.send("a");
            ui.sees("Clock Demo");
            ui.send("a");
            ui.wait(|d| d.card.tmp.join("run-game.started").exists());
            assert!(ui.log().contains(&format!("(emulator pocket-core, core {expected})")), "{expected}: {}", ui.log());
            if let Some(moment) = moment {
                assert_eq!(std::fs::read(ui.card.tmp.join("states/gba/Clock Demo.pstate.auto")).unwrap(), moment, "the old moment stays");
            }
        }
    }

    /// Seen on a device: Y on Easy's shelf moved the selection to the favourite's copy in front. Also with Settings › Games ›
    /// Systems on the shelf › Favourites first on (0.9 release check 07.12.: the star jumped there).
    #[test]
    #[ignore = "timing tier: scripts/test-timing.sh (serial)"]
    fn timing_a_star_in_just_play_leaves_the_game_where_it_stands() {
        for favourites_first in [false, true] {
            let mut ui = Driver::start(&format!("just-play-star-{favourites_first}"), true, |tmp, _| {
                std::fs::write(tmp.join("data/settings.json"), format!(r#"{{"onboarded":true,"seen_version":"9.9.9","motion":"off","art":"off","theme":"big","favourites_first":{favourites_first}}}"#)).unwrap();
            });
            ui.sees("Quick settings");
            ui.send("right");
            let before = ui.sees(" of ");
            let place = before.lines().find(|l| l.contains(" of ")).unwrap().to_string();
            ui.send("y");
            ui.sees("Added to Favourites");
            let after = ui.frame();
            assert!(after.contains(&place), "still {place} (favourites first {favourites_first}): {after}");
            std::thread::sleep(Duration::from_secs(2));
            let later = ui.frame();
            assert!(later.contains(&place), "still {place} when all has settled (favourites first {favourites_first}): {later}");
        }
    }

    /// Quick settings are HOME's on Easy's shelf, as on Home in the other looks; B does nothing there and no hint names it.
    #[test]
    #[ignore = "timing tier: scripts/test-timing.sh (serial)"]
    fn timing_on_the_easy_shelf_home_opens_quick_settings_and_b_does_nothing() {
        let mut ui = Driver::start("easy-home", true, |tmp, _| {
            std::fs::write(tmp.join("data/settings.json"), r#"{"onboarded":true,"seen_version":"9.9.9","motion":"off","art":"off","theme":"big"}"#).unwrap();
        });
        let shelf = ui.sees("Quick settings");
        assert!(shelf.contains("HOME") && !shelf.lines().any(|l| l == "B"), "{shelf}");
        ui.send("b");
        std::thread::sleep(Duration::from_millis(500));
        let after = ui.frame();
        assert!(after.contains("Quick settings") && after.contains("Settings"), "B leaves the shelf alone: {after}");
        ui.send("home");
        let quick = ui.sees("Brightness");
        assert!(!quick.contains("Settings"), "the panel has no shelf hint (\"Quick settings\" is its title): {quick}");
        ui.send("b");
        ui.sees("Quick settings");
    }

    /// SELECT on the shelf opens the search with the keyboard, in every look, and the bar says so. A game started from it,
    /// SELECT brings the search back with what was typed, marked: B clears it at once, a second B closes. Holding SELECT
    /// opens Recent games (Easy has none: the search).
    #[test]
    fn select_opens_the_search_in_every_look_and_it_comes_back_with_the_last_query() {
        for look in ["shelf", "split", "cabinet", "big"] {
            let mut ui = Driver::start(&format!("select-search-{look}"), true, |tmp, _| {
                std::fs::write(tmp.join("data/settings.json"), format!(r#"{{"onboarded":true,"seen_version":"9.9.9","motion":"off","art":"off","theme":"{look}"}}"#)).unwrap();
            });
            let shelf = ui.sees("Quick settings");
            assert!(shelf.lines().any(|l| l == "SELECT") && !shelf.contains("Recent games"), "{look}: the bar names SELECT Search: {shelf}");
            ui.send("select");
            let page = ui.sees("Any game, by its name");
            assert!(page.contains("Type"), "{look}: on the keyboard: {page}");
            // The keyboard starts on "q": four keys right is "t", for the card's Tobu Tobu Girl.
            ui.send("right\nright\nright\nright\na");
            ui.sees("Tobu Tobu Girl");
            ui.send("start\na");
            ui.wait(|d| matches!(std::fs::read_to_string(d.card.tmp.join("run-game.started")).as_deref(), Ok("started\n")));
            ui.send("home");
            ui.sees("Continue");
            // Quit: the last row of the pause menu (Up wraps there); in Easy's the row under Continue, and a game that saves
            // only in the game asks once (a second A).
            ui.send(if look == "big" { "down\na\na" } else { "up\na" });
            ui.wait(|d| d.log().contains("game exited"));
            // Back on the shelf (in the list looks the game's console, where B leads after a game from the search).
            let on_shelf = |d: &mut Driver| {
                let f = d.frame();
                f.lines().any(|l| l == "SELECT") && !f.contains("Recent games") && !f.contains("Any game, by its name")
            };
            ui.wait(on_shelf);
            ui.send("select");
            let again = ui.sees("Tobu Tobu Girl");
            assert!(again.contains("Clear") && !again.contains("Any game, by its name"), "{look}: the last query, marked: {again}");
            let saved = std::fs::read_to_string(ui.card.tmp.join("data/search.json")).unwrap_or_default();
            let last = serde_json::from_str::<serde_json::Value>(&saved).ok().and_then(|v| v["last"].as_str().map(str::to_string));
            assert_eq!(last.as_deref(), Some("t"), "{look}: kept for the next start too: {saved}");
            ui.send("b");
            ui.sees("Any game, by its name");
            ui.send("b");
            ui.wait(on_shelf);
            // SELECT closes it as it opened it: at once with a query typed, on the keyboard and in the results, and the
            // letting go of that press opens nothing on the shelf.
            for results in [false, true] {
                ui.send("select");
                let page = ui.sees("Any game, by its name");
                assert!(page.lines().any(|l| l == "SELECT"), "{look}: the bar names the way out: {page}");
                ui.send("right\nright\nright\nright\na");
                ui.sees("Tobu Tobu Girl");
                if results {
                    ui.send("start");
                    ui.sees("Keyboard");
                }
                ui.send("select");
                ui.wait(on_shelf);
                std::thread::sleep(pocket_ui::select_key::HOLD + Duration::from_millis(100));
                assert!(on_shelf(&mut ui), "{look}: the search stays closed");
                // The query typed comes back marked; B clears it for the next round.
                ui.send("select");
                ui.sees("Clear");
                ui.send("b\nb");
                ui.wait(on_shelf);
            }
            ui.send("selecthold");
            if look == "big" {
                ui.sees("Any game, by its name");
            } else {
                ui.sees("Recent games");
            }
        }
    }

    /// Easy has no game switcher, on purpose: SELECT held on its shelf opens the search like a tap, and HOME + SELECT or
    /// SELECT in the pause screen in a game do nothing. The other looks keep all three (docs/BIG-SHELF.md "No game switcher").
    #[test]
    #[ignore = "timing tier: scripts/test-timing.sh (serial)"]
    fn timing_just_play_has_no_game_switcher_and_the_other_looks_keep_theirs() {
        for (look, switcher) in [("big", false), ("shelf", true)] {
            let mut ui = Driver::start(&format!("switcher-{look}"), true, |tmp, _| {
                std::fs::write(tmp.join("data/settings.json"), format!(r#"{{"onboarded":true,"seen_version":"9.9.9","motion":"off","art":"off","theme":"{look}"}}"#)).unwrap();
            });
            // The shelf is up (Easy's hints: A, SELECT Search, HOME Quick settings, START Settings).
            ui.sees("Quick settings");
            // SELECT held on the shelf (a tap opens the search).
            ui.send("selecthold");
            if switcher {
                ui.sees("Nothing played yet");
                ui.send("b");
                ui.wait(|d| !d.frame().contains("Nothing played yet"));
            } else {
                let text = ui.sees("Any game, by its name");
                assert!(!text.contains("Nothing played yet") && !text.contains("No recent games"), "{text}");
                ui.send("b");
                ui.sees("Quick settings");
            }
            // A game, then the pause screen and SELECT there.
            ui.send(if switcher { "a\na" } else { "a" });
            ui.wait(|d| matches!(std::fs::read_to_string(d.card.tmp.join("run-game.started")).as_deref(), Ok("started\n")));
            ui.send("home");
            ui.sees("Continue");
            ui.send("select");
            if switcher {
                ui.sees("Now playing");
            } else {
                std::thread::sleep(Duration::from_millis(600));
                let text = ui.frame();
                assert!(!text.contains("Now playing") && text.contains("Continue"), "{text}");
            }
            // HOME held and SELECT pressed in the running game: back to the game first.
            ui.send(if switcher { "b\nb" } else { "a" });
            ui.wait(|d| !d.frame().contains("Continue"));
            ui.send("homedown\nselect");
            if switcher {
                ui.sees("Now playing");
            } else {
                std::thread::sleep(Duration::from_millis(600));
                let text = ui.frame();
                assert!(!text.contains("Now playing") && !text.contains("Continue"), "nothing opened: {text}");
            }
            ui.send("homeup");
        }
    }

    #[test]
    fn a_stale_preview_never_holds_a_fresh_start_for_a_reminder() {
        // `remind`: Settings → Playing → Remind me where I was is On; the last case is a player who never touched it
        // (Off since 0.5): a moment after a long break starts at once, with no card and no hold.
        for (emulator, state, early, remind) in [("pocket-core", false, false, true), ("pocket-core", true, false, true), ("retroarch", false, false, true), ("retroarch", true, false, true), ("pocket-core", true, true, true), ("pocket-core", true, false, false), ("retroarch", true, false, false)] {
            let mut ui = Driver::start("reminder-moment", true, |tmp, cmd| {
                let cfg = tmp.join("es_systems.cfg");
                let text = std::fs::read_to_string(&cfg).unwrap().replace("</command>", "</command><emulators><emulator name=\"retroarch\"><cores><core default=\"true\">gambatte</core></cores></emulator></emulators>");
                std::fs::write(cfg, text).unwrap();
                let game = tmp.join("gb/Tobu Tobu Girl (World).gb");
                let on = if remind { r#","where_was_i":true"# } else { "" };
                std::fs::write(tmp.join("data/settings.json"), format!(r#"{{"onboarded":true,"seen_version":"9.9.9","theme":"split","motion":"off","art":"off"{on}}}"#)).unwrap();
                let recent = serde_json::json!([{"system":"gb", "name":"Tobu Tobu Girl", "path":game,
                    "last_played": pocket_ui::recents::now_secs() - 23 * 86400, "play_secs":7200}]);
                std::fs::write(tmp.join("data/recents.json"), recent.to_string()).unwrap();
                let states = tmp.join("states/gb");
                std::fs::create_dir_all(&states).unwrap();
                let suffix = if emulator == "pocket-core" { "pstate.auto" } else { "state.auto" };
                let auto = states.join(format!("Tobu Tobu Girl (World).{suffix}"));
                if state {
                    std::fs::write(&auto, b"moment").unwrap();
                }
                let preview = PathBuf::from(format!("{}.png", auto.display()));
                let mut encoder = png::Encoder::new(std::fs::File::create(preview).unwrap(), 1, 1);
                encoder.set_color(png::ColorType::Rgb);
                encoder.write_header().unwrap().write_image_data(&[0x12, 0x34, 0x56]).unwrap();
                if early {
                    cmd.env("POCKETUI_TEST_PREPARE_MS", "300").env("POCKETUI_TRACE", tmp.join("trace"));
                }
                cmd.env("POCKETUI_STATES", tmp.join("states"));
                cmd.env("TMPDIR", tmp);
                if emulator == "pocket-core" {
                    std::fs::write(tmp.join("host"), "").unwrap();
                    cmd.env("POCKETUI_HOST_BIN", tmp.join("host"));
                } else {
                    cmd.env("POCKETUI_HOST_BIN", tmp.join("missing-host"));
                }
                // Capture what the actual launch asks the emulator to hold; the stand-in stays alive for the frame.
                executable(&tmp.join("run-game"), r#"#!/bin/sh
printf '%s\n' "${POCKET_LAUNCH_HOLD_UNTIL-}" "${POCKET_LAUNCH_HOLD_STILL-}" > "$0.hold"
printf 'started\n' > "$0.started"
sleep 30
"#);
            });
            ui.sees("Tobu Tobu Girl");
            ui.send("a");
            if early {
                ui.wait(|d| std::fs::read_to_string(d.card.tmp.join("trace")).unwrap_or_default().contains("launch preparation begin"));
                ui.send("volup");
            }
            ui.wait(|d| d.card.tmp.join("run-game.started").exists());
            let hold = std::fs::read_to_string(ui.card.tmp.join("run-game.hold")).unwrap();
            assert_eq!(!hold.trim().is_empty(), state && !early && remind && emulator == "pocket-core", "{emulator}, state {state}, remind {remind}: {hold:?}");
            if early {
                assert!(!ui.frame().contains("Last played"), "an early button must not reopen the reminder after preparation");
                assert!(ui.card.tmp.join("pocket-launch-skip").exists());
            } else if state && remind {
                ui.sees("Last played 3 weeks ago");
                ui.send("volup");
                ui.wait(|d| !d.frame().contains("Last played"));
                assert!(ui.card.tmp.join("pocket-launch-skip").exists(), "even a volume key dismisses the reminder and releases the game");
            } else {
                assert!(!ui.frame().contains("Last played"), "{emulator}: no reminder on a fresh start, or with the reminder Off");
            }
        }
    }

    /// An open case (a kept moment, `app_frozen`) started on Cozy plays Cozy's whole scene: the game's window is held for it
    /// and the moment stands still behind it (`startup::HOLD_PAUSE`), so nothing of it runs unseen. Quick keeps the
    /// instant way back. Until 14.11. an open case always started the quick way, whatever Animations said: the cartridge
    /// flashed in for 0.3 s and the game covered it, while the way back out played Cozy's (a player's report, RG34XXSP).
    #[test]
    fn an_open_case_on_cozy_plays_the_whole_insert_and_its_moment_waits_behind_it() {
        for animations in ["cozy", "quick"] {
            let mut ui = Driver::start("open-case-cozy", true, |tmp, cmd| {
                let cfg = tmp.join("es_systems.cfg");
                let text = std::fs::read_to_string(&cfg).unwrap().replace("</command>", "</command><emulators><emulator name=\"retroarch\"><cores><core default=\"true\">gambatte</core></cores></emulator></emulators>");
                std::fs::write(cfg, text).unwrap();
                let game = tmp.join("gb/Tobu Tobu Girl (World).gb");
                let settings = format!(r#"{{"onboarded":true,"seen_version":"9.9.9","theme":"shelf","motion":"full","animations":"{animations}","art":"off"}}"#);
                std::fs::write(tmp.join("data/settings.json"), settings).unwrap();
                // Played an hour ago: an open case, too soon for "Where was I?"'s reminder.
                let recent = serde_json::json!([{"system":"gb", "name":"Tobu Tobu Girl", "path":game,
                    "last_played": pocket_ui::recents::now_secs() - 3600, "play_secs":7200}]);
                std::fs::write(tmp.join("data/recents.json"), recent.to_string()).unwrap();
                let states = tmp.join("states/gb");
                std::fs::create_dir_all(&states).unwrap();
                std::fs::write(states.join("Tobu Tobu Girl (World).pstate.auto"), b"moment").unwrap();
                cmd.env("POCKETUI_STATES", tmp.join("states"));
                cmd.env("TMPDIR", tmp);
                std::fs::write(tmp.join("host"), "").unwrap();
                cmd.env("POCKETUI_HOST_BIN", tmp.join("host"));
                executable(&tmp.join("run-game"), r#"#!/bin/sh
printf '%s\n' "${POCKET_LAUNCH_HOLD_UNTIL-}" "${POCKET_LAUNCH_HOLD_PAUSE-}" > "$0.hold"
printf 'started\n' > "$0.started"
sleep 30
"#);
            });
            // The case stands open: A continues the game.
            ui.sees("Continue");
            ui.send("a");
            ui.wait(|d| d.card.tmp.join("run-game.started").exists());
            let hold = std::fs::read_to_string(ui.card.tmp.join("run-game.hold")).unwrap();
            let mut lines = hold.lines();
            let (until, pause) = (lines.next().unwrap_or_default(), lines.next().unwrap_or_default());
            if animations == "cozy" {
                let log = std::fs::read_to_string(ui.card.tmp.join("ui.log")).unwrap_or_default();
                let log: Vec<&str> = log.lines().filter(|l| l.contains("launch") || l.contains("frozen") || l.contains("settings")).collect();
                assert!(!until.is_empty(), "Cozy: the window waits for the scene ({hold:?}); {log:?}");
                assert_eq!(pause, "1", "and the moment stands still meanwhile ({hold:?})");
            } else {
                assert_eq!((until, pause), ("", ""), "Quick: straight back, nothing held ({hold:?})");
            }
        }
    }

    /// Ports & apps (Android's handheld view, 06.12.2026): an Android game starts like a game. On Cozy its case goes into the
    /// crate that stands in for a console, and the app comes only when the scene lets it: the start carries the scene's hold
    /// (`startup::HOLD_UNTIL`), which Android's side waits for (`app_android::spawn_android_game`). Before, an app game had
    /// no scene at all and started at once.
    #[test]
    fn a_ports_and_apps_game_starts_after_the_insert_scene() {
        let mut ui = Driver::start("ports-apps-scene", true, |tmp, cmd| {
            let dir = tmp.join("data").join(pocket_ui::android_games::FOLDER);
            std::fs::create_dir_all(&dir).unwrap();
            let games = vec![("com.example.tower".to_string(), "Tower Quest".to_string())];
            pocket_ui::android_games::write_folder(&dir, &games).unwrap();
            let cfg = tmp.join("es_systems.cfg");
            let text = pocket_ui::android_games::with_es_entry(&std::fs::read_to_string(&cfg).unwrap(), &dir);
            std::fs::write(cfg, text).unwrap();
            std::fs::write(tmp.join("data/settings.json"), r#"{"onboarded":true,"seen_version":"9.9.9","theme":"shelf","motion":"full","animations":"cozy","art":"off"}"#).unwrap();
            let game = dir.join("com.example.tower.app");
            let recent = serde_json::json!([{"system":"android", "name":"Tower Quest", "path":game,
                "last_played": pocket_ui::recents::now_secs() - 3600, "play_secs":600}]);
            std::fs::write(tmp.join("data/recents.json"), recent.to_string()).unwrap();
            cmd.env("POCKETUI_ANDROID_PROFILE", "1");
            cmd.env(pocket_ui::android_games::APPS_ENV, r#"[{"package":"com.example.tower","label":"Tower Quest","game":true}]"#);
            cmd.env("TMPDIR", tmp);
            executable(&tmp.join("run-game"), r#"#!/bin/sh
printf '%s\n' "${POCKET_LAUNCH_HOLD_UNTIL-}" > "$0.hold"
printf 'started\n' > "$0.started"
sleep 30
"#);
        });
        ui.sees("Tower Quest");
        ui.send("a");
        ui.wait(|d| d.card.tmp.join("run-game.started").exists());
        let hold = std::fs::read_to_string(ui.card.tmp.join("run-game.hold")).unwrap();
        let log = std::fs::read_to_string(ui.card.tmp.join("ui.log")).unwrap_or_default();
        let log: Vec<&str> = log.lines().filter(|l| l.contains("launch") || l.contains("android")).collect();
        assert!(hold.trim().parse::<f64>().is_ok(), "the app waits for the insert scene ({hold:?}); {log:?}");
        assert!(log.iter().any(|l| l.contains("(emulator android-app, core )")), "Android starts it, no emulator of ours: {log:?}");
    }

    #[test]
    fn start_a_mock_game_and_quit_back_to_the_library() {
        let mut ui = Driver::new("play-and-quit", true);
        ui.sees("Game Boy");
        ui.send("a\na");
        ui.wait(|d| matches!(std::fs::read_to_string(d.card.tmp.join("run-game.started")).as_deref(), Ok("started\n")));
        assert_eq!(std::fs::read_to_string(ui.card.tmp.join("run-game.started")).unwrap(), "started\n");
        ui.send("home");
        let menu = ui.sees("Quit");
        assert!(menu.contains("Tobu Tobu Girl"), "the pause menu must name the launched game: {menu}");
        // The menu wraps around: Up from Continue is Quit, one press.
        ui.send("up\na");
        let mut shelf = String::new();
        ui.wait(|d| {
            shelf = d.frame();
            shelf.contains("Tobu Tobu Girl") && !shelf.contains("Quit") && !shelf.contains("Continue")
        });
        assert!(shelf.contains("Game Boy"), "{shelf}");
        // The stand-in has no core command pipe/window; the ordinary bounded Quit escalation ends it.
        ui.wait(|d| matches!(std::fs::read_to_string(d.card.tmp.join("run-game.quit")).as_deref(), Ok("quit\n")));
        assert_eq!(
            std::fs::read_to_string(ui.card.tmp.join("run-game.quit")).unwrap(),
            "quit\n",
            "the stand-in game actually exited"
        );
    }

    /// Cartridge mode (Settings → Playing, `app_cartridge`) with a games card that holds one game, beside the first card's
    /// own games. `held`: a button is held while pocket-ui starts.
    fn cartridge_driver(name: &str, held: bool) -> Driver {
        Driver::start(name, true, |tmp, cmd| {
            let card = tmp.join("games-card/gb");
            std::fs::create_dir_all(&card).unwrap();
            std::fs::write(card.join("Lone Cart (World).gb"), "x").unwrap();
            std::fs::write(
                tmp.join("data/settings.json"),
                r#"{"onboarded":true,"seen_version":"9.9.9","motion":"off","art":"off","cartridge":true}"#,
            )
            .unwrap();
            cmd.env("POCKETUI_GAMES_CARD_ROOT", tmp.join("games-card"));
            if held {
                cmd.env("POCKETUI_CARTRIDGE_HELD", "1");
            }
        })
    }

    /// A games card that joins while the folders are being read: that read has listed them already, so one more follows
    /// it. The read is held at a disc playlist that is a pipe, which the count of unread files reads after the listing.
    #[test]
    fn a_games_card_that_comes_during_a_read_of_the_folders_is_read_after_it() {
        let mut ui = Driver::start("late-games-card", true, |tmp, cmd| {
            cmd.env("POCKETUI_GAMES_CARD_ROOT", tmp.join("games-card"));
        });
        let pipe = ui.card.tmp.join("segacd/held.m3u");
        let c = std::ffi::CString::new(pipe.to_str().unwrap()).unwrap();
        assert_eq!(unsafe { libc::mkfifo(c.as_ptr(), 0o600) }, 0);
        ui.send("folders-read");
        let mut held = -1;
        ui.wait(|_| {
            // Opens only once a reader waits at the other end: the read is at the pipe.
            held = unsafe { libc::open(c.as_ptr(), libc::O_WRONLY | libc::O_NONBLOCK | libc::O_CLOEXEC) };
            held >= 0
        });
        std::fs::create_dir_all(ui.card.tmp.join("games-card/gb")).unwrap();
        std::fs::write(ui.card.tmp.join("games-card/gb/Late Card Game.gb"), "x").unwrap();
        ui.send("games-card");
        ui.wait(|d| d.log().contains("games card: Came"));
        // Gone before the reader goes on, so the read that follows does not wait at it again.
        std::fs::remove_file(&pipe).unwrap();
        assert_eq!(unsafe { libc::close(held) }, 0);
        ui.wait(|d| d.log().contains("1 games added"));
    }

    /// Like a cartridge console: power on and the card's one game plays, Quit in its pause menu powers off.
    #[test]
    fn cartridge_mode_starts_the_lone_game_and_its_quit_powers_off() {
        let mut ui = cartridge_driver("cartridge-quit", false);
        ui.wait(|d| d.card.tmp.join("run-game.started").exists());
        assert!(ui.log().contains("cartridge mode: starting") && ui.log().contains("Lone Cart"), "{}", ui.log());
        ui.send("home");
        let menu = ui.sees("Power off");
        assert!(menu.contains("Lone Cart") && menu.contains("Shelf"), "the card's game, with the way to the shelf: {menu}");
        // Up from Continue wraps to the last row, Quit (here: Power off).
        ui.send("up\na");
        assert_eq!(ui.written("power.log"), "poweroff\n");
        assert_eq!(
            std::fs::read_to_string(ui.card.tmp.join("power.quit-before")).ok().as_deref(),
            Some("yes\n"),
            "the game had already quit before poweroff was invoked: {}",
            ui.log()
        );
        ui.wait(|d| matches!(std::fs::read_to_string(d.card.tmp.join("run-game.quit")).as_deref(), Ok("quit\n")));
    }

    /// The driver's poweroff command checks `run-game.quit` before its 0.2 s write delay: an early poweroff whose game
    /// only quits during the sleep is still recorded as "no", while `power.log` still appears empty before its line.
    #[test]
    fn poweroff_command_captures_quit_order_before_its_write_delay() {
        let early = tempfile::tempdir().unwrap();
        let started = Instant::now();
        let mut child = Command::new("/bin/sh").args(["-c", &poweroff_cmd(early.path())]).spawn().unwrap();
        let deadline = Instant::now() + test_clock::timeout(Duration::from_secs(5));
        while !early.path().join("power.log").exists() {
            assert!(Instant::now() < deadline, "power.log was not created");
            std::thread::sleep(Duration::from_millis(5));
        }
        let initial = std::fs::read_to_string(early.path().join("power.log")).unwrap();
        let read_at = started.elapsed();
        if read_at < Duration::from_millis(150) {
            assert_eq!(
                initial, "",
                "power.log exists empty while the 0.2 s write guard is sleeping (keeps Driver::written sharp)"
            );
        }
        // Simulate a game quitting late, while poweroff is still inside its 0.2 s sleep.
        std::fs::write(early.path().join("run-game.quit"), "quit\n").unwrap();
        assert!(child.wait().unwrap().success());
        assert!(
            started.elapsed() >= Duration::from_millis(180),
            "poweroff kept its 0.2 s write delay ({:?})",
            started.elapsed()
        );
        assert_eq!(std::fs::read_to_string(early.path().join("power.log")).unwrap(), "poweroff\n");
        assert_eq!(
            std::fs::read_to_string(early.path().join("power.quit-before")).unwrap(),
            "no\n",
            "late quit during the 0.2 s delay must still be caught as wrong order"
        );

        let ordered = tempfile::tempdir().unwrap();
        std::fs::write(ordered.path().join("run-game.quit"), "quit\n").unwrap();
        let status = Command::new("/bin/sh").args(["-c", &poweroff_cmd(ordered.path())]).status().unwrap();
        assert!(status.success());
        assert_eq!(std::fs::read_to_string(ordered.path().join("power.log")).unwrap(), "poweroff\n");
        assert_eq!(std::fs::read_to_string(ordered.path().join("power.quit-before")).unwrap(), "yes\n");
    }

    /// The cartridge's game with Quick quit on: HOME + START is its Quit too, which powers off after the game has ended.
    #[test]
    fn quick_quit_powers_off_after_the_cartridges_game() {
        let mut ui = cartridge_driver("cartridge-quick-quit", false);
        ui.wait(|d| d.card.tmp.join("run-game.started").exists());
        // Read when the keys go down, so written after the start is as good as before it.
        let settings = ui.card.tmp.join("data/game-settings/gb");
        std::fs::create_dir_all(&settings).unwrap();
        std::fs::write(settings.join("Lone Cart (World).json"), r#"{"hk_quit":"on"}"#).unwrap();
        ui.send("homedown\nstart\nhomeup");
        assert_eq!(ui.written("power.log"), "poweroff\n");
        assert_eq!(std::fs::read_to_string(ui.card.tmp.join("power.quit-before")).ok().as_deref(), Some("yes\n"), "the game ended first: {}", ui.log());
    }

    /// Reads what pocket-ui sends pocket-core's command pipe, on a thread that ends with this value. In pocket-core's place it
    /// answers an order to quit, with that order's number, and ends the game that stands in for it (`Driver::start`).
    struct Commands {
        text: std::sync::Arc<std::sync::Mutex<String>>,
        /// The pipe, open for reading and writing: opening it never waits for the other end, and the reader never sees it closed.
        pipe: std::fs::File,
        reader: Option<std::thread::JoinHandle<()>>,
    }

    impl Commands {
        /// The byte that ends the reader; no command has it.
        const END: u8 = 4;

        fn listen(fifo: &Path) -> Commands {
            use std::io::Read;
            let c = std::ffi::CString::new(fifo.to_str().unwrap()).unwrap();
            assert_eq!(unsafe { libc::mkfifo(c.as_ptr(), 0o600) }, 0);
            let pipe = std::fs::OpenOptions::new().read(true).write(true).open(fifo).unwrap();
            let text = std::sync::Arc::new(std::sync::Mutex::new(String::new()));
            let (mut from, heard) = (pipe.try_clone().unwrap(), text.clone());
            let folder = fifo.parent().unwrap().to_path_buf();
            let reader = std::thread::spawn(move || {
                let mut buf = [0; 4096];
                while let Ok(n) = from.read(&mut buf) {
                    let end = buf[..n].iter().position(|b| *b == Commands::END);
                    let said = String::from_utf8_lossy(&buf[..end.unwrap_or(n)]).into_owned();
                    heard.lock().unwrap().push_str(&said);
                    let game = std::fs::read_to_string(folder.join("run-game.pid")).ok().and_then(|p| p.trim().parse::<i32>().ok());
                    for (order, pid) in said.lines().filter_map(|l| l.strip_prefix("quit ")?.split_once(' ')).zip(game) {
                        std::fs::write(folder.join("exit.new"), format!("{pid} saved - ended {}\n", order.1)).unwrap();
                        std::fs::rename(folder.join("exit.new"), folder.join("pocket-core.exit")).unwrap();
                        unsafe { libc::kill(pid, libc::SIGTERM) };
                    }
                    if end.is_some() {
                        break;
                    }
                }
            });
            Commands { text, pipe, reader: Some(reader) }
        }

        /// The kinds of the numbered orders pocket-ui sent the game, in order.
        fn quits(&self) -> Vec<String> {
            orders(&self.text.lock().unwrap()).into_iter().map(|(kind, _)| kind).collect()
        }
    }

    impl Drop for Commands {
        fn drop(&mut self) {
            let woken = self.pipe.write_all(&[Commands::END]);
            if let Some(reader) = self.reader.take() {
                if woken.is_ok() {
                    let _ = reader.join();
                }
            }
        }
    }

    /// The reader of a fixture's command pipe has ended with it, whether or not anything was ever sent.
    #[test]
    fn a_fixtures_command_reader_ends_with_it() {
        let dir = tempfile::tempdir().unwrap();
        for sent in [false, true] {
            let fifo = dir.path().join(format!("cmd-{sent}"));
            let commands = Commands::listen(&fifo);
            if sent {
                std::fs::OpenOptions::new().write(true).open(&fifo).unwrap().write_all(b"pause\nquit battery 7\n").unwrap();
                let until = Instant::now() + test_clock::timeout(Duration::from_secs(30));
                while commands.quits().is_empty() && Instant::now() < until {
                    std::thread::sleep(Duration::from_millis(5));
                }
                assert_eq!(commands.quits(), ["battery"]);
            }
            // The reader holds the only other reference.
            let text = std::sync::Arc::downgrade(&commands.text);
            drop(commands);
            assert!(text.upgrade().is_none(), "sent={sent}: the reader is still there");
        }
    }

    /// A Game Boy game running in a stand-in for `emulator`, its Quick quit set to `hk_quit`, and what pocket-ui sends
    /// pocket-core's command pipe. RetroArch's end, `pkill`, is noted in `bin/pkill.log`. `prepare` adds files.
    fn quick_quit_driver(name: &str, emulator: &'static str, hk_quit: &str, settings: &str, prepare: impl FnOnce(&Path)) -> (Driver, Commands) {
        let mut commands = None;
        let mut d = Driver::start(name, true, |tmp, cmd| {
            std::fs::write(tmp.join("data/curator.json"), r#"{"lens":false}"#).unwrap();
            std::fs::write(tmp.join("data/settings.json"), format!(r#"{{"onboarded":true,"seen_version":"9.9.9","motion":"off","art":"off",{settings}}}"#)).unwrap();
            let own = tmp.join("data/game-settings/gb");
            std::fs::create_dir_all(&own).unwrap();
            std::fs::write(own.join("Tobu Tobu Girl (World).json"), format!(r#"{{"hk_quit":"{hk_quit}"}}"#)).unwrap();
            let host = tmp.join("pocket-core-stand-in");
            if emulator == "pocket-core" {
                std::fs::write(&host, "").unwrap();
            } else {
                let cfg = tmp.join("es_systems.cfg");
                let text = std::fs::read_to_string(&cfg).unwrap().replace("</command>", "</command><emulators><emulator name=\"retroarch\"><cores><core default=\"true\">gambatte</core></cores></emulator></emulators>");
                std::fs::write(cfg, text).unwrap();
            }
            commands = Some(Commands::listen(&tmp.join("pocket-core.cmd")));
            // RetroArch is ended with pkill: this one only writes down that it was asked, no process of the host is touched.
            let bin = tmp.join("bin");
            std::fs::create_dir_all(&bin).unwrap();
            executable(&bin.join("pkill"), "#!/bin/sh\necho \"pkill $*\" >> \"$0.log\"\n");
            cmd.env("PATH", format!("{}:{}", bin.display(), std::env::var("PATH").unwrap_or_default()))
                .env("POCKETUI_HOST_BIN", host)
                .env("POCKETUI_STATES", tmp.join("states"))
                .env("POCKET_CORE_TEST", "1")
                .env("TMPDIR", tmp);
            prepare(tmp);
        });
        // Home's console first; a child's shelf and Easy list the games at once.
        if d.wait_frame(|f| f.contains("Game Boy") || f.contains("Tobu Tobu Girl")).contains("Tobu Tobu Girl") {
            d.send("a");
        } else {
            d.send("a");
            d.sees("Tobu Tobu Girl");
            d.send("a");
        }
        d.wait(|d| matches!(std::fs::read_to_string(d.card.tmp.join("run-game.started")).as_deref(), Ok("started\n")));
        assert!(d.log().contains(&format!("(emulator {emulator}")), "{}", d.log());
        (d, commands.unwrap())
    }

    const SHELF: &str = r#""theme":"shelf""#;

    /// Quick quit is off unless the player switched it on: HOME + START does nothing then, not even open the menu when HOME
    /// is let go, and a HOME tap still opens it.
    #[test]
    fn home_and_start_do_nothing_until_quick_quit_is_switched_on() {
        let (mut d, said) = quick_quit_driver("quick-quit-off", "pocket-core", "off", SHELF, |_| {});
        d.send("homedown\nstart\nhomeup");
        let frame = d.frame();
        assert!(!frame.contains("Continue") && !frame.contains("Save & quit"), "no menu: {frame}");
        d.send("home");
        d.sees("Save & quit");
        assert!(said.quits().is_empty(), "nothing quit the game: {:?}", said.quits());
        assert!(!d.card.tmp.join("run-game.quit").exists());
    }

    /// Quick quit on: HOME + START quits as the pause menu's Quit does, with the moment kept or left out as Continue where I
    /// quit says, asked once, and letting go of HOME opens nothing: the shelf is back once the game has ended.
    #[test]
    fn quick_quit_ends_the_game_once_and_follows_continue_where_i_quit() {
        for (name, settings, nosave) in [("quick-quit-keep", SHELF, false), ("quick-quit-nosave", r#""theme":"shelf","forget_where_quit":true"#, true)] {
            let (mut d, said) = quick_quit_driver(name, "pocket-core", "on", settings, |_| {});
            d.send("homedown\nstart\nhomeup");
            d.wait(|_| !said.quits().is_empty());
            d.wait(|d| matches!(std::fs::read_to_string(d.card.tmp.join("run-game.quit")).as_deref(), Ok("quit\n")));
            let shelf = d.wait_frame(|f| f.contains("Tobu Tobu Girl") && !f.contains("Saving"));
            assert!(!shelf.contains("Save & quit"), "{name}: no pause menu on the shelf: {shelf}");
            let quits = said.quits();
            assert_eq!(quits.len(), 1, "{name}: {quits:?}");
            assert_eq!(quits[0] == "battery", nosave, "{name}: {quits:?}");
        }
    }

    /// Easy keeps the shortcut a player switched on, over its own short pause screen too.
    #[test]
    fn quick_quit_works_on_the_easy_look() {
        let (mut d, said) = quick_quit_driver("quick-quit-easy", "pocket-core", "on", r#""theme":"big""#, |_| {});
        d.send("homedown\nstart\nhomeup");
        d.wait(|_| !said.quits().is_empty());
        assert_eq!(said.quits().len(), 1, "{:?}", said.quits());
    }

    /// The card refuses the game's saves: Quick quit asks first, as Quit does, and nothing has quit until the answer.
    #[test]
    fn quick_quit_asks_first_while_saves_fail() {
        let (mut d, said) = quick_quit_driver("quick-quit-trouble", "pocket-core", "on", SHELF, |tmp| std::fs::write(tmp.join("pocket-core.save-trouble"), "full").unwrap());
        d.send("homedown\nstart\nhomeup");
        d.sees(pocket_ui::save_trouble::QUESTION);
        assert!(said.quits().is_empty(), "asked before it quits: {:?}", said.quits());
        // The first row is Keep playing: A goes back into the game.
        d.send("a");
        d.wait(|d| !d.frame().contains(pocket_ui::save_trouble::QUESTION));
        assert!(said.quits().is_empty() && !d.card.tmp.join("run-game.quit").exists(), "the game goes on: {:?}", said.quits());
    }

    /// Never in Kids Mode: a child's game goes on, whatever the console's settings say.
    #[test]
    fn quick_quit_is_off_in_kids_mode() {
        let (mut d, said) = quick_quit_driver("quick-quit-kids", "pocket-core", "on", SHELF, |tmp| {
            let game = tmp.join("gb/Tobu Tobu Girl (World).gb");
            std::fs::write(tmp.join("data/kids.json"), serde_json::json!({"on": true, "pin": "0000", "games": [game], "theme": "blue"}).to_string()).unwrap();
        });
        d.send("homedown\nstart\nhomeup");
        // Not even the pause screen came, which is Quit's first step; a tap still opens it.
        let frame = d.frame();
        assert!(!frame.contains("Stop"), "no pause screen: {frame}");
        d.send("home");
        d.sees("Stop");
        assert!(said.quits().is_empty() && !d.card.tmp.join("run-game.quit").exists(), "{:?}", said.quits());
    }

    /// HOME let go while the screen is off: the game goes on in the dark and nobody passes the release on. Awake again, START is
    /// START, however long HOME was held before; HOME + START then quits once.
    #[test]
    fn quick_quit_forgets_a_home_let_go_in_the_dark() {
        let (mut d, said) = quick_quit_driver("quick-quit-dark", "pocket-core", "on", SHELF, |_| {});
        d.send("homedown\ndark\nhomeup");
        // Another button wakes the screen, and is used up by it.
        d.send("b");
        d.wait(|d| d.log().contains("sleep: awake ("));
        // Presses count again a moment after waking (`WAKE_QUIET`): R1 gets through once they do.
        std::thread::sleep(Duration::from_millis(900));
        d.send("start");
        let frame = d.frame();
        assert!(!frame.contains("Saving") && !frame.contains("Continue"), "START alone: {frame}");
        assert!(!d.log().contains("ignored Start"), "START came after the quiet time: {}", d.log());
        assert!(said.quits().is_empty() && !d.card.tmp.join("run-game.quit").exists(), "{:?}", said.quits());
        d.send("homedown\nstart\nhomeup");
        d.wait(|d| matches!(std::fs::read_to_string(d.card.tmp.join("run-game.quit")).as_deref(), Ok("quit\n")));
        assert_eq!(said.quits().len(), 1, "{:?}", said.quits());
    }

    /// Two players: HOME on one controller and START on the other quit nothing, whichever has HOME. On one controller they do,
    /// also when its two buttons come from two devices (the handheld's pad and its keys), and once.
    #[test]
    fn quick_quit_takes_both_buttons_on_one_controller() {
        let (mut d, said) = quick_quit_driver("quick-quit-pads", "pocket-core", "on", SHELF, |_| {});
        d.send("tconnect 11 builtin Pocket\ntconnect 12 bt:quick-quit Pro Controller\ntconnect 13 builtin Pocket keys");
        for (home, start) in [(11, 12), (12, 11), (12, 13)] {
            d.send(&format!("tbtn {home} home down\ntbtn {start} start down\ntbtn {start} start up\ntbtn {home} home up"));
            let frame = d.frame();
            assert!(!frame.contains("Saving") && !frame.contains("Continue"), "HOME on {home}, START on {start}: {frame}");
            assert!(said.quits().is_empty() && !d.card.tmp.join("run-game.quit").exists(), "HOME on {home}, START on {start}: {:?}", said.quits());
        }
        d.send("tbtn 13 home down\ntbtn 11 start down\ntbtn 11 start up\ntbtn 13 home up");
        d.wait(|d| matches!(std::fs::read_to_string(d.card.tmp.join("run-game.quit")).as_deref(), Ok("quit\n")));
        assert_eq!(said.quits().len(), 1, "{:?}", said.quits());
    }

    /// Two controllers for a running game: the handheld's pad (11) and its keys (13) as one, another player's (12).
    const TWO_CONTROLLERS: &str = "tconnect 11 builtin Pocket\ntconnect 12 bt:shortcuts Pro Controller\ntconnect 13 builtin Pocket keys";
    /// HOME and the other button on two controllers, and on two devices of one.
    const APART: [(u8, u8); 3] = [(11, 12), (12, 11), (12, 13)];
    const TOGETHER: [(u8, u8); 2] = [(11, 13), (13, 11)];

    fn home_and(home: u8, other: u8, button: &str) -> String {
        format!("tbtn {home} home down\ntbtn {other} {button} down\ntbtn {other} {button} up\ntbtn {home} home up")
    }

    /// HOME + SELECT (Recent games) and HOME + X (Zoom, switched on): both buttons on one controller, read as one device or
    /// two. Two players' own buttons open nothing, and the game is not paused. The stand-in makes no picture to
    /// enlarge, so Zoom ends on the ordinary pause menu (`zoom_picture_came`), which these keys open in no other way; where
    /// another run left one, it is the Zoom page.
    #[test]
    fn recent_games_and_zoom_take_both_buttons_on_one_controller() {
        for (button, pages) in [("select", ["Recent games"; 2]), ("x", ["Save & quit", "2x / 3x"])] {
            let open = |frame: &str| pages.iter().any(|p| frame.contains(p));
            for (home, other) in TOGETHER {
                let (mut d, said) = quick_quit_driver(&format!("home-{button}-{home}"), "pocket-core", "off", SHELF, |tmp| {
                    std::fs::write(tmp.join("data/game-settings/gb/Tobu Tobu Girl (World).json"), r#"{"hk_zoom":"on"}"#).unwrap();
                });
                d.send(TWO_CONTROLLERS);
                let paused = |said: &Commands| said.text.lock().unwrap().lines().any(|l| l.starts_with("pause"));
                for (home, other) in APART {
                    d.send(&home_and(home, other, button));
                    let frame = d.frame();
                    assert!(!open(&frame) && !frame.contains("Continue"), "HOME on {home}, {button} on {other}: {frame}");
                    assert!(!paused(&said), "HOME on {home}, {button} on {other}: {}", said.text.lock().unwrap());
                }
                d.send(&home_and(home, other, button));
                d.wait_frame(open);
                d.wait(|_| paused(&said));
            }
        }
    }

    /// HOME + A in a RetroArch game, pocket-ui's screenshot: both buttons on one controller, read as one device or two, and one
    /// picture per press. The screen's reader, `grim`, only notes here that it was asked.
    #[test]
    fn the_screenshot_takes_both_buttons_on_one_controller() {
        let (mut d, _said) = quick_quit_driver("home-a", "retroarch", "off", SHELF, |tmp| {
            retroarch_files(tmp, true);
            executable(&tmp.join("bin/grim"), "#!/bin/sh\necho \"grim $*\" >> \"$0.log\"\nexit 1\n");
        });
        // As a PNG: the pause menu's own picture of the screen is another format.
        let shots = |d: &Driver| std::fs::read_to_string(d.card.tmp.join("bin/grim.log")).unwrap_or_default().matches("-t png").count();
        d.send(TWO_CONTROLLERS);
        for (home, other) in APART {
            d.send(&home_and(home, other, "a"));
        }
        // The first pictures there are come from one controller's presses.
        for (n, (home, other)) in TOGETHER.into_iter().enumerate() {
            d.frame();
            assert_eq!(shots(&d), n, "before HOME on {home}, A on {other}");
            d.send(&home_and(home, other, "a"));
            d.wait(|d| shots(d) > n);
            // Done with this one: the thread takes one at a time.
            d.wait(|d| d.log().matches("Screenshot not saved").count() > n);
        }
        assert_eq!(shots(&d), TOGETHER.len());
    }

    /// The files a RetroArch start reads and writes, in the card's folder: ROCKNIX's hotkeys with quit on HOME + START, and the
    /// pad's autoconfig when it has one.
    fn retroarch_files(tmp: &Path, autoconfig: bool) {
        std::fs::write(tmp.join("retroarch.cfg"), "input_enable_hotkey_btn = \"10\"\ninput_exit_emulator_btn = \"9\"\n").unwrap();
        std::fs::write(tmp.join("system.cfg"), "system.autohotkeys=1\n").unwrap();
        std::fs::write(tmp.join("devices"), "N: Name=\"H700 Gamepad\"\nH: Handlers=event1 js0\n").unwrap();
        std::fs::create_dir_all(tmp.join("joypads")).unwrap();
        if autoconfig {
            std::fs::write(tmp.join("joypads/H700 Gamepad.cfg"), "input_enable_hotkey_btn = \"10\"\ninput_start_btn = \"9\"\ninput_exit_emulator_btn = \"9\"\n").unwrap();
        }
    }

    /// The running RetroArch game's list of shortcuts: HOME, Options (Runs on), Shortcuts.
    fn open_retroarch_shortcuts(d: &mut Driver) {
        d.send("home");
        d.sees("Continue");
        d.send("down\ndown\ndown\na");
        d.sees("Runs on");
        // Down to the Shortcuts row, which its explanation names.
        for _ in 0..20 {
            if d.frame().contains(pocket_ui::shortcut_list::ROW_DESC) {
                break;
            }
            d.send("down");
        }
        d.send("a");
        d.sees("Recent games");
    }

    /// What that list says about Quit, its last line.
    fn retroarch_quit_line(d: &mut Driver) -> String {
        open_retroarch_shortcuts(d);
        d.send("up");
        d.sees("RetroArch saves your spot")
    }

    /// A RetroArch game: one press ends it, asked for once, through pocket-ui's own way to end RetroArch.
    #[test]
    fn quick_quit_ends_a_retroarch_game_once() {
        let (mut d, said) = quick_quit_driver("quick-quit-ra", "retroarch", "on", SHELF, |tmp| retroarch_files(tmp, true));
        assert!(std::fs::read_to_string(d.card.tmp.join("retroarch.cfg")).unwrap().contains("input_exit_emulator_btn = \"100\""), "RetroArch's own quit is off");
        d.send("homedown\nstart\nhomeup");
        d.wait(|d| d.card.tmp.join("bin/pkill.log").exists());
        d.wait(|d| matches!(std::fs::read_to_string(d.card.tmp.join("run-game.quit")).as_deref(), Ok("quit\n")));
        assert_eq!(std::fs::read_to_string(d.card.tmp.join("bin/pkill.log")).unwrap(), "pkill -TERM retroarch\n");
        assert!(said.quits().is_empty(), "no command for pocket-core: {:?}", said.quits());
    }

    /// Where RetroArch's own quit couldn't be taken off HOME + START (here the pad has no autoconfig), the keys stay its own:
    /// pocket-ui does not quit beside it, and the list of shortcuts says how many presses it takes.
    #[test]
    fn quick_quit_leaves_the_keys_to_retroarch_when_its_quit_stays_on() {
        let (mut d, said) = quick_quit_driver("quick-quit-ra-own", "retroarch", "on", SHELF, |tmp| retroarch_files(tmp, false));
        assert!(std::fs::read_to_string(d.card.tmp.join("retroarch.cfg")).unwrap().contains("input_exit_emulator_btn = \"9\""), "RetroArch's own quit stays");
        d.send("homedown\nstart\nhomeup");
        let frame = d.frame();
        assert!(!frame.contains("Continue") && !frame.contains("Save & quit"), "no menu: {frame}");
        let line = retroarch_quit_line(&mut d);
        assert!(line.contains("Press twice to quit"), "{line}");
        assert!(!d.card.tmp.join("bin/pkill.log").exists() && !d.card.tmp.join("run-game.quit").exists(), "{}", d.log());
        assert!(said.quits().is_empty(), "{:?}", said.quits());

        let (mut d, _said) = quick_quit_driver("quick-quit-ra-list", "retroarch", "on", SHELF, |tmp| retroarch_files(tmp, true));
        let line = retroarch_quit_line(&mut d);
        assert!(line.contains("Press once to quit"), "{line}");
    }

    /// Quick quit was on at an earlier start, which took RetroArch's quit off, and is off now that the pad's autoconfig is missing:
    /// RetroArch has its quit back and the list says two presses. Where nothing knows its button any more, the list has no Quit.
    #[test]
    fn retroarch_has_its_quit_back_once_quick_quit_is_off() {
        // 99 is a button no pad has: a broken file, which knows nothing.
        for (kept, button) in [(true, Some("9")), (false, None), (false, Some("99"))] {
            let (mut d, _said) = quick_quit_driver(&format!("quick-quit-ra-back-{}", button.unwrap_or("none")), "retroarch", "off", SHELF, |tmp| {
                retroarch_files(tmp, false);
                std::fs::write(tmp.join("retroarch.cfg"), "input_enable_hotkey_btn = \"10\"\ninput_exit_emulator_btn = \"100\"\n").unwrap();
                std::fs::write(tmp.join("system.cfg"), "system.autohotkeys=0\n").unwrap();
                if let Some(button) = button {
                    std::fs::write(tmp.join(pocket_ui::ra_hotkeys::QUIT_FILE), format!("input_exit_emulator_btn = \"{button}\"\n")).unwrap();
                }
            });
            let cfg = std::fs::read_to_string(d.card.tmp.join("retroarch.cfg")).unwrap();
            assert!(cfg.contains(if kept { "input_exit_emulator_btn = \"9\"" } else { "input_exit_emulator_btn = \"100\"" }), "{cfg}");
            assert_eq!(std::fs::read_to_string(d.card.tmp.join("system.cfg")).unwrap().trim(), "system.autohotkeys=1");
            if kept {
                let line = retroarch_quit_line(&mut d);
                assert!(line.contains("Press twice to quit"), "{line}");
            } else {
                open_retroarch_shortcuts(&mut d);
                d.send("up");
                let list = d.sees("RetroArch's own settings.");
                assert!(!list.contains("HOME + START"), "{list}");
            }
        }
    }

    /// A save RetroArch is still writing: HOME + START waits as the pause menu's Quit does, on the menu, and nothing ends the game.
    #[test]
    fn quick_quit_waits_for_a_save_retroarch_is_still_writing() {
        let (mut d, _said) = quick_quit_driver("quick-quit-ra-save", "retroarch", "on", SHELF, |tmp| {
            retroarch_files(tmp, true);
            std::fs::create_dir_all(tmp.join("states/gb")).unwrap();
        });
        d.send("home");
        d.sees("Continue");
        // Save, back in the game, and the keys while the save is being looked for (`ra_state`, some seconds without a RetroArch).
        d.send("down\na\nhomedown\nstart\nhomeup");
        d.sees("Save & quit");
        d.sees(pocket_ui::ra_state::Action::Save.unconfirmed());
        assert!(!d.card.tmp.join("bin/pkill.log").exists() && !d.card.tmp.join("run-game.quit").exists(), "{}", d.log());
    }

    /// The pause menu's Shelf ends the cartridge's game and keeps the Pocket on, on the shelf with every game.
    #[test]
    fn cartridge_mode_shelf_in_the_pause_menu_keeps_the_handheld_on() {
        let mut ui = cartridge_driver("cartridge-shelf", false);
        ui.wait(|d| d.card.tmp.join("run-game.started").exists());
        ui.send("home");
        ui.sees("Shelf");
        // Shelf is right above Quit: Up twice from Continue.
        ui.send("up\nup\na");
        ui.wait(|d| matches!(std::fs::read_to_string(d.card.tmp.join("run-game.quit")).as_deref(), Ok("quit\n")));
        ui.wait(|d| d.log().contains("game exited"));
        let shelf = ui.sees("Game Boy");
        assert!(!shelf.contains("Power off"), "{shelf}");
        assert!(!ui.card.tmp.join("power.log").exists(), "the Pocket stays on: {}", ui.log());
        assert!(ui.log().contains("cartridge mode: Shelf"), "{}", ui.log());
    }

    /// A button held at power on shows the shelf; the game doesn't start.
    #[test]
    fn cartridge_mode_a_button_held_at_the_start_shows_the_shelf() {
        let mut ui = cartridge_driver("cartridge-held", true);
        ui.sees("Game Boy");
        ui.wait(|d| d.log().contains("cartridge mode: the shelf, a button was held"));
        assert!(!ui.card.tmp.join("run-game.started").exists(), "{}", ui.log());
    }

    /// The FIFO's `play <system> <file>` starts a game through the shelf's own launch on every Linux build (the route starts
    /// of docs/DEVICE-TESTS.md "Emulator routes on hardware"), and only a file below a `.pocket-ui-test` folder: an owner's
    /// game elsewhere on the card is never started by it.
    #[test]
    fn the_fifo_play_starts_only_a_test_copy_through_the_shelf_launch() {
        let mut ui = Driver::new("fifo-play", true);
        ui.sees("Game Boy");
        let owner = ui.card.tmp.join("gb/Tobu Tobu Girl (World).gb");
        ui.send(&format!("play gb {}", owner.display()));
        let test = ui.card.tmp.join(".pocket-ui-test/gb/pocketcheck.gb");
        std::fs::create_dir_all(test.parent().unwrap()).unwrap();
        std::fs::copy(&owner, &test).unwrap();
        ui.send(&format!("play gb {}", test.display()));
        ui.wait(|d| matches!(std::fs::read_to_string(d.card.tmp.join("run-game.started")).as_deref(), Ok("started\n")));
        let log = ui.log();
        let launches: Vec<_> = log.lines().filter(|l| l.starts_with("launch gb ")).collect();
        assert_eq!(launches.len(), 1, "only the test copy starts: {launches:?}");
        assert!(launches[0].contains("pocketcheck.gb") && launches[0].contains("(emulator "), "{launches:?}");
    }

    /// One game at a time (RG556 01.12.2026: a second ARMSX2 started beside the first and the new game's resume talked to
    /// the old process): a start while a game runs is refused and logged; the running game keeps playing alone.
    #[test]
    fn a_second_start_while_a_game_runs_is_refused() {
        let mut ui = Driver::new("second-start", true);
        ui.sees("Game Boy");
        let owner = ui.card.tmp.join("gb/Tobu Tobu Girl (World).gb");
        let dir = ui.card.tmp.join(".pocket-ui-test/gb");
        std::fs::create_dir_all(&dir).unwrap();
        let (first, second) = (dir.join("first.gb"), dir.join("second.gb"));
        std::fs::copy(&owner, &first).unwrap();
        std::fs::copy(&owner, &second).unwrap();
        ui.send(&format!("play gb {}", first.display()));
        ui.wait(|d| matches!(std::fs::read_to_string(d.card.tmp.join("run-game.started")).as_deref(), Ok("started\n")));
        ui.wait(|d| d.log().contains("launch gb ") && d.log().contains("first.gb"));
        ui.send(&format!("play gb {}", second.display()));
        ui.wait(|d| d.log().contains("launch refused: "));
        let log = ui.log();
        let launches: Vec<_> = log.lines().filter(|l| l.starts_with("launch gb ")).collect();
        assert_eq!(launches.len(), 1, "only the first game starts: {launches:?}");
        assert!(launches[0].contains("first.gb"), "{launches:?}");
        let refused = log.lines().find(|l| l.starts_with("launch refused: ")).unwrap();
        assert!(refused.contains("first.gb") && refused.contains("second.gb"), "{refused}");
        assert!(!ui.card.tmp.join("run-game.quit").exists(), "the running game was not stopped: {log}");
    }

    /// The whole way of "Game options": card (X), START, change the frame, B, play, and the file the game starts with says the
    /// same: pocket-core reads it with `GameSettings::load`, as the pause menu does (one source of truth).
    #[test]
    fn this_game_changes_the_frame_from_the_card_and_the_game_starts_with_it() {
        let mut ui = Driver::new("this-game", true);
        ui.sees("Game Boy");
        // Into the system's list, X for the card, START for the page: two presses from the list.
        ui.send("a\nx");
        // The card or the 3D case; START opens Game options from both.
        ui.wait_frame(|f| f.contains("START") || f.contains("Turn over"));
        ui.send("start");
        let page = ui.sees("Game options · Game Boy");
        for row in ["Picture", "Controls", "Speed & shortcuts", "Runs on"] {
            assert!(page.contains(row), "{row} is missing: {page}");
        }
        // Enter Picture (second row), then Scaling, Look, Frame: one to the right is Auto.
        ui.send("down\na");
        let pic = ui.sees("Picture · Game Boy");
        for row in ["Screen scaling", "Look", "Screen frame"] {
            assert!(pic.contains(row), "{row} is missing: {pic}");
        }
        ui.send("down\ndown\nright");
        // The value between its drawn arrows (`kit::row_value`), recorded as "‹" and "›".
        ui.sees("\u{2039}\nAuto\n\u{203a}");
        let rom = ui.card.tmp.join("gb/Tobu Tobu Girl (World).gb");
        let data = ui.card.tmp.join("data");
        let file = data.join("game-settings/gb/Tobu Tobu Girl (World).json");
        ui.wait(|_| file.exists());
        assert!(std::fs::read_to_string(&file).unwrap().contains("\"frame\": \"auto\""), "{}", std::fs::read_to_string(&file).unwrap());
        let loaded = pocket_ui::options::GameSettings::load(&data, "gb", &rom);
        assert_eq!(loaded.effective()["frame"], "auto");
        assert_eq!(loaded.level, pocket_ui::options::Level::Game);
        // Back to Game options, then back to the card, play: the game starts, and the page still says the same afterwards.
        ui.send("b\nb");
        ui.sees("3D Box");
        ui.send("a\na");
        ui.wait(|d| matches!(std::fs::read_to_string(d.card.tmp.join("run-game.started")).as_deref(), Ok("started\n")));
        ui.send("home");
        ui.sees("Quit");
        ui.send("up\na");
        ui.wait(|d| matches!(std::fs::read_to_string(d.card.tmp.join("run-game.quit")).as_deref(), Ok("quit\n")));
        ui.sees("Game Boy");
        ui.send("x");
        ui.wait_frame(|f| f.contains("START") || f.contains("Turn over"));
        ui.send("start");
        let overview = ui.sees("This game has its own settings.");
        assert!(overview.contains("Reset game options"), "{overview}");
        ui.send("down\na\ndown\ndown");
        let again = ui.sees("\u{2039}\nAuto\n\u{203a}");
        assert!(again.contains("Picture · Game Boy"), "{again}");
    }

    /// The frames are named after the consoles they draw (DMG, GB Pocket, GBC …), a console's own frames come only with it,
    /// and each name and its finish row stand whole on the page, none cut short.
    #[test]
    fn this_game_frame_names_are_whole_and_belong_to_the_console() {
        let mut ui = Driver::new("frame-names", true);
        ui.sees("Game Boy");
        ui.send("a\nx");
        // The card or the 3D case; START opens Game options from both.
        ui.wait_frame(|f| f.contains("START") || f.contains("Turn over"));
        ui.send("start\ndown\na\ndown\ndown");
        // Game Boy: none, then Auto, Console (with its Game Boy model), Ambient, the three Game Boys, then the
        // TVs; no GBA, DS or PSP between.
        for (name, row) in [("Auto", None), ("Console", Some("Game Boy model")), ("Ambient", None), ("DMG", Some("DMG colour")), ("GB Pocket", Some("GB Pocket finish")), ("GBC", Some("GBC colour")), ("CRT", Some("TV cabinet"))] {
            ui.send("right");
            let page = ui.sees(&format!("\u{2039}\n{name}\n\u{203a}"));
            if let Some(row) = row {
                assert!(page.contains(row), "{row} is missing under {name}: {page}");
            }
            assert!(!page.contains('\u{2026}'), "{name}: something is cut short: {page}");
        }
    }

    /// Every `send` is its own open/write/close on the FIFO. The UI must lose none of them and never hand the writer a
    /// "Broken pipe" in between (the FIFO used to reach EOF after each writer and was reopened; flaky under load).
    #[test]
    fn separate_fifo_writes_never_lose_a_command_or_break_the_pipe() {
        let mut ui = Driver::new("fifo-writes", true);
        // Back to back, as `send` then `sees` do in the journeys: the next writer opens right after the last one closed.
        for _ in 0..2000 {
            ui.send("up");
        }
        ui.frame();
    }

    fn controller_words(ui: &mut Driver) -> String {
        ui.frame().split_whitespace().collect::<Vec<_>>().join(" ")
    }

    fn controller_sees(ui: &mut Driver, expected: &str) -> String {
        let mut words = String::new();
        ui.wait(|ui| {
            words = controller_words(ui);
            words.contains(expected)
        });
        words
    }

    fn controller_capture_page() -> Driver {
        let mut ui = Driver::new("controller-hotplug", true);
        ui.send("tconnect 11 builtin Pocket\ntconnect 12 bt:freeze-proof Pro Controller\nstart");
        controller_sees(&mut ui, "Layout"); // START: Look's rows
        ui.send("r1\nr1"); // Look -> Screen & sound -> Controls
        controller_sees(&mut ui, "Buttons");
        ui.send("down\na"); // Controller setup (row 1 in Controls)
        controller_sees(&mut ui, "Choose a controller");
        ui.send("right"); // external pad, header selected
        controller_sees(&mut ui, "Pro Controller");
        ui.send("down\ndown\na"); // skip external Pause menu row, capture the bottom button
        controller_sees(&mut ui, "HOME on any pad cancels");
        ui
    }

    /// A controller vanishes in the capture page, returns under a fresh source, and can be set up again. Frames,
    /// the Pocket's B and the timer must still run; an abandoned capture must never write a layout.
    #[test]
    fn controller_capture_survives_disconnect_and_reconnect() {
        let mut ui = controller_capture_page();
        ui.send("tdisconnect 12");
        controller_sees(&mut ui, "Controller disconnected. Reconnect and try again.");
        assert!(!ui.card.tmp.join("data/controllers.json").exists());
        ui.send("tconnect 13 bt:freeze-proof Pro Controller\na");
        controller_sees(&mut ui, "HOME on any pad cancels");
        ui.send("tbtn 11 b down\ntbtn 11 b up");
        assert!(!controller_words(&mut ui).contains("HOME on any pad cancels"));
        ui.send("a");
        controller_sees(&mut ui, "HOME on any pad cancels");
        controller_sees(&mut ui, "No button pressed. Nothing changed.");
        assert!(!ui.card.tmp.join("data/controllers.json").exists());
        ui.send("a\ntbtn 13 l2 down\ntbtn 13 l2 up");
        controller_sees(&mut ui, "Buttons swapped. Every action still has a button.");
        let profiles = pocket_ui::pad::bindings::Profiles::load(&ui.card.tmp.join("data"));
        assert_eq!(profiles.layout("bt:freeze-proof").role(pocket_ui::pad::Button::L2), pocket_ui::pad::Button::South);
        // B: back to its own row in Controls (it was a row of Buttons until the tree of 2026-11-13).
        ui.send("b");
        controller_sees(&mut ui, "Test buttons");
    }

    #[test]
    #[ignore = "requires root and /dev/uinput; creates only its own gamepad and event node"]
    fn uinput_disconnect_during_controller_capture_keeps_ui_alive() {
        use evdev::{uinput::VirtualDevice, AttributeSet, Device, InputEvent, KeyCode};
        use pocket_ui::pad::{Button, PadEvent};
        struct Pad {
            dev: Option<VirtualDevice>, node: std::path::PathBuf, created: bool,
            rx: std::sync::mpsc::Receiver<PadEvent>, reader: Option<std::thread::JoinHandle<pocket_ui::pad::PumpEnd>>,
        }
        impl Pad {
            fn new(source: usize) -> Self {
                use std::os::unix::ffi::OsStrExt;
                // Capabilities saved from the Lite 2 in S mode: KEY=ffff000000000000 0 0 0 0,
                // ABS=3001b, bus 0005, VID/PID 057e:2009, version 0001 (hid-generic).
                let mut builder = VirtualDevice::builder().unwrap().name("Pro Controller")
                    .input_id(evdev::InputId::new(evdev::BusType::BUS_BLUETOOTH, 0x057e, 0x2009, 1))
                    .with_keys(&AttributeSet::from_iter((304..=319).map(KeyCode))).unwrap();
                for code in [0, 1, 3, 4, 16, 17] {
                    let (lo, hi) = if code >= 16 { (-1, 1) } else { (-32767, 32767) };
                    builder = builder.with_absolute_axis(&evdev::UinputAbsSetup::new(evdev::AbsoluteAxisCode(code), evdev::AbsInfo::new(0, lo, hi, 0, 0, 0))).unwrap();
                }
                let mut dev = builder.build().unwrap();
                let node = dev.enumerate_dev_nodes_blocking().unwrap().next().unwrap().unwrap();
                let created = !node.exists();
                if created {
                    let ids = std::fs::read_to_string(dev.get_syspath().unwrap().join(node.file_name().unwrap()).join("dev")).unwrap();
                    let (major, minor) = ids.trim().split_once(':').unwrap();
                    let name = std::ffi::CString::new(node.as_os_str().as_bytes()).unwrap();
                    assert_eq!(unsafe { libc::mknod(name.as_ptr(), libc::S_IFCHR | 0o600, libc::makedev(major.parse().unwrap(), minor.parse().unwrap())) }, 0);
                }
                let input = Device::open(&node).unwrap();
                let (tx, rx) = std::sync::mpsc::channel();
                let reader = std::thread::spawn(move || pocket_ui::pad::linux::pump(source, input, |e| tx.send(e).is_ok()));
                Self { dev: Some(dev), node, created, rx, reader: Some(reader) }
            }
            // Only the FIFO transport is synthetic: these events were decoded by our real reader from evdev.
            fn forward(&self, ui: &mut Driver, until: impl Fn(&PadEvent) -> bool) {
                loop {
                    let e = self.rx.recv_timeout(Duration::from_secs(2)).expect("evdev reader responded");
                    match &e {
                        PadEvent::Button { source, button: Button::L2, pressed } => ui.send(&format!("tbtn {source} l2 {}", if *pressed { "down" } else { "up" })),
                        PadEvent::Disconnected { source } => ui.send(&format!("tdisconnect {source}")),
                        _ => {}
                    }
                    if until(&e) { return; }
                }
            }
        }
        impl Drop for Pad {
            fn drop(&mut self) {
                self.dev.take();
                if let Some(reader) = self.reader.take() { reader.join().unwrap(); }
                if self.created { let _ = std::fs::remove_file(&self.node); }
            }
        }
        let mut ui = controller_capture_page();
        let mut pad = Pad::new(12);
        // Disappear while the real page is waiting. The kernel wakes the blocked reader with ENODEV.
        pad.dev.take();
        pad.forward(&mut ui, |e| matches!(e, PadEvent::Disconnected { .. }));
        controller_sees(&mut ui, "Controller disconnected. Reconnect and try again.");
        assert!(!ui.card.tmp.join("data/controllers.json").exists());
        drop(pad);
        let mut pad = Pad::new(13);
        ui.send("tconnect 13 bt:freeze-proof Pro Controller\na");
        controller_sees(&mut ui, "HOME on any pad cancels");
        // SDL's matching record binds L2 to b6: with this descriptor, code 310, not BTN_TL2.
        pad.dev.as_mut().unwrap().emit(&[InputEvent::new(1, KeyCode::BTN_TL.0, 1)]).unwrap();
        pad.forward(&mut ui, |e| matches!(e, PadEvent::Button { button: Button::L2, pressed: true, .. }));
        controller_sees(&mut ui, "Buttons swapped. Every action still has a button.");
        pad.dev.take(); // disconnect with L2 held: its release must precede Disconnected
        pad.forward(&mut ui, |e| matches!(e, PadEvent::Button { button: Button::L2, pressed: false, .. }));
        pad.forward(&mut ui, |e| matches!(e, PadEvent::Disconnected { .. }));
        // B: back to its own row in Controls (it was a row of Buttons until the tree of 2026-11-13).
        ui.send("b");
        controller_sees(&mut ui, "Test buttons");
    }

    /// Settings → Controls → Test buttons: every button is a test, B, START and HOME too (they must not leave the
    /// page, open quick settings or the Settings list), two controllers keep their own lights, a trigger shows its travel,
    /// and the page is left by holding HOME for two seconds, by B and START together, or by a tap on its hint.
    /// Controllers and their presses come through the driver's own verbs (`tconnect`, `tbtn`, `taxis`), with sources of
    /// their own as the pad threads have them.
    #[test]
    fn the_button_tester_takes_every_button_and_is_left_by_a_hold() {
        let mut ui = Driver::new("test-buttons", true);
        ui.send("start");
        ui.sees("Layout");
        // Controls (R1 x2 from Look) → Test buttons (row 2 in Controls).
        ui.send("r1\nr1");
        ui.sees("Buttons");
        ui.send("down\ndown\na");
        // The keys sent so far came from no controller (the command FIFO): the Pocket's own buttons stand for them.
        ui.sees("Player 1 · Built-in");
        ui.send("tconnect 11 builtin Pocket\ntconnect 12 bt:e4:17:d8:00:00:02 8BitDo Pro 2");
        let both = ui.sees("Player 2 · Bluetooth");
        assert!(both.contains("Pocket") && both.contains("Player 1 · Built-in"), "{both}");
        // B, START, SELECT and HOME on the Pocket: each one is a test, none does what it does elsewhere.
        for (button, words) in [("b", "In menus: B"), ("start", "In menus: START"), ("select", "In menus: SELECT"), ("home", "Keep holding to leave")] {
            ui.send(&format!("tbtn 11 {button} down"));
            let text = ui.sees(words);
            assert!(text.contains("Test buttons") && text.contains("Hold to leave"), "{button} stays on the page: {text}");
            ui.send(&format!("tbtn 11 {button} up"));
            let text = ui.frame();
            assert!(text.contains("Hold to leave") && !text.contains("Brightness"), "{button} opened nothing: {text}");
        }
        // A press on the second controller moves the drawing to it, and its trigger shows the travel.
        ui.send("taxis 12 r2 0.8\ntbtn 12 r2 down");
        let text = ui.sees("80%");
        assert!(text.contains("Player 2 · 8BitDo Pro 2") && text.contains("In menus: R2"), "{text}");
        ui.send("tbtn 12 r2 up\ntaxis 12 r2 0");
        // HOME held a moment and let go stays; held for two seconds it leaves, to the row it was opened from.
        ui.send("tbtn 11 home down");
        ui.sees("Keep holding to leave");
        ui.send("tbtn 11 home up");
        let text = ui.frame();
        assert!(text.contains("Hold to leave") && !text.contains("Keep holding"), "{text}");
        ui.send("tbtn 11 home down");
        ui.sees("watch them light up");
        ui.send("tbtn 11 home up");
        // Back in the list: Test buttons selected, with its line under it. The chain below goes in again.
        ui.send("a");
        ui.sees("Hold to leave");
        // B and START together on one controller leave as well.
        ui.send("tbtn 11 b down\ntbtn 11 start down");
        ui.wait(|d| !d.frame().contains("Hold to leave"));
        ui.send("tbtn 11 start up\ntbtn 11 b up");
        // And a tap on the hint at the bottom right, for the touch screen.
        ui.send("a");
        ui.sees("Hold to leave");
        ui.send("tap 0.9 0.95");
        ui.wait(|d| !d.frame().contains("Hold to leave"));
    }

    /// The Cabinet look, then Settings over it: a tap on a category is the category's, never a case's that stood
    /// there a frame before (the cases' tap areas caught it and confirmed the selected row).
    /// Taps come through the command FIFO ("tap x y", fractions of the screen) as the touch screen sends them.
    #[test]
    fn a_tap_on_settings_over_the_cabinet_is_settings() {
        let mut ui = Driver::start("cabinet-tap", true, |tmp, _| {
            std::fs::write(tmp.join("data/settings.json"), r#"{"onboarded":true,"seen_version":"9.9.9","motion":"off","art":"off","theme":"cabinet"}"#).unwrap();
        });
        ui.sees("Game Boy");
        ui.send("start");
        ui.sees("Appearance");
        // Look's rows on the driver's 1240x1080 window: their middles at 213 + 66 px each (under the category's name on
        // its own line: the row of symbols with a whole name doesn't fit beside the widest status pill there). Taps across the whole page,
        // never twice in a row on the same row nor first on the selected one (that would open or switch it), so wherever a
        // case stood one of them lands on it; each only selects its row. A frame between taps, as on the device.
        let row = |g: usize| (213.0 + 66.0 * g as f32) / 1080.0;
        for x in [0.1, 0.3, 0.5, 0.7, 0.9] {
            for g in [2, 4, 6, 1, 3, 5, 0] {
                ui.send(&format!("tap {x} {:.4}", row(g)));
                ui.frame();
            }
        }
        // Then Cozy extras, the eighth (Zoom in the pause menu went to Playing in 0.5.1): the first tap selects it, the
        // second opens it.
        ui.send(&format!("tap 0.5 {:.4}", row(7)));
        ui.frame();
        ui.send(&format!("tap 0.5 {:.4}", row(7)));
        let text = ui.sees("TV on the cabinet");
        assert!(!text.contains("Easy"), "the Layout page (the row that was selected) did not open: {text}");
    }

    /// The cozy extras where they live since 2026-10-30 answer a finger as every Settings row does: a tap selects a
    /// row, the next one on it switches it. Look → Cozy extras → Playful cases and Stickers on cases and
    #[test]
    fn a_tap_switches_the_cozy_extras_where_they_live_now() {
        let mut ui = Driver::new("extras-tap", true);
        ui.send("start");
        ui.sees("Cozy extras");
        // On the driver's 1240x1080 window the rows' middles are at 165 + 66 px each on a page with a title, 48 px lower
        // in a category's list (under the category's name line).
        let tap_at = |ui: &mut Driver, top: f32, r: usize| {
            ui.send(&format!("tap 0.5 {:.4}", (top + 66.0 * r as f32) / 1080.0));
            ui.frame();
        };
        let tap = |ui: &mut Driver, r: usize| tap_at(ui, 165.0, r);
        let settings = ui.card.tmp.join("data/settings.json");
        let extra = move |key: &str| -> serde_json::Value {
            let s: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&settings).unwrap_or_default()).unwrap_or_default();
            s["extras"][key].clone()
        };
        // Look (R1 from where START opens): its eighth row Cozy extras (since 0.5.1): the page (since the tree of 2026-11-13 with
        // Playful cases on it, its fifth row since TV plays the game); Stickers on cases, its third row: select, switch.
        tap_at(&mut ui, 213.0, 7);
        tap_at(&mut ui, 213.0, 7);
        ui.sees("TV on the cabinet");
        tap(&mut ui, 4);
        tap(&mut ui, 4);
        ui.wait(|_| extra("playful_animations").is_boolean());
        tap(&mut ui, 2);
        tap(&mut ui, 2);
        ui.wait(|_| extra("case_stickers") == serde_json::json!(false));
    }

    /// The symbols at the top of Settings answer a finger (Android's handheld view, a touch screen): a tap on R1 is R1, the
    /// next category; a tap on a symbol goes to its category (SETTINGS-IA package 2). Where they are comes from the
    /// navigation record (L1's and R1's keys are hints there); the first symbol stands right after L1.
    #[test]
    fn a_tap_on_r1_or_on_a_symbol_changes_the_category() {
        let mut d = Driver::start("settings-tabs-tap", true, |tmp, cmd| {
            cmd.env("POCKETUI_NAV_PROBE", tmp.join("nav.txt"));
        });
        d.sees("Game Boy");
        d.send("start");
        d.wait(|d| status_of(d).contains("\tplace=settings:List Look\t"));
        let record = nav_record(&mut d);
        let hint = |key: &str| -> [i32; 4] {
            record.lines().find_map(|l| {
                let v: Vec<&str> = l.splitn(6, '\t').collect();
                (v.get(4).copied() == Some(&format!("‹nav:hint›{key}")[..])).then(|| [v[0].parse().unwrap(), v[1].parse().unwrap(), v[2].parse().unwrap(), v[3].parse().unwrap()])
            }).unwrap_or_else(|| panic!("no {key} hint at the top:\n{record}"))
        };
        let (l1, r1) = (hint("L1"), hint("R1"));
        let tap = |d: &mut Driver, x: i32, y: i32| d.send(&format!("tap {:.4} {:.4}", x as f32 / 1240.0, y as f32 / 1080.0));
        // The driver paints only when asked: `sees` asks for frames until the page is there (and the status says so).
        tap(&mut d, (r1[0] + r1[2]) / 2, (r1[1] + r1[3]) / 2);
        d.sees("Brightness");
        assert!(status_of(&d).contains("\tplace=settings:List Screen & sound\t"), "{}", status_of(&d));
        // The first symbol, Connections: 16 px after L1's key, 32 px wide.
        tap(&mut d, l1[2] + 16 + 16, (l1[1] + l1[3]) / 2);
        d.sees("Bluetooth");
        assert!(status_of(&d).contains("\tplace=settings:List Connections\t"), "{}", status_of(&d));
    }

    #[test]
    fn quick_wifi_off_and_on_agrees_with_the_wifi_page() {
        let mut ui = Driver::new("wifi", true);
        // The selected switch stands between its ‹ › (Left/Right switch it too, 0.5.1).
        // Quick settings rows: Brightness (0), Volume (1), Night light (2), Wi-Fi (3).
        ui.send("home\ndown\ndown\ndown\na");
        ui.sees("Wi-Fi\n‹\nOff\n›");
        // START opens Look; L1 reaches Connections where Wi-Fi is the first row.
        ui.send("b\nstart\nl1\na");
        let off = ui.sees("Wi-Fi is off");
        assert!(
            !off.contains("Connected") && !off.contains("Connect\n"),
            "off must not claim a connection: {off}"
        );
        // Back from Wi-Fi and Settings, switch the same radio on again, then reopen the Wi-Fi page.
        ui.send("b\nb\nb\nhome\ndown\ndown\ndown\na");
        ui.sees("Wi-Fi\n‹\nOn\n›");
        ui.send("b\nstart\nl1\na");
        let mut text = String::new();
        ui.wait(|d| {
            text = d.frame();
            // The mock device has no nmcli: the scan cannot run, and the page says that (never "No networks found" for it).
            text.contains("Wi-Fi") && !text.contains("Wi-Fi is off") && (text.contains("Couldn't search for networks") || text.contains("No networks") || text.contains("Choose your network"))
        });
    }

    /// A failed Night light save shows its localized toast visibly over both Quick settings and Settings → Screen & sound →
    /// Night light even when menu sounds are off (`night_light_save_failed` + `paint_toast_over_page`).
    #[test]
    fn night_light_save_failure_shows_toast_on_quick_and_settings_with_sounds_off() {
        let setup = |tmp: &Path, _cmd: &mut Command| {
            // Menu sounds muted via sounds.json; a directory at data/night-light.json forces the atomic rename to fail with EISDIR.
            pocket_ui::ui_sound::Config { on: false, volume: 0 }.save(&tmp.join("data"));
            std::fs::create_dir_all(tmp.join("data/night-light.json")).unwrap();
        };
        // 1. Quick settings → Night light (row 2): toggle triggers save failure toast on top of Quick settings.
        {
            let mut ui = Driver::start("night-save-fail-quick", true, setup);
            ui.send("home\ndown\ndown\na");
            let f = ui.sees("Couldn't save Night light.");
            assert!(f.contains("Quick settings") && f.contains("Night light"), "toast visible over Quick settings: {f}");
        }
        // 2. Fresh start → Settings → Screen & sound → Night light: toggle triggers save failure toast on top of the page.
        {
            let mut ui = Driver::start("night-save-fail-page", true, setup);
            ui.send("start\nr1\ndown\ndown\na");
            ui.sees("Strength");
            ui.send("a");
            let f = ui.sees("Couldn't save Night light.");
            assert!(f.contains("Night light") && f.contains("Strength"), "toast visible over Night light page: {f}");
        }
    }

    /// NetworkManager with iwd for one network "Wifi" whose router takes "wwwwwwww", and the few programs the Wi-Fi page
    /// asks after a connection (`ip`, `iw`, `curl`), on PATH in front of the real ones. A profile holds the last key typed
    /// (nmcli stores it whether or not the router takes it); while one with a refused key exists, iwd keeps retrying it
    /// and NetworkManager reports it "activating" without end, as on the fresh card of 2026-10-27.
    fn wifi_programs(tmp: &Path, cmd: &mut Command) {
        let bin = tmp.join("bin");
        std::fs::create_dir_all(bin.join("profiles")).unwrap();
        executable(&bin.join("nmcli"), r#"#!/bin/sh
base=$(dirname "$0")
printf '%s\n' "$*" >> "$base/nmcli.log"
uuid=$(ls "$base/profiles" | head -1)
key=$([ -n "$uuid" ] && cat "$base/profiles/$uuid" 2>/dev/null)
state=none; [ -n "$uuid" ] && { [ "$key" = wwwwwwww ] && state=activated || state=activating; }
case "$*" in
  '-t -f SSID,SIGNAL,SECURITY,IN-USE dev wifi list --rescan yes')
    [ "$state" = none ] && echo 'Wifi:70:WPA2: ' || echo 'Wifi:70:WPA2:*'; echo 'Neighbour:30:WPA2: ' ;;
  '-t -f NAME,UUID,TYPE,ACTIVE,STATE connection show')
    [ -n "$uuid" ] && echo "Wifi:$uuid:802-11-wireless:yes:$state"; true ;;
  '-t -f UUID,TYPE connection show') [ -n "$uuid" ] && echo "$uuid:802-11-wireless"; true ;;
  '-g 802-11-wireless.ssid,802-11-wireless.hidden connection show uuid '*) printf 'Wifi\nno\n' ;;
  '-e no -g 802-11-wireless.ssid connection show uuid '*) [ -f "$base/profiles/$8" ] && echo Wifi || exit 10 ;;
  '-g GENERAL.STATE,GENERAL.CON-UUID,GENERAL.REASON device show wlan0')
    case $state in activated) printf '100 (connected)\n%s\n0 (No reason given)\n' "$uuid" ;;
      activating) printf '50 (connecting (configuring))\n%s\n0 (No reason given)\n' "$uuid" ;;
      *) printf '30 (disconnected)\n--\n0 (No reason given)\n' ;; esac ;;
  '-w 2 device disconnect wlan0') ;;
  '-w 60 device wifi connect Wifi password '*' ifname wlan0')
    [ -n "$uuid" ] || { uuid="uuid-$(date +%s%N)"; }
    tmp="$base/.prof.$$"
    printf '%s' "$8" > "$tmp" && mv "$tmp" "$base/profiles/$uuid"
    [ "$8" = wwwwwwww ] && echo "Device 'wlan0' successfully activated with '$uuid'." && exit 0
    echo 'Error: Connection activation failed: Secrets were required, but not provided.' >&2; exit 4 ;;
  'connection modify '*) ;;
  'connection delete uuid '*)
    [ -f "$base/profiles/$4" ] || { echo "Error: cannot delete unknown connection(s): uuid '$4'." >&2; exit 10; }
    rm "$base/profiles/$4"; echo "Connection 'Wifi' ($4) successfully deleted." ;;
  *) exit 0 ;;
esac
"#);
        executable(&bin.join("ip"), r#"#!/bin/sh
base=$(dirname "$0")
uuid=$(ls "$base/profiles" | head -1)
[ -n "$uuid" ] && [ "$(cat "$base/profiles/$uuid" 2>/dev/null)" = wwwwwwww ] && echo '3: wlan0    inet 192.0.2.23/24 brd 192.0.2.255 scope global wlan0'
true
"#);
        executable(&bin.join("iw"), "#!/bin/sh\necho 'global'\necho 'country AT: DFS-ETSI'\n");
        // The connectivity check finds no way out (curl's "couldn't connect"): the page has no sign-in row to add.
        executable(&bin.join("curl"), "#!/bin/sh\nexit 7\n");
        let path = format!("{}:{}", bin.display(), std::env::var("PATH").unwrap_or_default());
        cmd.env("PATH", path);
    }

    /// First start on a fresh card, the home network's password typed wrong twice, then right, then forgotten twice:
    /// every step says plainly what happened (2026-10-27: "Activation failed", six minutes of "Connected" without an
    /// address, and "couldn't forget Wifi: cannot delete unknown connection").
    #[test]
    fn first_wifi_wrong_password_then_the_right_one_then_forget() {
        let mut ui = Driver::start("wifi-first-password", false, wifi_programs);
        ui.sees("Welcome to your Pocket");
        // The language page, A: the Wi-Fi step, which scans by itself.
        ui.send("a");
        ui.sees("Neighbour");
        for _ in 0..2 {
            ui.send("a");
            ui.sees("Password for Wifi");
            // The keyboard starts on "q": eight of them.
            ui.send(&("a\n".repeat(8) + "start"));
            let refused = ui.sees("Wrong password. Try again.");
            assert!(refused.contains("Password for Wifi"), "the keyboard is back for the next try: {refused}");
            assert!(!refused.contains("Connected"), "{refused}");
            let profiles = std::fs::read_dir(ui.card.tmp.join("bin/profiles")).unwrap().count();
            assert_eq!(profiles, 0, "no refused profile left for iwd to retry or for the list to offer as saved");
            assert!(refused.contains("qqqqqqqq"), "what was typed stays, to be corrected: {refused}");
            // Back to the list: the eight letters, then out. The network wants its password, it isn't "Saved" nor "Connecting…".
            ui.send(&"b\n".repeat(9));
            let list = ui.sees("Neighbour");
            assert!(!list.contains("Connecting") && !list.contains("Saved") && !list.contains("Connected"), "{list}");
        }
        // The right one: "w" is one to the right of "q".
        ui.send("a");
        ui.sees("Password for Wifi");
        ui.send(&("right\n".to_string() + &"a\n".repeat(8) + "start"));
        ui.sees("Connected to Wifi");
        // A player who waits: the first start goes on by itself a moment later (`ADVANCE_AFTER`). This waits for that
        // instead of racing it; a loaded gate's next press came after the moment and found the next page (14.11.).
        let next = ui.wait_frame(|f| !f.contains("Scan again"));
        assert!(!next.contains("Password for Wifi"), "{next}");
        // B goes back to the Wi-Fi step, which never goes on by itself again. Its list marks the network in use (and
        // saved: Y forgets), first in the list.
        ui.send("b");
        ui.sees("Wifi\nConnected");
        // Forget it, then a second Y Y on the same row: the first forgets, the second has nothing left to forget.
        ui.send(&("up\n".repeat(8) + "y\ny"));
        ui.sees("Forgot Wifi");
        ui.send("y\ny");
        let after = ui.frame();
        assert!(!after.contains("Couldn't forget"), "{after}");
        let log = std::fs::read_to_string(ui.card.tmp.join("bin/nmcli.log")).unwrap();
        assert_eq!(log.matches("connection delete").count(), 3, "two refused profiles and the one forgotten: {log}");
        assert!(!log.contains("connection up"), "nothing connected a saved profile by itself: {log}");
    }

    /// The Game Boy and Sega CD card plus one more system, its files a byte long (an empty one is a broken game).
    fn add_system(tmp: &Path, id: &str, name: &str, exts: &str, files: &[&str]) {
        let folder = tmp.join(id);
        std::fs::create_dir_all(&folder).unwrap();
        for f in files {
            std::fs::write(folder.join(f), "x").unwrap();
        }
        let cfg = tmp.join("es_systems.cfg");
        let text = std::fs::read_to_string(&cfg).unwrap().replace(
            "</systemList>",
            &format!(
                "  <system><name>{id}</name><fullname>{name}</fullname><path>{}</path><extension>{exts}</extension><command>true</command></system>\n</systemList>",
                folder.display()
            ),
        );
        std::fs::write(cfg, text).unwrap();
    }

    /// Xbox is not hosted by pocket-core: HOME in the game opens the guest's menu (with the note that the emulator keeps
    /// its own saves), and Quit ends the stand-in and gets back to the Xbox list (monkey test 2026-10-29).
    #[test]
    #[ignore = "timing tier: scripts/test-timing.sh (serial)"]
    fn timing_xbox_guest_starts_home_shows_its_menu_and_quit_gets_back() {
        let mut ui = Driver::start("xbox-guest", true, |tmp, _| {
            add_system(tmp, "xbox", "Xbox", ".iso .xbe", &["Halo - Combat Evolved (USA).iso"]);
        });
        ui.sees("Game Boy");
        ui.send("down\ndown\na");
        ui.sees("Halo - Combat Evolved");
        ui.send("a");
        ui.wait(|d| d.card.tmp.join("run-game.started").exists());
        // The launch animation of a game that is starting: HOME before its end is not the pause menu's yet.
        std::thread::sleep(Duration::from_secs(3));
        ui.send("home");
        let menu = ui.sees("Quit");
        assert!(menu.contains("Halo - Combat Evolved") && menu.contains("Continue"), "{menu}");
        // 0.7.2 (6be6d605c): Xbox stays on hakuX inside RetroArch (no silent xemu); its menu says save states are not there yet.
        assert!(menu.contains("No save states for Xbox games yet"), "the Xbox menu says how saving works: {menu}");
        // The menu takes buttons once it has settled (a loaded host got the presses too early).
        std::thread::sleep(Duration::from_millis(600));
        // The guest's menu wraps: Up from Continue is Quit (Down ×8 came back to Continue in this four-row menu).
        ui.send("up");
        std::thread::sleep(Duration::from_millis(200));
        ui.send("a");
        // A guest is asked to close first and ended after its grace period: the shelf is back, and the stand-in is gone
        // (it may be ended before its trap writes a marker, so the process is what is looked at). The stand-in has no
        // RetroArch for the Quit plan to close: once the plan is done the rest gets `quit::AFTER_OWN_QUIT` (10 s), not the
        // whole grace (07.12.2026: 46 s on "Still saving"), so the shelf is back inside 20 s.
        let mut shelf = String::new();
        let until = Instant::now() + test_clock::timeout(Duration::from_secs(20));
        loop {
            shelf = if Instant::now() < until { ui.frame() } else { panic!("no shelf after Quit:\n{shelf}\nUI log:\n{}", ui.log()) };
            if shelf.contains("Halo - Combat Evolved") && !shelf.contains("Quit") && !shelf.contains("Continue") {
                break;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        let pid: i32 = ui.log().lines().find_map(|l| l.strip_prefix("test game pid ")?.parse().ok()).expect("the launch log names the game");
        let gone = (0..100).any(|_| {
            std::thread::sleep(Duration::from_millis(100));
            unsafe { libc::kill(pid, 0) != 0 }
        });
        assert!(gone, "the stand-in game still runs after Quit");
    }

    /// 0.8, no quiet emulator switches (`swap_note`): a Saturn game without a Saturn BIOS plays on the system's YabaSanshiro,
    /// and the shelf says so while it starts; the card is still up when the game ends. Red before: the start said nothing
    /// (25.11.2026, AUDIT-071: Saturn, PICO-8, H700 GBA and Mode 7 HD all swapped quietly, as Xbox did for months).
    #[test]
    fn a_saturn_game_without_its_bios_says_which_emulator_plays() {
        let mut ui = Driver::start("saturn-no-bios", true, |tmp, cmd| {
            add_system(tmp, "saturn", "Sega Saturn", ".chd", &["Nights into Dreams (USA).chd"]);
            let cfg = tmp.join("es_systems.cfg");
            let text = std::fs::read_to_string(&cfg).unwrap().replace(
                "<extension>.chd</extension>",
                "<extension>.chd</extension><emulators><emulator name=\"yabasanshiro\"><cores><core default=\"true\">yabasanshiro-sa</core></cores></emulator></emulators>",
            );
            std::fs::write(&cfg, text).unwrap();
            std::fs::create_dir_all(tmp.join("bios")).unwrap();
            cmd.env("POCKETUI_BIOS", tmp.join("bios"));
        });
        ui.sees("Game Boy");
        ui.send("down\ndown\na");
        ui.sees("Nights into Dreams");
        ui.send("a");
        ui.wait(|d| d.card.tmp.join("run-game.started").exists());
        let text = ui.sees("No Saturn BIOS");
        // The notice wraps over two lines: its words, whatever the breaks.
        let flat = text.split_whitespace().collect::<Vec<_>>().join(" ");
        assert!(flat.contains("YabaSanshiro") && flat.contains("built-in BIOS"), "the line says what plays instead: {text}");
        assert!(flat.contains("it plays in pocket-core with the full pause menu"), "and what a BIOS brings: {text}");
        assert!(ui.log().contains("launch: No Saturn BIOS in roms/bios"), "{}", ui.log());
    }

    /// A game that never starts says so: the screen does not just fall back to the list (`fallback::not_started_notice`;
    /// pocket-core's own missing-core message is the unit test in `fallback.rs`, pocket-core is not on the host).
    #[test]
    fn a_game_that_never_starts_says_so() {
        let mut ui = Driver::start("never-starts", true, |tmp, _| {
            add_system(tmp, "xbox", "Xbox", ".iso .xbe", &["Broken Demo (USA).iso"]);
            executable(&tmp.join("run-game"), "#!/bin/sh\nexit 1\n");
        });
        ui.sees("Game Boy");
        ui.send("down\ndown\na");
        ui.sees("Broken Demo");
        ui.send("a");
        let text = ui.sees("didn't start");
        assert!(text.contains("Broken Demo"), "the notice names the game: {text}");
        // A belongs to the card ("Press A to close."): the list's bar under it doesn't say "A Play" (0.8.2).
        assert!(!text.lines().any(|l| l == "Play" || l == "Details"), "no hint bar under the notice: {text}");
    }

    /// New-user test 2026-10-30: an empty file (a copy that never finished) is told as that, not as a missing BIOS.
    #[test]
    fn a_game_file_with_nothing_in_it_says_so_and_does_not_start() {
        let mut ui = Driver::start("empty-file", true, |tmp, _| {
            add_system(tmp, "xbox", "Xbox", ".iso .xbe", &["Empty Demo (USA).iso"]);
            std::fs::write(tmp.join("xbox/Empty Demo (USA).iso"), "").unwrap();
            executable(&tmp.join("run-game"), "#!/bin/sh\nexit 1\n");
        });
        ui.sees("Game Boy");
        ui.send("down\ndown\na");
        ui.sees("Empty Demo");
        ui.send("a");
        let text = ui.sees("is empty");
        assert!(text.contains("Empty Demo") && !text.contains("BIOS"), "the notice names the game and the real reason: {text}");
    }

    /// 0.9 (#2, helpful hints): a game that didn't start leads on. A on its card opens Game check right at that game's
    /// finding (B goes back to its group); SELECT opens the manual at the heading about it, and B there comes back to
    /// the card, still up. Red before: the card said only "Press A to close." and A only closed it.
    #[test]
    fn a_failed_start_leads_to_game_check_at_the_game_and_select_to_the_manual() {
        let mut ui = Driver::start("failed-start-leads", true, |tmp, _| {
            add_system(tmp, "xbox", "Xbox", ".iso .xbe", &["Empty Demo (USA).iso"]);
            std::fs::write(tmp.join("xbox/Empty Demo (USA).iso"), "").unwrap();
            executable(&tmp.join("run-game"), "#!/bin/sh\nexit 1\n");
        });
        ui.sees("Game Boy");
        ui.send("down\ndown\na");
        ui.sees("Empty Demo");
        ui.send("a");
        let card = ui.sees("is empty");
        let flat = card.split_whitespace().collect::<Vec<_>>().join(" ");
        // The card's own bar says where A and SELECT lead (0.9 A2 + A7: "A Check closely", "SELECT More about this").
        for key in ["Check closely", "More about this", "Close"] {
            assert!(card.lines().any(|l| l == key), "the notice's bar has {key}: {card}");
        }
        // SELECT: the manual, at the heading about games that don't start; B back to the card.
        ui.send("select");
        // The manual paints word by word: its words in a row.
        let page = ui.wait_frame(|t| t.split_whitespace().collect::<Vec<_>>().join(" ").contains("Will my games start? Settings › Games › Game check"));
        assert!(page.lines().any(|l| l == "Manual"), "{page}");
        assert!(ui.log().contains("notice: SELECT opens the manual at troubleshooting#will-my-games-start"), "{}", ui.log());
        ui.send("b");
        let back = ui.sees("is empty");
        assert!(!back.lines().any(|l| l == "Play" || l == "Quick settings"), "the shelf's hint bar under the card: {back}");
        // A: Game check, opened on this game's finding.
        ui.send("a");
        let detail = ui.wait_frame(|t| t.contains("This file is empty"));
        assert!(detail.contains("Empty Demo"), "the detail is this game's: {detail}");
        assert!(!detail.lines().any(|l| l == "Check closely" || l == "More about this"), "the card and its bar are gone: {detail}");
        // B goes back where the player was: the shelf, not Settings › Games (Brick device check 02.12.2026).
        ui.send("b");
        ui.wait(|d| {
            d.frame();
            std::fs::read_to_string(d.card.tmp.join("ui.status")).unwrap_or_default().contains("place=shelf:")
        });
    }

    /// Brick device check 02.12.2026: a game whose file looks right but crashes its emulator is nothing Game check finds
    /// by itself. A on its card still opens Game check at that game, on a row that says it didn't start and why; B goes
    /// back to the shelf. Red before: Game check's list of groups, and B into Settings › Games. Also under
    /// `--features brick` (the Brick's build of the same code).
    #[test]
    fn a_game_that_crashes_leads_to_its_own_row_in_game_check_and_b_back_to_the_shelf() {
        let mut ui = Driver::start("crash-leads", true, |tmp, _| {
            add_system(tmp, "xbox", "Xbox", ".iso .xbe", &["Broken Demo (USA).iso"]);
            std::fs::write(tmp.join("xbox/Broken Demo (USA).iso"), vec![0x5a_u8; 4096]).unwrap();
            executable(&tmp.join("run-game"), "#!/bin/sh\nexit 1\n");
        });
        ui.sees("Game Boy");
        ui.send("down\ndown\na");
        ui.sees("Broken Demo");
        ui.send("a");
        let card = ui.sees("didn't start");
        let flat = card.split_whitespace().collect::<Vec<_>>().join(" ");
        assert!(card.lines().any(|l| l == "Check closely"), "{card}");
        ui.send("a");
        let detail = ui.wait_frame(|t| t.contains("It didn't start the last time you tried."));
        let flat = detail.split_whitespace().collect::<Vec<_>>().join(" ");
        assert!(flat.contains("Broken Demo") && flat.contains("didn't start."), "the game, and what its card said: {detail}");
        ui.send("b");
        ui.wait(|d| {
            d.frame();
            std::fs::read_to_string(d.card.tmp.join("ui.status")).unwrap_or_default().contains("place=shelf:")
        });
        assert!(ui.log().contains("notice: A goes to GameCheck"), "{}", ui.log());
    }

    /// 0.9 (#7, a hint at the right moment): Pokémon Crystal goes by the clock for day and night. With the clock not set
    /// (2020 here), A on the game asks first: A sets the clock, B plays anyway, and it is asked once a session. Red
    /// before: the game started and its day and night followed a clock years off.
    #[test]
    fn a_game_that_goes_by_the_clock_asks_to_set_it_first_once() {
        let mut ui = Driver::start("clock-first", true, |tmp, cmd| {
            add_system(tmp, "gbc", "Game Boy Color", ".gbc", &["Pokemon - Crystal Version (USA, Europe) (Rev 1).gbc"]);
            cmd.env("POCKETUI_MOCK_NOW", "1600000000");
        });
        ui.sees("Game Boy");
        // Game Boy, Game Boy Color, Mega-CD.
        ui.send("down\na");
        ui.sees("Crystal");
        ui.send("a");
        let card = ui.sees("The clock isn't set yet");
        let flat = card.split_whitespace().collect::<Vec<_>>().join(" ");
        assert!(flat.contains("uses it for day and night. Set it first?"), "{card}");
        for key in ["Set the clock", "More about this", "Play anyway"] {
            assert!(card.lines().any(|l| l == key), "the question's bar has {key}: {card}");
        }
        assert!(!ui.card.tmp.join("run-game.started").exists(), "nothing started before the answer");
        // B: plays anyway.
        ui.send("b");
        ui.wait(|d| d.card.tmp.join("run-game.started").exists());
        assert!(ui.log().contains("launch: the clock looks wrong before"), "{}", ui.log());
    }

    /// 0.9 (#9): a card that turned read-only is said on the shelf at the start, calmly, with the way to copy the saves
    /// off first: A opens the web companion (its Saves tab downloads them; a backup on the card can't be written). Red
    /// before: nothing was said unless the player opened Settings › System › Storage.
    #[test]
    fn a_card_that_turned_read_only_is_said_with_a_way_to_copy_the_saves_first() {
        let mut ui = Driver::start("card-read-only", true, |_, cmd| {
            cmd.env("POCKETUI_CARD_READ_ONLY", "1");
        });
        // The look at the card runs at the start and after every game: a game played and quit, as a player does.
        ui.sees("Game Boy");
        ui.send("a\na");
        ui.wait(|d| d.card.tmp.join("run-game.started").exists());
        ui.send("home");
        ui.sees("Quit");
        ui.send("up\na");
        let card = ui.sees("can't save new progress");
        let flat = card.split_whitespace().collect::<Vec<_>>().join(" ");
        assert!(flat.contains("Your existing saves are still safe on it."), "{card}");
        for key in ["Copy to a computer", "More about this", "Close"] {
            assert!(card.lines().any(|l| l == key), "the card's bar has {key}: {card}");
        }
        // A is the card's while it is up: the shelf's hints ("A Play") give way.
        assert!(!card.lines().any(|l| l == "Play" || l == "Open" || l == "Quick settings"), "the shelf's hint bar under the card: {card}");
        ui.send("a");
        ui.wait(|d| {
            d.frame();
            std::fs::read_to_string(d.card.tmp.join("ui.status")).unwrap_or_default().contains("place=settings:")
        });
        let page = ui.frame();
        assert!(!page.contains("can't save new progress"), "the card is gone: {page}");
        assert!(ui.log().contains("notice: A goes to Web"), "{}", ui.log());
    }

    /// 29.11.2026: POCKET_CORE_SOFTWARE=1 (set on Brick/dArkOS) must never turn a standalone missing-BIOS
    /// or unrelated early failure into "no graphics driver".
    #[test]
    fn standalone_failures_with_software_rendering_keep_bios_and_generic_notices() {
        // Missing BIOS: default card already has Game Boy (0) and Sega CD / Pocket CD Demo (1).
        let mut bios_ui = Driver::start("soft-standalone-bios", true, |tmp, cmd| {
            let bios = tmp.join("empty-bios");
            std::fs::create_dir_all(&bios).unwrap();
            cmd.env("POCKET_CORE_SOFTWARE", "1").env("POCKETUI_BIOS", &bios);
            executable(&tmp.join("run-game"), "#!/bin/sh\nexit 1\n");
        });
        bios_ui.sees("Game Boy");
        bios_ui.send("down\na");
        bios_ui.sees("Pocket CD Demo");
        bios_ui.send("a");
        let bios_msg = bios_ui.sees("BIOS");
        let flat = bios_msg.split_whitespace().collect::<Vec<_>>().join(" ");
        assert!(flat.contains("needs a BIOS file") && !bios_msg.contains("graphics driver"), "{bios_msg}");

        // Unrelated early failure: Xbox (2) keeps its generic didn't-start notice.
        let mut xbox_ui = Driver::start("soft-standalone-xbox", true, |tmp, cmd| {
            add_system(tmp, "xbox", "Xbox", ".iso .xbe", &["Broken Demo (USA).iso"]);
            cmd.env("POCKET_CORE_SOFTWARE", "1");
            executable(&tmp.join("run-game"), "#!/bin/sh\nexit 1\n");
        });
        xbox_ui.sees("Game Boy");
        xbox_ui.send("down\ndown\na");
        xbox_ui.sees("Broken Demo");
        xbox_ui.send("a");
        let generic_msg = xbox_ui.sees("didn't start");
        assert!(generic_msg.contains("Broken Demo") && !generic_msg.contains("graphics driver"), "{generic_msg}");
    }

    /// 29.11.2026: when pocket-core reports NO_GPU_DIAGNOSTIC in Easy mode, pocket-ui shows the
    /// graphics-driver reason with Close (not damaged-file / Game check) and does not retry RetroArch.
    #[test]
    fn easy_mode_no_gpu_shows_graphics_reason_and_does_not_retry() {
        let mut ui = Driver::start("easy-no-gpu", true, |tmp, cmd| {
            std::fs::write(tmp.join("data/settings.json"), r#"{"onboarded":true,"seen_version":"9.9.9","theme":"big","motion":"full","art":"off"}"#).unwrap();
            let cfg = tmp.join("es_systems.cfg");
            let text = std::fs::read_to_string(&cfg).unwrap().replace(
                "</command>",
                "</command><emulators><emulator name=\"retroarch\"><cores><core default=\"true\">gambatte</core></cores></emulator></emulators>",
            );
            std::fs::write(cfg, text).unwrap();
            std::fs::write(tmp.join("host"), "").unwrap();
            std::fs::write(tmp.join("data/controls-card-seen"), "gb\n").unwrap();
            cmd.env("POCKETUI_HOST_BIN", tmp.join("host")).env("POCKETUI_STATES", tmp.join("states"));
            let err_file = tmp.join("pocket-core.error");
            let diag = pocket_ui::fallback::NO_GPU_DIAGNOSTIC;
            executable(&tmp.join("run-game"), &format!(r#"#!/usr/bin/env python3
import os, pathlib
p = pathlib.Path(__file__ + '.starts')
n = len(p.read_text()) if p.exists() else 0
p.write_text('x' * (n + 1))
pathlib.Path({err_file:?}).write_text({diag:?})
fd = os.environ.get('POCKET_HANDOFF_FD')
if fd:
    os.write(int(fd), b'starting\n')
    os.close(int(fd))
raise SystemExit(1)
"#));
        });
        ui.sees("Tobu Tobu Girl");
        ui.send("a");
        let text = ui.sees("Your game is fine");
        let flat = text.replace('\n', " ");
        assert!(flat.contains("no graphics driver") && !flat.contains("damaged") && !flat.contains("Game check"), "{text}");
        assert!(text.contains("Close"), "dismiss action shown: {text}");
        assert_eq!(launches(&ui), 1, "no RetroArch retry for NO_GPU: {}", ui.log());
        assert!(!ui.log().contains("(emulator retroarch"), "{}", ui.log());
    }

    /// Just Play (docs/CURATOR.md): A on its row starts exactly one game from Home, nothing else in between. The card is
    /// the default one (Curator on, no history); the index is made on a thread, so A is pressed until a game is on its way.
    fn just_play_press(ui: &mut Driver) {
        let started = ui.card.tmp.join("run-game.started");
        for _ in 0..60 {
            ui.send("a");
            let until = Instant::now() + test_clock::timeout(Duration::from_millis(250));
            while Instant::now() < until {
                if started.exists() || ui.log().contains("curator: just play") || ui.log().contains("just play found no game") {
                    return;
                }
                std::thread::sleep(Duration::from_millis(10));
            }
        }
        panic!("Just Play never answered:\n{}", ui.log());
    }

    /// Home takes buttons after a failed start: down moves off the row (the notice covers the screen's text for its 8
    /// seconds, so the frame shows the system once it has gone). A game that started and ended puts Home back on its
    /// first row, a start that never happened leaves it on Just Play: down lands on a system either way.
    fn home_answers(ui: &mut Driver) {
        // The notice stays until A or B closes it; then Home answers the D-pad again.
        ui.send("b");
        ui.send("down");
        ui.wait(|d| {
            let text = d.frame();
            // The Sega CD's shelf is named Mega-CD outside America (`region_pairs`).
            (text.contains("Game Boy") || text.contains("Mega-CD")) && !text.contains("didn't start")
        });
    }

    fn launches(ui: &Driver) -> usize {
        ui.log().lines().filter(|l| l.starts_with("launch ") && l.contains("(emulator")).count()
    }

    #[test]
    #[ignore = "timing tier: scripts/test-timing.sh (serial)"]
    fn timing_one_press_on_just_play_starts_exactly_one_game() {
        let mut ui = Driver::new("just-play", true);
        ui.sees("Game Boy");
        // Home opens on the first system; Just Play is the row right above Continue (one press up).
        ui.send("up");
        let row = ui.sees("Just Play");
        assert!(row.contains("Picks a game for you and starts it."), "{row}");
        just_play_press(&mut ui);
        ui.wait(|d| d.card.tmp.join("run-game.started").exists());
        std::thread::sleep(Duration::from_millis(500));
        assert_eq!(launches(&ui), 1, "{}", ui.log());
        assert!(ui.log().contains("curator: just play"), "{}", ui.log());
        // The optional CJK font can be missing; its text-renderer diagnostic says nothing about game selection or retries.
        assert!(!ui.log().lines().any(|line| line.contains("fallback") && !line.starts_with("text: no fallback font for CJK (")), "{}", ui.log());
    }

    /// A game whose file is gone is passed over; when every file is gone it says so, starts nothing and Home stays usable.
    #[test]
    #[ignore = "timing tier: scripts/test-timing.sh (serial)"]
    fn timing_just_play_passes_over_a_missing_file_and_says_so_when_none_is_left() {
        let mut ui = Driver::new("just-play-missing", true);
        ui.sees("Game Boy");
        ui.send("up");
        ui.sees("Just Play");
        std::fs::remove_file(ui.card.tmp.join("gb/Tobu Tobu Girl (World).gb")).unwrap();
        just_play_press(&mut ui);
        ui.wait(|d| d.card.tmp.join("run-game.started").exists());
        assert_eq!(launches(&ui), 1, "{}", ui.log());
        assert!(ui.log().contains("just play Pocket CD Demo") || ui.log().contains("segacd"), "the Sega CD game, not the missing one: {}", ui.log());
        assert!(!ui.log().contains("Tobu Tobu Girl (World).gb (emulator"), "{}", ui.log());

        let mut ui = Driver::new("just-play-none", true);
        ui.sees("Game Boy");
        ui.send("up");
        ui.sees("Just Play");
        std::fs::remove_file(ui.card.tmp.join("gb/Tobu Tobu Girl (World).gb")).unwrap();
        std::fs::remove_file(ui.card.tmp.join("segacd/Pocket CD Demo (USA).cue")).unwrap();
        just_play_press(&mut ui);
        let text = ui.sees("None of the games tried would start");
        assert!(text.contains("files may be gone"), "says why: {text}");
        std::thread::sleep(Duration::from_millis(600));
        assert!(!ui.card.tmp.join("run-game.started").exists() && launches(&ui) == 0, "{}", ui.log());
        home_answers(&mut ui);
    }

    /// A start that fails (no emulator to run, or one that exits at once) ends in a plain notice, one start, no retry, and
    /// Home is as it was.
    #[test]
    #[ignore = "timing tier: scripts/test-timing.sh (serial)"]
    fn timing_just_play_with_no_emulator_says_what_happened_and_does_not_retry() {
        for (name, spawn_fails) in [("just-play-exits", false), ("just-play-no-emulator", true)] {
            let mut ui = Driver::start(name, true, |tmp, _| {
                if spawn_fails {
                    let _ = std::fs::remove_file(tmp.join("run-game"));
                } else {
                    let _ = std::fs::remove_file(tmp.join("run-game"));
                    executable(&tmp.join("run-game"), "#!/bin/sh\nprintf x >> \"$0.starts\"\nexit 1\n");
                }
            });
            ui.sees("Game Boy");
            ui.send("up");
            ui.sees("Just Play");
            just_play_press(&mut ui);
            let text = ui.sees("didn't start");
            assert!(text.contains("Pocket CD Demo") || text.contains("Tobu Tobu Girl"), "{name}: the notice names the game: {text}");
            std::thread::sleep(Duration::from_secs(1));
            assert_eq!(launches(&ui), 1, "{name}: one start, no retry loop\n{}", ui.log());
            home_answers(&mut ui);
        }
    }

    /// The review's case: the one game in progress belongs to a system whose emulator core is not on this device, and an
    /// unplayed game is there. Just Play passes over the first (no start, no changed emulator choice) and starts the other.
    #[test]
    fn just_play_skips_a_game_whose_emulator_core_is_missing() {
        let mut ui = Driver::start("just-play-route", true, |tmp, _| {
            add_system(tmp, "gba", "Game Boy Advance", ".gba", &["Broken Route (World).gba"]);
            let cfg = tmp.join("es_systems.cfg");
            let text = std::fs::read_to_string(&cfg).unwrap().replace(
                "<extension>.gba</extension>",
                "<extension>.gba</extension><emulators><emulator name=\"retroarch\"><cores><core default=\"true\">sol_missing</core></cores></emulator></emulators>",
            );
            std::fs::write(&cfg, text).unwrap();
            let game = tmp.join("gba/Broken Route (World).gba");
            let lib = serde_json::json!({"version": 2, "games": {game.to_string_lossy(): {"status": "playing", "status_set": true, "sessions": 2, "secs": 3600}}});
            std::fs::write(tmp.join("data/library.json"), lib.to_string()).unwrap();
        });
        ui.sees("Game Boy");
        ui.send("up");
        ui.sees("Just Play");
        just_play_press(&mut ui);
        ui.wait(|d| d.card.tmp.join("run-game.started").exists());
        assert_eq!(launches(&ui), 1, "{}", ui.log());
        assert!(!ui.log().contains("Broken Route"), "the game with no core is not started: {}", ui.log());
        assert!(ui.log().contains("just play"), "{}", ui.log());
    }

    /// Just Play has its own switch. A `curator.json` from before it (no key) keeps what the player saw: Lens off, no Just
    /// Play row. With the key it is the switch that counts, whatever the Lens says.
    #[test]
    fn just_play_has_its_own_switch_and_an_older_lens_off_keeps_it_off() {
        let mut ui = Driver::start("just-play-off", true, |tmp, _| {
            std::fs::write(tmp.join("data/curator.json"), r#"{"lens":false}"#).unwrap();
        });
        ui.sees("Game Boy");
        ui.send("up");
        // Search is the row above the systems, nothing between.
        let home = ui.sees("Find any game by its name");
        assert!(!home.contains("Just Play"), "{home}");
        let mut ui = Driver::start("just-play-own-switch", true, |tmp, _| {
            std::fs::write(tmp.join("data/curator.json"), r#"{"lens":false,"just_play":true}"#).unwrap();
        });
        ui.sees("Game Boy");
        ui.send("up");
        let home = ui.sees("Just Play");
        assert!(home.contains("Picks a game for you and starts it."), "Just Play without the Lens: {home}");
    }

    /// The Lens by itself on Home (`Prefs::lens_alone`): its line, which no other row has.
    const LENS_LINE: &str = "Pick by mood, time or how you like to play";
    /// Curator's start settings on a new Pocket, as its first start leaves them.
    const NEW_POCKET: &str = r#"{"lens":true,"lens_row":true,"just_play":true,"echoes":false,"merge_versions":false}"#;

    /// A card with a game played last, in `look`, with this `curator.json` (None: none).
    fn lens_home(name: &str, look: &str, curator: Option<&str>) -> Driver {
        Driver::start(name, true, |tmp, _| {
            let game = tmp.join("gb/Tobu Tobu Girl (World).gb");
            std::fs::write(tmp.join("data/recents.json"), serde_json::json!([{"system": "gb", "name": "Tobu Tobu Girl", "path": game, "last_played": 1_700_000_000, "play_secs": 600}]).to_string()).unwrap();
            std::fs::write(tmp.join("data/settings.json"), format!(r#"{{"onboarded":true,"seen_version":"9.9.9","motion":"off","art":"off","theme":"{look}"}}"#)).unwrap();
            if let Some(json) = curator {
                std::fs::write(tmp.join("data/curator.json"), json).unwrap();
            }
        })
    }

    fn curator_prefs(d: &Driver) -> pocket_ui::curator::prefs::Prefs {
        pocket_ui::curator::prefs::Prefs::load(&d.card.tmp.join("data"))
    }

    fn lens_open(d: &Driver) -> bool {
        status_of(d).contains("\tplace=curator:Lens\t")
    }

    /// The first start of a new Pocket and the starts after it show the same Home: the Lens by itself above Just Play, one A
    /// away, and nothing of Curator the player did not switch on. The second start used to bring the Curator row, Similar
    /// games and merged versions by itself.
    #[test]
    fn a_new_pocket_has_the_lens_on_home_and_the_next_start_changes_nothing() {
        let mut ui = Driver::new("lens-new-pocket", false);
        ui.sees("Welcome to your Pocket");
        ui.first_start_to_games("Found ");
        ui.send("a");
        ui.sees("How your games stand");
        ui.send("a");
        ui.sees("How cozy should it be?");
        ui.send("a");
        ui.sees("Game Boy");
        ui.wait(|d| settings_json(d)["onboarded"] == true);
        for start in ["first", "second"] {
            let home = ui.sees("Game Boy");
            assert!(!home.contains(LENS_LINE), "{start} start: Home opens below the Lens: {home}");
            // The Cabinet, as a new Pocket has it: up to the Continue shelf's Just Play, the Lens left of it.
            ui.send("up");
            ui.sees("Picks a game for you and starts it.");
            ui.send("left");
            let row = ui.sees(LENS_LINE);
            assert!(!row.contains("Curator"), "{start} start: no Curator beside it: {row}");
            ui.send("a");
            ui.wait(|d| lens_open(d));
            ui.send("b");
            ui.sees(LENS_LINE);
            let p = curator_prefs(&ui);
            assert!(p.lens_alone() && p.just_play && !p.echoes && !p.merge_versions, "{start} start: {p:?}");
            if start == "first" {
                ui.restart(|_, _| {});
            }
        }
    }

    /// A Pocket set up by an older version that never saved a `curator.json` keeps its Curator row, and the Lens stays the
    /// first thing in it: A, A. Never a second row for it.
    #[test]
    fn an_updated_pocket_keeps_its_curator_row_with_the_lens_first_in_it() {
        let mut ui = lens_home("lens-updated", "split", None);
        let home = ui.wait_frame(|t| t.contains("Curator") && t.contains("Tobu Tobu Girl"));
        assert!(!home.contains("Find a game"), "one way in, not two: {home}");
        ui.wait(|d| d.log().contains("games, catalog"));
        ui.send("up\nup\nup\na");
        ui.wait(|d| status_of(d).contains("\tplace=shelf:Curator\t"));
        ui.send("a");
        ui.wait(|d| lens_open(d));
        let p = curator_prefs(&ui);
        assert!(p.echoes && p.merge_versions, "{p:?}");
    }

    /// Home still opens on the game played last with the Lens there, in the list looks and in the Cabinet, and Just Play stays
    /// next to it.
    #[test]
    fn home_opens_on_continue_with_the_lens_beside_just_play() {
        for look in ["shelf", "split", "cabinet"] {
            let mut ui = lens_home(&format!("lens-focus-{look}"), look, Some(NEW_POCKET));
            let back = if look == "cabinet" { "left" } else { "up" };
            let home = ui.sees("Tobu Tobu Girl");
            assert!(!home.contains(LENS_LINE) && !home.contains("Picks a game for you"), "{look}: opens on Continue: {home}");
            ui.send(back);
            ui.sees("Picks a game for you and starts it.");
            ui.send(back);
            ui.sees(LENS_LINE);
            ui.send("a");
            ui.wait(|d| lens_open(d));
        }
    }

    /// Settings › Games › Curator › Lens & smart shelves off takes the Lens off Home, for good, and Home stays on its game.
    #[test]
    fn the_lens_switched_off_is_gone_from_home_and_stays_gone() {
        let mut ui = lens_home("lens-off", "split", Some(NEW_POCKET));
        ui.sees("Find a game");
        ui.send("start");
        ui.wait(|d| status_of(d).contains("place=settings:"));
        for _ in 0..8 {
            if ui.frame().contains("Box art & downloads") {
                break;
            }
            ui.send("r1");
        }
        ui.sees("Box art & downloads");
        // The Curator row, wherever it stands on the page: its line is under the list while it is chosen.
        for _ in 0..20 {
            if ui.frame().contains("Lens, smart shelves") {
                break;
            }
            ui.send("down");
        }
        ui.send("a");
        ui.sees("Just Play on Home");
        ui.send("a");
        ui.wait(|d| !curator_prefs(d).lens);
        for _ in 0..4 {
            if status_of(&ui).contains("place=shelf:") {
                break;
            }
            ui.send("b");
            std::thread::sleep(Duration::from_millis(150));
        }
        let gone = |ui: &mut Driver| {
            let home = ui.wait_frame(|t| t.contains("Tobu Tobu Girl") && t.contains("Just Play"));
            assert!(!home.contains("Find a game") && !home.contains("Curator"), "{home}");
            home
        };
        let home = gone(&mut ui);
        assert!(home.contains("Continue") || home.contains("played"), "still on the game played last: {home}");
        ui.restart(|_, _| {});
        gone(&mut ui);
        assert!(!curator_prefs(&ui).lens && curator_prefs(&ui).just_play);
    }

    /// A `curator.json` with the Lens off, whatever wrote it, never gets the new row.
    #[test]
    fn a_saved_lens_off_never_shows_the_lens_on_home() {
        for (n, json) in [r#"{"lens":false}"#, r#"{"lens":false,"just_play":true}"#, r#"{"lens":false,"lens_row":true,"just_play":true}"#].iter().enumerate() {
            let mut ui = lens_home(&format!("lens-saved-off-{n}"), "split", Some(json));
            let home = ui.sees("Tobu Tobu Girl");
            assert!(!home.contains("Find a game") && !home.contains("Curator"), "{json}: {home}");
        }
    }

    /// The first smart shelf saved from Home's Lens: the Curator row takes the Lens's place, B lands on it, and the shelf stands
    /// on Home. The next start is the same.
    #[test]
    fn the_first_smart_shelf_puts_the_curator_row_in_the_place_of_the_lens() {
        let mut ui = lens_home("lens-first-shelf", "split", Some(NEW_POCKET));
        ui.sees("Find a game");
        ui.wait(|d| d.log().contains("games, catalog"));
        ui.send("up\nup");
        ui.sees(LENS_LINE);
        ui.send("a");
        ui.wait(|d| lens_open(d));
        // On a value X leaves its games out, A turns that into a pick; on the filters X saves.
        ui.send("right\nx");
        ui.wait_frame(|t| lens_picks(t).starts_with("Not ") && t.contains('\u{2212}'));
        ui.send("a");
        ui.wait_frame(|t| !lens_picks(t).starts_with("Not ") && !t.contains('\u{2212}'));
        ui.send("left\nx");
        ui.sees("Name the shelf");
        ui.send("start");
        ui.wait(|d| curator_prefs(d).shelves.len() == 1);
        ui.wait(|d| lens_open(d));
        ui.send("b");
        let shelf = curator_prefs(&ui).shelves[0].name.clone();
        let home = ui.wait_frame(|t| t.contains("Curator") && t.contains("Tobu Tobu Girl"));
        assert!(!home.contains("Find a game") && home.contains(&shelf), "{shelf} on Home: {home}");
        ui.send("a");
        ui.wait(|d| status_of(d).contains("\tplace=shelf:Curator\t"));
        ui.restart(|_, _| {});
        let home = ui.wait_frame(|t| t.contains("Curator") && t.contains(&shelf));
        assert!(!home.contains("Find a game"), "{home}");
    }

    /// Alpha, Beta and Gamma: every game, the Game Boy's, the Sega CD's.
    const THREE_SHELVES: &str = r#"{"lens":true,"just_play":true,"echoes":true,"merge_versions":false,"shelves":[
        {"name":"Alpha","lens":{"picks":{}},"pinned":true},
        {"name":"Beta","lens":{"picks":{"system":["gb"]}},"pinned":true},
        {"name":"Gamma","lens":{"picks":{"system":["segacd"]}},"pinned":true}]}"#;

    fn at_place(d: &Driver, place: &str) -> bool {
        status_of(d).contains(&format!("\tplace={place}\t"))
    }

    /// The smart shelves on the card: each one's name and filters.
    fn shelves_on_card(d: &Driver) -> Vec<(String, String)> {
        curator_prefs(d).shelves.into_iter().map(|s| (s.name, serde_json::to_string(&s.lens.picks).unwrap())).collect()
    }

    /// From Home to Curator's list: its row is the first (Up stops there).
    fn open_curator(d: &mut Driver) {
        d.send("up\nup\nup\nup\nup\nup\na");
        d.wait(|d| at_place(d, "shelf:Curator"));
    }

    /// Presses `key` until the frame has `line` in it.
    fn press_until(d: &mut Driver, key: &str, line: &str) {
        for _ in 0..24 {
            if d.frame().contains(line) {
                return;
            }
            d.send(key);
        }
        panic!("no {line:?} after 24 times {key}: {}", d.frame());
    }

    /// From Home to Settings › Help & tools › How you like to play.
    fn open_the_profiles(d: &mut Driver) {
        d.send("start");
        d.wait(|d| status_of(d).contains("place=settings:"));
        press_until(d, "l1", "How you like to play");
        d.send("down\ndown\ndown\na");
        d.sees("Clean shelf, ready out of the box.");
    }

    /// The shelf taken on that page, and back on Home.
    fn take_the_shelf_profile(d: &mut Driver) {
        d.send("up\nup\nup\na");
        d.wait(|d| !curator_prefs(d).echoes);
        for _ in 0..6 {
            d.frame();
            if at_place(d, "shelf:Home") {
                return;
            }
            d.send("b");
        }
        panic!("not back on Home: {}", status_of(d));
    }

    /// "The shelf" taken again over a Pocket with a smart shelf, then its last smart shelf deleted, here or in the browser, in
    /// the same run or the next: the Curator row stays, for good. It used to go, with the Lens by itself in its place.
    #[test]
    fn the_shelf_profile_and_the_last_shelf_deleted_leave_the_curator_row() {
        for (web, restart) in [(false, false), (false, true), (true, false), (true, true)] {
            let case = format!("{}{}", if web { "web" } else { "here" }, if restart { "-restart" } else { "" });
            let mut ui = lens_home(&format!("profile-{case}"), "split", Some(&NEW_POCKET.replace(r#""echoes":false"#, r#""echoes":true"#)));
            ui.sees("Find a game");
            ui.wait(|d| d.log().contains("games, catalog"));
            ui.send("up\nup");
            ui.sees(LENS_LINE);
            ui.send("a");
            ui.wait(|d| lens_open(d));
            ui.send("right\na\nleft\nx");
            ui.sees("Name the shelf");
            ui.send("start");
            ui.wait(|d| curator_prefs(d).shelves.len() == 1);
            ui.wait(|d| lens_open(d));
            ui.send("b");
            ui.wait_frame(|t| t.contains("Curator") && t.contains("Tobu Tobu Girl"));
            open_the_profiles(&mut ui);
            take_the_shelf_profile(&mut ui);
            let kept = |ui: &mut Driver, when: &str| {
                let home = ui.wait_frame(|t| t.contains("Curator") && t.contains("Tobu Tobu Girl"));
                assert!(!home.contains("Find a game"), "{case}, {when}: {home}");
            };
            kept(&mut ui, "after the profile");
            if restart {
                ui.restart(|_, _| {});
                kept(&mut ui, "after the profile, started again");
                ui.wait(|d| d.log().contains("games, catalog"));
            }
            let name = curator_prefs(&ui).shelves[0].name.clone();
            if web {
                ui.send(&format!("page web-shelf-gone:0:{name}"));
            } else {
                open_curator(&mut ui);
                ui.send("down\nx");
                ui.sees("Change the filters");
                press_until_deleted(&mut ui);
            }
            ui.wait(|d| curator_prefs(d).shelves.is_empty());
            if !web {
                ui.send("b");
                ui.wait(|d| { d.frame(); at_place(d, "shelf:Home") });
            }
            kept(&mut ui, "the last shelf deleted");
            let p = curator_prefs(&ui);
            assert!(p.lens && !p.lens_alone(), "{case}: {p:?}");
            ui.restart(|_, _| {});
            kept(&mut ui, "started again without a shelf");
        }
    }

    /// A shelf deleted in the browser while the profiles are open stays deleted: a profile sets switches, never the shelves.
    #[test]
    fn a_profile_brings_no_shelf_back_that_the_browser_deleted_meanwhile() {
        let mut ui = lens_home("profile-web-gone", "split", Some(THREE_SHELVES));
        ui.wait_frame(|t| t.contains("Curator") && t.contains("Tobu Tobu Girl"));
        let was = shelves_on_card(&ui);
        open_the_profiles(&mut ui);
        ui.send("page web-shelf-gone:0:Alpha");
        ui.wait(|d| d.log().contains("test web edit: Ok"));
        take_the_shelf_profile(&mut ui);
        assert_eq!(shelves_on_card(&ui), was[1..]);
        let home = ui.wait_frame(|t| t.contains("Curator") && t.contains("Beta"));
        assert!(!home.contains("Alpha"), "{home}");
    }

    /// The card refuses what the browser changed: the browser hears it, and the Pocket shows its shelves as they are saved.
    #[test]
    fn a_shelf_deleted_in_the_browser_stays_when_the_card_refuses_it() {
        let mut ui = lens_home("web-gone-refused", "split", Some(THREE_SHELVES));
        ui.wait_frame(|t| t.contains("Alpha") && t.contains("Tobu Tobu Girl"));
        let file = ui.card.tmp.join("data/curator.json");
        std::fs::rename(&file, ui.card.tmp.join("kept.json")).unwrap();
        std::fs::create_dir(&file).unwrap();
        std::fs::write(file.join("note"), "mine").unwrap();
        ui.send("page web-shelf-gone:0:Alpha");
        ui.wait(|d| d.log().contains("test web edit: "));
        assert!(ui.log().contains("test web edit: Err("), "{}", ui.log());
        for name in ["Alpha", "Beta", "Gamma"] {
            ui.sees(name);
        }
        // The card works again: the same edit goes through.
        std::fs::remove_dir_all(&file).unwrap();
        std::fs::rename(ui.card.tmp.join("kept.json"), &file).unwrap();
        ui.send("page web-shelf-gone:0:Alpha");
        ui.wait(|d| d.log().contains("test web edit: Ok"));
        ui.wait_frame(|t| t.contains("Beta") && !t.contains("Alpha"));
        assert_eq!(shelves_on_card(&ui).len(), 2);
    }

    /// The card gives no answer about the note beside curator.json (a folder in its place can't be read): a shelf's pin, order, new
    /// name and removal and a new shelf from the Lens all say that they were not saved, and the list shows the shelves as they are
    /// on the card. The Lens stays nobody's: X names a new shelf again. Once the card answers, another shelf's pin is saved alone.
    #[test]
    fn a_smart_shelf_edit_the_card_refuses_is_taken_back() {
        const REFUSED: &str = "Could not save: is the SD card full?";
        let mut ui = on_beta("shelf-refused");
        let file = ui.card.tmp.join("data/curator.json");
        let note = ui.card.tmp.join("data/curator.json.partial");
        let was = std::fs::read(&file).unwrap();
        std::fs::create_dir(&note).unwrap();
        for (what, keys) in [("pin", "y"), ("order", "x\ndown\na\ndown\na"), ("rename", "x\ndown\ndown\na\nb\nstart"), ("delete", "x\ndown\ndown\ndown\ndown\na")] {
            ui.send(keys);
            ui.sees(REFUSED);
            ui.send("b");
            let list = ui.wait_frame(|t| !t.contains(REFUSED));
            assert!(at_place(&ui, "shelf:Curator"), "{what}: {}", status_of(&ui));
            for name in ["Alpha", "Beta", "Gamma"] {
                assert!(list.contains(name), "{what}: {name} on the list: {list}");
            }
            assert_eq!(std::fs::read(&file).unwrap(), was, "{what}");
        }
        // A new shelf from the Lens.
        ui.send("up\nup\na");
        ui.wait(|d| lens_open(d));
        ui.send("right\na\nleft\nx");
        ui.sees("Name the shelf");
        ui.send("start");
        ui.sees(REFUSED);
        ui.send("b");
        ui.wait_frame(|t| !t.contains(REFUSED));
        assert!(lens_open(&ui), "{}", status_of(&ui));
        ui.send("x");
        let keyboard = ui.sees("Name the shelf");
        assert!(!keyboard.contains("Save the shelf"), "{keyboard}");
        std::fs::remove_dir(&note).unwrap();
        // Every letter taken off and once more B leaves the keyboard, B again the Lens. On the list Gamma: only its pin is saved.
        for _ in 0..40 {
            ui.frame();
            if at_place(&ui, "shelf:Curator") {
                break;
            }
            ui.send("b");
        }
        assert!(at_place(&ui, "shelf:Curator"), "{}", status_of(&ui));
        ui.send("up\nup\nup\nup\ndown\ndown\ndown\ny");
        ui.wait(|d| std::fs::read(&file).is_ok_and(|now| now != was) && curator_prefs(d).shelves.iter().any(|s| !s.pinned));
        let mut want: pocket_ui::curator::prefs::Prefs = serde_json::from_slice(&was).unwrap();
        want.shelves[2].pinned = false;
        assert_eq!(curator_prefs(&ui).shelves, want.shelves);
    }

    /// Play history off, Pixel Path on (also over every game) and a shelf in `curator.json`; its last good copy is from before the
    /// history was switched off, and is noted to be behind. Library data is on, and merged from [`library_data_syncs`] on.
    fn curator_with_an_old_copy(name: &str) -> Driver {
        let mut ui = Driver::start(name, true, |tmp, cmd| {
            let data = tmp.join("data");
            let json = |history: bool| format!(r#"{{"lens":true,"just_play":true,"echoes":true,"merge_versions":false,"pixel_path":true,"history":{history},"shelves":[{{"name":"Alpha","lens":{{"picks":{{}}}},"pinned":true}}]}}"#);
            std::fs::write(data.join("settings.json"), r#"{"onboarded":true,"seen_version":"9.9.9","motion":"off","art":"off","theme":"split","over_game":"pixel"}"#).unwrap();
            std::fs::write(data.join("curator.json"), json(false)).unwrap();
            std::fs::write(data.join("curator.json.bak"), json(true)).unwrap();
            let copy = pocket_ui::pocket_sync::sha256_hex(json(true).as_bytes());
            let note = serde_json::json!({"layers": [], "whole": true, "behind": {"copy": copy, "values": [{"at": ["shelf", "racing", "pinned"], "v": true}]}});
            std::fs::write(data.join("curator.json.partial"), note.to_string()).unwrap();
            std::fs::create_dir_all(data.join(pocket_ui::library_sync::FOLDER)).unwrap();
            std::fs::write(data.join("sync.json"), r#"{"enabled":true,"library":true}"#).unwrap();
            let config = tmp.join("storage/.config/syncthing");
            std::fs::create_dir_all(&config).unwrap();
            let id = "MFZWI3D-BONSGYC-YLTMRWG-C43ENR5-QXGZDMM-FZWI3DP-BONSGYY-LTMRWAD";
            std::fs::write(config.join("config.xml"), format!(r#"<configuration version="51"><device id="{id}"></device><gui enabled="true"><address>127.0.0.1:9</address><apikey>TestApiKeyNotSecret</apikey></gui></configuration>"#)).unwrap();
            cmd.env("POCKETUI_SYNC_ROOT", tmp.join("storage")).env("POCKETUI_NAV_PROBE", tmp.join("nav.txt"));
        });
        ui.wait_frame(|t| t.contains("Alpha"));
        ui.wait(|d| d.log().contains("games, catalog"));
        ui
    }

    /// The thread that merges Library data runs, and Settings › Syncthing opens, which asks it for a pass at once.
    fn library_data_syncs(ui: &mut Driver) {
        ui.send("page library-sync\npage sync");
    }

    /// Presses `key` until the row `row` has the focus.
    fn focus_on(ui: &mut Driver, key: &str, row: &str) {
        for _ in 0..40 {
            ui.frame();
            if focused_in(&nav_record(ui)).as_deref() == Some(row) {
                return;
            }
            ui.send(key);
        }
        panic!("{row} never has the focus: {}", ui.frame());
    }

    /// From Home to Settings › Games › Curator.
    fn open_curator_settings(ui: &mut Driver) {
        ui.send("start");
        ui.wait(|d| { d.frame(); status_of(d).contains("place=settings:") });
        for _ in 0..12 {
            if ui.frame().lines().any(|l| l == "Curator") {
                break;
            }
            ui.send("r1");
        }
        focus_on(ui, "down", "Curator");
        ui.send("a");
        ui.sees("Lens & smart shelves");
    }

    /// The value beside `row` in Settings › Curator.
    fn curator_row(ui: &mut Driver, row: &str) -> String {
        let frame = ui.frame();
        frame.lines().skip_while(|l| *l != row).nth(1).unwrap_or_else(|| panic!("no {row}: {frame}")).to_string()
    }

    fn back_home(ui: &mut Driver) {
        for _ in 0..8 {
            ui.frame();
            if at_place(ui, "shelf:Home") {
                return;
            }
            ui.send("b");
        }
        panic!("not back on Home: {}", status_of(ui));
    }

    /// From Home to the card `title` of How you like to play › Choose for yourself (the row chosen there for switches of one's own).
    fn open_the_card(ui: &mut Driver, title: &str) {
        open_the_profiles(ui);
        ui.send("a");
        ui.sees("Choose for yourself");
        go_to_card(ui, "r1", title);
    }

    fn go_to_card(ui: &mut Driver, key: &str, title: &str) {
        for _ in 0..40 {
            if ui.frame().lines().any(|l| l == title) {
                return;
            }
            ui.send(key);
        }
        panic!("no card {title}: {}", ui.frame());
    }

    /// Whether the card shown says that its switch stands at Off.
    fn card_is_off(ui: &mut Driver) -> bool {
        let lines: Vec<String> = ui.frame().lines().map(str::to_string).collect();
        lines.windows(2).any(|w| w[0] == "Off" && w[1] == "Now")
    }

    /// curator.json is lost while the app runs, and only a sync may save it. Play history switched on there, in Settings › Curator or
    /// on its card, is refused: the switch stays as it was confirmed, the levels that hang on Pixel Path as well, and the sync that
    /// then saves the list by itself writes the confirmed value, for the next start too.
    #[test]
    fn a_switch_refused_over_a_lost_curator_list_is_not_saved_by_the_next_sync() {
        for on_card in [false, true] {
            let mut ui = curator_with_an_old_copy(&format!("switch-refused-{}", if on_card { "card" } else { "settings" }));
            let data = ui.card.tmp.join("data");
            let file = data.join("curator.json");
            let confirmed = curator_prefs(&ui);
            assert!(!confirmed.history && confirmed.pixel_path);
            let settings = settings_json(&ui)["over_game"].clone();
            assert_eq!(settings, "pixel");
            std::fs::remove_file(&file).unwrap();
            if on_card {
                open_the_card(&mut ui, "Play history");
                assert!(card_is_off(&mut ui));
                ui.send("up\na");
                ui.wait(|d| d.log().contains("curator.json: damaged or gone"));
                go_to_card(&mut ui, "l1", "Play history");
                assert!(card_is_off(&mut ui), "the card shows the switch as it is saved: {}", ui.frame());
                ui.send("start");
                back_home(&mut ui);
                open_curator_settings(&mut ui);
            } else {
                open_curator_settings(&mut ui);
                for row in ["Play history", "Pixel Path in the pause menu"] {
                    let before = curator_row(&mut ui, row);
                    focus_on(&mut ui, "down", row);
                    ui.send("a");
                    ui.wait(|d| d.log().contains("curator.json: damaged or gone"));
                    assert_eq!(curator_row(&mut ui, row), before, "{row}");
                }
            }
            assert_eq!(curator_row(&mut ui, "Play history"), "Off", "card {on_card}");
            assert_eq!(curator_row(&mut ui, "Pixel Path in the pause menu"), "On", "card {on_card}");
            assert!(!file.exists(), "card {on_card}: only a sync may save it");
            back_home(&mut ui);
            library_data_syncs(&mut ui);
            ui.wait(|d| d.log().contains("library sync: 0 applied"));
            ui.wait(|_| std::fs::read(&file).is_ok_and(|b| serde_json::from_slice::<serde_json::Value>(&b).is_ok()));
            assert_eq!(curator_prefs(&ui), confirmed, "card {on_card}: what the sync saved");
            assert_eq!(settings_json(&ui)["over_game"], settings, "card {on_card}: Over the game");
            ui.restart(|tmp, cmd| {
                cmd.env("POCKETUI_NAV_PROBE", tmp.join("nav.txt"));
            });
            ui.wait_frame(|t| t.contains("Alpha"));
            open_curator_settings(&mut ui);
            assert_eq!(curator_row(&mut ui, "Play history"), "Off", "card {on_card}: started again");
        }
    }

    /// The card refuses Play history on its feature card and works again: the next switch changed on the cards is saved alone.
    #[test]
    fn a_refused_feature_card_does_not_come_along_with_the_next_one() {
        let mut ui = curator_with_an_old_copy("card-refused-next");
        let note = ui.card.tmp.join("data/curator.json.partial");
        let kept = std::fs::read(&note).unwrap();
        let was = curator_prefs(&ui);
        open_the_card(&mut ui, "Play history");
        // The card gives no answer about the note.
        std::fs::remove_file(&note).unwrap();
        std::fs::create_dir(&note).unwrap();
        ui.send("up\na");
        ui.wait(|d| d.frame().lines().all(|l| l != "Play history"));
        assert_eq!(curator_prefs(&ui), was, "refused");
        std::fs::remove_dir(&note).unwrap();
        std::fs::write(&note, kept).unwrap();
        go_to_card(&mut ui, "l1", "Similar games");
        ui.send("down\na");
        ui.wait(|d| !curator_prefs(d).echoes);
        assert_eq!(curator_prefs(&ui), pocket_ui::curator::prefs::Prefs { echoes: false, ..was });
    }

    /// curator.json is lost, and Pixel Path switched off on its card is refused. The next card, Pixel Path over every game, opened on
    /// that change: it stands on On again, and A without moving leaves it on, on the card and for the next start.
    #[test]
    fn a_twice_after_a_refused_pixel_path_leaves_it_over_every_game() {
        const NEXT: &str = "Pixel Path over every game";
        let is_on = |ui: &mut Driver| ui.frame().lines().collect::<Vec<_>>().windows(2).any(|w| w == ["On", "Now"]);
        let mut ui = curator_with_an_old_copy("card-refused-twice");
        assert!(curator_prefs(&ui).pixel_path);
        assert_eq!(settings_json(&ui)["over_game"], "pixel");
        open_the_card(&mut ui, "Pixel Path");
        assert!(is_on(&mut ui), "{}", ui.frame());
        let file = ui.card.tmp.join("data/curator.json");
        std::fs::remove_file(&file).unwrap();
        ui.send("down\na");
        ui.wait(|d| d.log().contains("curator.json: damaged or gone"));
        ui.wait(|d| d.frame().lines().any(|l| l == NEXT));
        assert!(is_on(&mut ui), "{}", ui.frame());
        assert!(!file.exists(), "refused");
        ui.send("a");
        ui.wait(|d| d.frame().lines().all(|l| l != NEXT));
        assert_eq!(settings_json(&ui)["over_game"], "pixel", "A without moving");
        go_to_card(&mut ui, "l1", NEXT);
        assert!(is_on(&mut ui), "{}", ui.frame());
        go_to_card(&mut ui, "l1", "Pixel Path");
        assert!(is_on(&mut ui), "{}", ui.frame());
        ui.restart(|tmp, cmd| {
            cmd.env("POCKETUI_NAV_PROBE", tmp.join("nav.txt"));
        });
        ui.wait_frame(|t| t.contains("Alpha"));
        assert_eq!(settings_json(&ui)["over_game"], "pixel", "started again");
        open_the_card(&mut ui, NEXT);
        assert!(is_on(&mut ui), "started again: {}", ui.frame());
    }

    /// The options of a smart shelf are open: its Delete, the last of them.
    fn press_until_deleted(d: &mut Driver) {
        d.send("down\ndown\ndown\ndown\na");
        d.wait(|d| curator_prefs(d).shelves.is_empty());
    }

    /// On Curator's list with Beta chosen (the Lens, Alpha, Beta).
    fn on_beta(name: &str) -> Driver {
        let mut ui = lens_home(name, "split", Some(THREE_SHELVES));
        ui.wait_frame(|t| t.contains("Curator") && t.contains("Tobu Tobu Girl"));
        ui.wait(|d| d.log().contains("games, catalog"));
        open_curator(&mut ui);
        ui.send("down\ndown");
        ui
    }

    /// Alpha deleted in the browser while Beta is chosen, open, or on Home: the player stays on Beta.
    #[test]
    fn a_shelf_deleted_in_the_browser_leaves_the_player_on_the_one_chosen() {
        let mut ui = on_beta("web-gone-chosen");
        let was = shelves_on_card(&ui);
        ui.send("page web-shelf-gone:0:Alpha");
        ui.wait(|d| d.log().contains("test web edit: Ok"));
        assert_eq!(shelves_on_card(&ui), was[1..], "Beta and Gamma as they were");
        ui.send("a");
        ui.wait(|d| { d.frame(); status_of(d).contains("\tplace=shelf:Shelf(") });
        assert!(at_place(&ui, "shelf:Shelf(0)"), "Beta, now the first: {}", status_of(&ui));
        ui.sees("Tobu Tobu Girl");
        // The open one itself deleted: back on Curator's list, and it says what went.
        ui.send("page web-shelf-gone:0:Beta");
        ui.wait(|d| { d.frame(); at_place(d, "shelf:Curator") });
        ui.sees("Deleted");
        assert_eq!(shelves_on_card(&ui), was[2..], "Gamma as it was");
        // A console chosen on Home, with the shelves in front of it: A still opens that console.
        let mut ui = lens_home("web-gone-home", "split", Some(THREE_SHELVES));
        ui.wait_frame(|t| t.contains("Gamma") && t.contains("Tobu Tobu Girl"));
        ui.wait(|d| d.log().contains("games, catalog"));
        // Continue, the three shelves, then the first console.
        ui.send("down\ndown\ndown\ndown\npage web-shelf-gone:0:Alpha");
        ui.wait(|d| d.log().contains("test web edit: Ok"));
        ui.send("a");
        ui.wait(|d| { d.frame(); !at_place(d, "shelf:Home") });
        assert!(at_place(&ui, "shelf:Games(0)"), "{}", status_of(&ui));
    }

    /// The name of a shelf being saved is on the keyboard when the browser deletes or renames shelves: what is saved goes over
    /// the shelf it was opened on, and over no other. With that one gone, the filters are still there for a new shelf.
    #[test]
    fn saving_a_shelf_never_goes_over_another_one_the_browser_moved_there() {
        let save_beta = |name: &str| {
            let mut ui = on_beta(name);
            ui.send("x");
            ui.sees("Change the filters");
            ui.send("a");
            ui.wait(|d| lens_open(d));
            ui.send("x");
            ui.sees("Save the shelf");
            ui
        };
        let edited = |ui: &mut Driver, page: &str| {
            ui.send(page);
            ui.wait(|d| d.log().contains("test web edit: Ok"));
        };
        // Alpha before it deleted: saved over Beta, at its new place.
        let mut ui = save_beta("web-gone-saving");
        let was = shelves_on_card(&ui);
        edited(&mut ui, "page web-shelf-gone:0:Alpha");
        assert_eq!(shelves_on_card(&ui), was[1..]);
        ui.sees("Save the shelf");
        ui.send("start");
        ui.wait(|d| { d.frame(); lens_open(d) });
        assert_eq!(shelves_on_card(&ui), was[1..], "Beta saved over Beta, Gamma untouched");
        // Beta renamed in the browser: still the same shelf, with the name on the keyboard.
        let mut ui = save_beta("web-renamed-saving");
        edited(&mut ui, "page web-shelf-name:1:Beta:Handheld");
        assert_eq!(shelves_on_card(&ui)[1].0, "Handheld");
        ui.send("start");
        ui.wait(|d| shelves_on_card(d)[1].0 == "Beta");
        assert_eq!(shelves_on_card(&ui), was, "no shelf more, no other one changed");
        // Beta itself deleted: the Lens with its filters, and a message; X makes a new shelf of them.
        let mut ui = save_beta("web-gone-itself");
        edited(&mut ui, "page web-shelf-gone:1:Beta");
        let said = ui.sees("was deleted.");
        assert!(said.contains("X saves these filters as a new shelf") && !said.contains("Save the shelf"), "{said}");
        assert_eq!(shelves_on_card(&ui), [was[0].clone(), was[2].clone()]);
        ui.send("a");
        ui.wait_frame(|t| !t.contains("was deleted."));
        ui.send("x");
        ui.sees("Name the shelf");
        ui.send("start");
        ui.wait(|d| curator_prefs(d).shelves.len() == 3);
        let now = shelves_on_card(&ui);
        assert_eq!(now[..2], [was[0].clone(), was[2].clone()], "Alpha and Gamma as they were");
        assert_eq!(now[2].1, was[1].1, "Beta's filters");
    }

    /// The rename of a shelf is open when the browser deletes one before it, or the shelf itself.
    #[test]
    fn renaming_a_shelf_never_renames_another_one_the_browser_moved_there() {
        let rename_beta = |name: &str| {
            let mut ui = on_beta(name);
            ui.send("x");
            ui.sees("Change the filters");
            ui.send("down\ndown\na");
            ui.sees("Rename the shelf");
            ui
        };
        let mut ui = rename_beta("web-gone-renaming");
        let was = shelves_on_card(&ui);
        ui.send("page web-shelf-gone:0:Alpha");
        ui.wait(|d| d.log().contains("test web edit: Ok"));
        // The last letter taken off, then done.
        ui.send("b\nstart");
        ui.wait(|d| shelves_on_card(d)[0].0 != "Beta");
        let now = shelves_on_card(&ui);
        assert_eq!((now[0].0.as_str(), &now[0].1, &now[1]), ("Bet", &was[1].1, &was[2]));
        let mut ui = rename_beta("web-gone-renaming-itself");
        ui.send("page web-shelf-gone:1:Beta");
        ui.wait(|d| d.log().contains("test web edit: Ok"));
        ui.wait(|d| { d.frame(); at_place(d, "shelf:Curator") });
        assert_eq!(shelves_on_card(&ui), [was[0].clone(), was[2].clone()]);
    }

    /// The first smart shelf comes from another Pocket while the Lens by itself, or a console, is chosen on Home: the Curator
    /// row takes the Lens's place, and A opens what was chosen.
    #[test]
    fn the_first_shelf_from_another_pocket_leaves_the_player_where_they_were() {
        // Search, the Lens, Just Play, Continue, then the consoles.
        for (name, keys, opens) in [("lens", "up\nup", "shelf:Curator"), ("console", "down", "shelf:Games(0)")] {
            let mut ui = lens_home(&format!("sync-first-{name}"), "split", Some(NEW_POCKET));
            ui.sees("Find a game");
            ui.wait(|d| d.log().contains("games, catalog"));
            ui.send(keys);
            ui.frame();
            ui.send("page sync-shelf:Racing");
            ui.wait(|d| d.log().contains("library sync: 1 applied"));
            let home = ui.wait_frame(|t| t.contains("Curator") && t.contains("Racing"));
            assert!(!home.contains("Find a game"), "{name}: {home}");
            assert_eq!(shelves_on_card(&ui).len(), 1);
            ui.send("a");
            ui.wait(|d| { d.frame(); !at_place(d, "shelf:Home") });
            assert!(at_place(&ui, opens), "{name}: {}", status_of(&ui));
        }
    }

    /// The first start up to its last page.
    fn first_start_to_its_last_page(ui: &mut Driver) {
        ui.sees("Welcome to your Pocket");
        ui.first_start_to_games("Found ");
        ui.send("a");
        ui.sees("How your games stand");
        ui.send("a");
        ui.sees("How cozy should it be?");
    }

    const NOT_SAVED: &str = "Your setup could not be saved.";

    /// The end of the first start on a card that refuses the first file, or the second, or has something else under the first
    /// one's name: it says so and stays, the card never says the first start ran, and the next try goes through. The start
    /// after that has the same settings.
    #[test]
    fn a_first_start_the_card_refuses_says_so_stays_and_can_be_tried_again() {
        for case in ["curator-folder", "curator-link", "settings", "settings-copy"] {
            let mut ui = Driver::new(&format!("first-refused-{case}"), false);
            first_start_to_its_last_page(&mut ui);
            let data = ui.card.tmp.join("data");
            // A folder with something in it can't be written over: the file is refused as on a full card.
            let block = |file: &str| {
                let _ = std::fs::remove_file(data.join(file));
                std::fs::create_dir(data.join(file)).unwrap();
                std::fs::write(data.join(file).join("note"), "mine").unwrap();
            };
            let blocked = if case.starts_with("settings") {
                // The first start alone, with nothing saved on the way, and one whose welcome had saved a choice.
                if case == "settings-copy" {
                    std::fs::write(data.join("settings.json.bak"), r#"{"onboarded":false}"#).unwrap();
                }
                assert_eq!(data.join("settings.json.bak").exists(), case == "settings-copy", "{case}");
                block("settings.json");
                data.join("settings.json")
            } else if case == "curator-folder" {
                block("curator.json");
                data.join("curator.json")
            } else {
                std::os::unix::fs::symlink(data.join("gone.json"), data.join("curator.json")).unwrap();
                data.join("curator.json")
            };
            ui.send("a");
            ui.sees(NOT_SAVED);
            assert!(!pocket_ui::settings::Settings::load(&data).onboarded, "{case}: the card doesn't say the first start ran");
            assert_eq!(data.join("curator.json").is_file(), case.starts_with("settings"), "{case}");
            // Closed, the page is still there; started again as well.
            ui.send("a");
            ui.wait_frame(|t| t.contains("How cozy should it be?") && !t.contains(NOT_SAVED));
            if case != "curator-link" {
                ui.restart(|_, _| {});
                // The welcome is answered: it goes on where a look is picked.
                ui.sees("How your games stand");
                ui.send("a");
                ui.sees("How cozy should it be?");
            }
            if case == "curator-link" { std::fs::remove_file(&blocked).unwrap() } else { std::fs::remove_dir_all(&blocked).unwrap() }
            ui.send("a");
            ui.wait(|d| pocket_ui::settings::Settings::load(&d.card.tmp.join("data")).onboarded);
            ui.wait(|d| { d.frame(); status_of(d).contains("\tplace=shelf:") });
            let new = pocket_ui::curator::prefs::Prefs::default();
            assert_eq!(curator_prefs(&ui), new, "{case}");
            ui.restart(|_, _| {});
            ui.wait(|d| { d.frame(); status_of(d).contains("\tplace=shelf:") });
            assert_eq!(curator_prefs(&ui), new, "{case}: the next start");
            ui.send("up");
            ui.sees("Picks a game for you and starts it.");
            ui.send("left");
            let row = ui.sees(LENS_LINE);
            assert!(!row.contains("Curator"), "{case}: {row}");
        }
    }

    /// A card that refuses twice locks nobody out: the games are there to play, and the next start asks again.
    #[test]
    fn a_first_start_refused_twice_opens_the_games_and_asks_again_next_time() {
        let mut ui = Driver::new("first-refused-twice", false);
        first_start_to_its_last_page(&mut ui);
        let blocked = ui.card.tmp.join("data/curator.json");
        std::fs::create_dir(&blocked).unwrap();
        std::fs::write(blocked.join("note"), "mine").unwrap();
        ui.send("a");
        ui.sees(NOT_SAVED);
        ui.send("a");
        ui.wait_frame(|t| !t.contains(NOT_SAVED));
        ui.send("a");
        ui.sees("Your setup is not saved.");
        ui.send("a");
        ui.wait_frame(|t| t.contains("Game Boy") && !t.contains("not saved"));
        assert!(!pocket_ui::settings::Settings::load(&ui.card.tmp.join("data")).onboarded);
        ui.restart(|_, _| {});
        ui.wait(|d| { d.frame(); status_of(d).contains("\tplace=setup:") });
    }

    /// Easy and Kids Mode keep their own Home, and a card without games offers nothing to find.
    #[test]
    fn the_lens_is_not_on_easy_nor_in_kids_mode_nor_on_an_empty_card() {
        let mut easy = lens_home("lens-easy", "big", Some(NEW_POCKET));
        easy.sees("Tobu Tobu Girl");
        for key in ["left", "right", "right"] {
            easy.send(key);
            let f = easy.frame();
            assert!(!f.contains("Find a game") && !f.contains(LENS_LINE), "Easy: {f}");
        }
        let mut kids = kids_card_with_failing_game("lens-kids", |tmp| std::fs::write(tmp.join("data/curator.json"), NEW_POCKET).unwrap());
        let f = kids.sees("Tobu Tobu Girl");
        assert!(!f.contains("Find a game") && !f.contains(LENS_LINE), "Kids Mode: {f}");
        let mut empty = empty_card("lens-empty", "split");
        let first = empty.wait_frame(|t| !t.trim().is_empty());
        empty.send("b");
        std::thread::sleep(Duration::from_millis(300));
        for f in [first, empty.frame()] {
            assert!(!f.contains("Find a game") && !f.contains(LENS_LINE), "no games: {f}");
        }
    }

    /// X on Just Play shows the game A would start, with the reason, and starts nothing; Right brings another; A plays it.
    #[test]
    fn x_on_just_play_shows_the_pick_with_its_reason_and_right_brings_another() {
        let mut ui = Driver::new("just-play-card", true);
        ui.sees("Game Boy");
        ui.send("up");
        ui.sees("Just Play");
        // The index is made on a thread: X once it is there (a second X on the card would be the note's).
        ui.wait(|d| d.log().contains("games, catalog"));
        ui.send("x");
        // The pick's card: "RIGHT Another" is in its hints only when Just Play opened it (the reason line is over the facts).
        let _card = ui.wait_frame(|t| t.contains("Another"));
        assert_eq!(launches(&ui), 0, "X only shows the pick: {}", ui.log());
        let picks = |ui: &Driver| ui.log().lines().filter(|l| l.starts_with("curator: just play")).count();
        let before = picks(&ui);
        ui.send("right");
        ui.wait(|d| picks(d) > before);
        assert_eq!(launches(&ui), 0, "{}", ui.log());
        ui.send("a");
        ui.sees("Play");
        ui.send("a");
        ui.wait(|d| d.card.tmp.join("run-game.started").exists());
    }

    /// Kids Mode has its own start: no Just Play row there.
    #[test]
    fn just_play_is_not_in_kids_mode() {
        let mut d = kids_card_with_failing_game("just-play-kids", |_| {});
        let shelf = d.sees("Tobu Tobu Girl");
        assert!(!shelf.contains("Just Play"), "{shelf}");
    }

    /// Easy plays the game in front with A: no Just Play row there, and none after moving through its shelf.
    #[test]
    fn just_play_is_not_on_easy() {
        let mut ui = Driver::start("just-play-easy", true, |tmp, _| {
            std::fs::write(tmp.join("data/settings.json"), r#"{"onboarded":true,"seen_version":"9.9.9","motion":"off","art":"off","theme":"big"}"#).unwrap();
        });
        let first = ui.sees("Quick settings");
        assert!(!first.contains("Just Play"), "{first}");
        ui.send("right");
        let next = ui.sees(" of ");
        assert!(!next.contains("Just Play"), "{next}");
    }

    /// Settings → Games → Game check on a card with the usual slips: a copy of a game and no BIOS for Sega CD. It runs,
    /// names them, A hides the copy (the file stays). After Add games with a new game on the card, it is offered.
    #[test]
    fn the_game_check_names_what_is_wrong_hides_a_copy_and_is_offered_after_adding_games() {
        let mut ui = Driver::start("game-check", true, |tmp, _| {
            std::fs::copy(tmp.join("gb/Tobu Tobu Girl (World).gb"), tmp.join("gb/Tobu Tobu Girl (World) (1).gb")).unwrap();
        });
        ui.sees("Game Boy");
        ui.send("start");
        ui.sees("Layout");
        ui.send("r1\nr1\nr1\nr1"); // Games
        ui.sees("Add games");
        ui.send("down\ndown\ndown\ndown\na");
        let groups = ui.sees("Same game twice");
        assert!(groups.contains("BIOS files") && groups.contains("games ready"), "{groups}");
        ui.send("down\na");
        ui.sees("Tobu Tobu Girl (World) (1).gb");
        ui.send("a");
        let detail = ui.sees("Hide this copy");
        assert!(detail.contains("Same game twice:"), "{detail}");
        ui.send("a");
        ui.wait(|d| std::fs::read_to_string(d.card.tmp.join("data/library.json")).is_ok_and(|j| j.contains("(1).gb")));
        assert!(ui.card.tmp.join("gb/Tobu Tobu Girl (World) (1).gb").exists(), "hidden, never deleted");
        let left = ui.sees("BIOS files");
        assert!(!left.contains("Same game twice"), "{left}");

        ui.send("b");
        ui.sees("Box art & downloads");
        std::fs::write(ui.card.tmp.join("gb/Pokemon Blau.gb"), b"game").unwrap();
        ui.send("up\nup\na");
        ui.sees("Game Boy");
        ui.send("b");
        let offer = ui.sees("1 new game");
        assert!(offer.contains("Check"), "{offer}");
        ui.send("b");
        ui.sees("Box art & downloads");
    }

    #[test]
    fn a_folder_no_system_knows_can_be_corrected_without_losing_or_restarting_the_game_list() {
        let mut ui = Driver::start("typo-folder", true, |tmp, _| {
            let typo = tmp.join("Retro Stuff");
            std::fs::create_dir(&typo).unwrap();
            std::fs::write(typo.join("Folder Demo.gb"), vec![0u8; 32768]).unwrap();
        });
        ui.sees("Game Boy");
        ui.send("start");
        ui.sees("Layout");
        ui.send("r1\nr1\nr1\nr1"); // Games
        ui.sees("Add games");
        ui.send("down\ndown\ndown\ndown\na");
        ui.sees("Wrong folder or file type");
        // This card has missing Sega CD BIOS first, then the stray-folder group.
        ui.send("down\na");
        ui.sees("Retro Stuff");
        ui.send("a");
        let remedy = ui.sees("Nothing reads this folder");
        assert!(remedy.contains("Retro Stuff"), "the folder is named: {remedy}");
        // A player corrects it on their computer, then asks Game check to look again (X).
        std::fs::rename(ui.card.tmp.join("Retro Stuff/Folder Demo.gb"), ui.card.tmp.join("gb/Folder Demo.gb")).unwrap();
        let applied_before = ui.log().matches("library: the list read again is on the shelf").count();
        ui.send("b\nb\nx");
        ui.wait(|d| d.log().matches("game check:").count() >= 2);
        let checked = ui.sees("games ready");
        assert!(!checked.contains("Wrong folder or file type"), "the corrected folder is no longer a problem: {checked}");
        // Game check and the library rescan are separate workers. If A opens
        // the old one-game list first, the later swap correctly preserves Tobu
        // instead of selecting the newly inserted Folder Demo above it.
        ui.wait(|d| d.log().matches("library: the list read again is on the shelf").count() > applied_before);
        ui.send("b\nhome");
        ui.sees("Game Boy");
        ui.send("a");
        ui.sees("Folder Demo");
        ui.send("down");
        ui.sees("Tobu Tobu Girl"); // The previous game is still reachable beside the new one.
        assert_eq!(std::fs::metadata(ui.card.tmp.join("gb/Folder Demo.gb")).unwrap().len(), 32768);
    }

    /// A folder another card calls the system ("Game Boy" for gb) is read as it, without a rename and without a word to the player.
    #[test]
    fn a_folder_with_another_cards_name_is_read_as_the_system() {
        let mut ui = Driver::start("other-name-folder", true, |tmp, _| {
            let other = tmp.join("Game Boy (GB)");
            std::fs::create_dir(&other).unwrap();
            std::fs::write(other.join("Folder Demo.gb"), vec![0u8; 32768]).unwrap();
        });
        ui.sees("Game Boy");
        ui.send("a");
        ui.sees("Folder Demo");
        ui.send("down");
        ui.sees("Tobu Tobu Girl"); // beside the game of the system's own folder
        assert_eq!(std::fs::metadata(ui.card.tmp.join("Game Boy (GB)/Folder Demo.gb")).unwrap().len(), 32768, "the card is as it was");
        assert!(ui.card.tmp.join("Game Boy (GB)").is_dir() && !ui.card.tmp.join("gb/Folder Demo.gb").exists());
    }

    /// A fresh ROCKNIX card holds an empty roms/pico-8/Splore.png and nothing else; it is not a game without PICO-8,
    /// so the page is "No games yet", not a shelf with a game that does not start.
    #[test]
    fn a_card_with_only_rocknixs_splore_says_no_games_yet() {
        let mut ui = Driver::start("splore-only", true, |tmp, _| {
            for f in ["gb/Tobu Tobu Girl (World).gb", "segacd/Pocket CD Demo (USA).cue", "segacd/Pocket CD Demo (USA).bin"] {
                std::fs::remove_file(tmp.join(f)).unwrap();
            }
            let pico = tmp.join("pico-8");
            std::fs::create_dir_all(&pico).unwrap();
            std::fs::write(pico.join("Splore.png"), b"").unwrap();
            let cfg = std::fs::read_to_string(tmp.join("es_systems.cfg")).unwrap().replace(
                "</systemList>",
                &format!("  <system><name>pico-8</name><fullname>PICO-8</fullname><path>{}</path><extension>.p8 .png</extension><command>true</command></system>\n</systemList>", pico.display()),
            );
            std::fs::write(tmp.join("es_systems.cfg"), cfg).unwrap();
        });
        let home = ui.sees("No games yet");
        assert!(!home.contains("Splore") && !home.contains("PICO-8"), "{home}");
    }

    /// With official PICO-8 installed (`roms/pico-8/aarch64/pico8_64`), ROCKNIX's 0-byte `Splore.png` and an
    /// empty `zzzsplore.p8` appear on the shelf, have no "File is empty (0 bytes)" problem on their game card,
    /// and launch cleanly, while a real 0-byte cart in `roms/pico-8` is still flagged and blocked.
    #[test]
    fn installed_pico8_shows_splore_without_empty_warning_and_launches_it() {
        let mut ui = Driver::start("splore-installed", true, |tmp, cmd| {
            for f in ["gb/Tobu Tobu Girl (World).gb", "segacd/Pocket CD Demo (USA).cue", "segacd/Pocket CD Demo (USA).bin"] {
                std::fs::remove_file(tmp.join(f)).unwrap();
            }
            let pico = tmp.join("pico-8");
            std::fs::create_dir_all(pico.join("aarch64")).unwrap();
            std::fs::create_dir_all(tmp.join("bios")).unwrap();
            std::fs::write(pico.join("aarch64/pico8_64"), b"x").unwrap();
            std::fs::write(pico.join("Broken.p8"), b"").unwrap();
            std::fs::write(pico.join("Splore.png"), b"").unwrap();
            std::fs::write(pico.join("zzzsplore.p8"), b"").unwrap();
            let cfg = format!(
                "<systemList><system><name>pico-8</name><fullname>PICO-8</fullname><path>{}</path><extension>.p8 .png</extension><command>true</command><emulators><emulator name=\"pico-8\"><cores><core default=\"true\">pico8</core></cores></emulator><emulator name=\"retroarch\"><cores><core>fake08</core></cores></emulator></emulators></system></systemList>",
                pico.display()
            );
            std::fs::write(tmp.join("es_systems.cfg"), cfg).unwrap();
            cmd.env("POCKETUI_BIOS", tmp.join("bios"));
        });
        ui.sees("PICO-8");
        ui.send("a");
        ui.sees("Broken");
        // 1. A real 0-byte cart (`Broken.p8`, first alphabetically) is still marked broken on its card and blocked on launch.
        ui.send("x");
        let broken_card = ui.sees("File is empty (0 bytes)");
        assert!(broken_card.contains("Recopy the ROM") && !broken_card.contains("Game details"), "{broken_card}");
        ui.send("b");
        ui.wait_frame(|f| f.contains("Broken") && f.contains("Details"));
        ui.send("a");
        let blocked = ui.sees("0 bytes");
        assert!(blocked.contains("Broken"), "{blocked}");
        assert!(!ui.card.tmp.join("run-game.started").exists(), "real empty cart must not launch");
        ui.send("b");
        ui.wait_frame(|f| f.contains("Broken") && f.contains("Details"));
        // 2. Move to zzzsplore: on the shelf, no empty-file warning on its card.
        ui.send("right");
        ui.sees("Splore");
        ui.send("right");
        ui.sees("Zzzsplore");
        ui.send("x");
        let zzz_card = ui.wait_frame(|f| f.contains("Zzzsplore") && !f.contains("Details"));
        assert!(!zzz_card.contains("File is empty") && !zzz_card.contains("0 bytes") && !zzz_card.contains("Problem"), "Zzzsplore card must not show empty-file error: {zzz_card}");
        ui.send("b");
        ui.wait_frame(|f| f.contains("Zzzsplore") && f.contains("Details"));
        // 3. Move back to Splore: no empty-file problem on its card, and pressing A launches it.
        ui.send("left");
        ui.sees("Splore");
        ui.send("x");
        let splore_card = ui.wait_frame(|f| f.contains("Splore") && !f.contains("Details"));
        assert!(!splore_card.contains("File is empty") && !splore_card.contains("0 bytes") && !splore_card.contains("Problem"), "Splore card must not show empty-file error: {splore_card}");
        ui.send("b");
        ui.wait_frame(|f| f.contains("Splore") && f.contains("Details"));
        ui.send("a");
        ui.wait(|d| d.card.tmp.join("run-game.started").exists());
    }

    /// New-player walk 2026-11-02: offline with a Wi-Fi chip, A on the empty Home opens the Wi-Fi page (one press, not twelve),
    /// and B comes back to the same Home with the pack waiting.
    #[test]
    fn an_empty_home_offline_sends_a_to_the_wifi_page_and_b_comes_back() {
        let mut ui = Driver::start("starter-wifi", true, |tmp, cmd| {
            for f in ["gb/Tobu Tobu Girl (World).gb", "segacd/Pocket CD Demo (USA).cue", "segacd/Pocket CD Demo (USA).bin"] {
                std::fs::remove_file(tmp.join(f)).unwrap();
            }
            let bin = tmp.join("offline-bin");
            std::fs::create_dir(&bin).unwrap();
            executable(&bin.join("ip"), "#!/bin/sh\nexit 0\n");
            cmd.env("PATH", format!("{}:{}", bin.display(), std::env::var("PATH").unwrap_or_default()));
        });
        let home = ui.sees("No games yet");
        assert!(home.contains("Connect to Wi-Fi") && !home.contains("Get the starter pack"), "{home}");
        ui.send("a");
        let mut page = String::new();
        ui.wait(|d| {
            page = d.frame();
            !page.contains("No games yet")
        });
        assert!(page.contains("Wi-Fi") && page.contains("Wi-Fi country"), "A opens the Wi-Fi page: {page}");
        ui.send("b");
        let back = ui.sees("No games yet");
        assert!(back.contains("Connect to Wi-Fi"), "B comes back to Home with the pack waiting: {back}");
    }

    /// A card with no games is not an empty screen: it says so, offers the starter pack, and says what is missing when
    /// the Pocket is offline.
    #[test]
    fn an_empty_card_offers_the_starter_pack_and_says_when_it_is_offline() {
        let mut ui = Driver::start("starter", true, |tmp, cmd| {
            for f in ["gb/Tobu Tobu Girl (World).gb", "segacd/Pocket CD Demo (USA).cue", "segacd/Pocket CD Demo (USA).bin"] {
                std::fs::remove_file(tmp.join(f)).unwrap();
            }
            // POCKETUI_MOCK mocks hardware, not wifi::ip_now. Keep this child's offline condition independent of
            // the build host's interfaces, helpers and inherited POCKETUI_WIFI_IFACE; no process-global env changes.
            let bin = tmp.join("offline-bin");
            std::fs::create_dir(&bin).unwrap();
            executable(&bin.join("ip"), "#!/bin/sh\nprintf '%s\\n' \"$*\" >> \"$0.calls\"\nexit 0\n");
            executable(&bin.join("nmcli"), "#!/bin/sh\nexit 1\n");
            executable(&bin.join("curl"), "#!/bin/sh\nprintf 'called\\n' >> \"$0.calls\"\nexit 7\n");
            cmd.env("PATH", format!("{}:{}", bin.display(), std::env::var("PATH").unwrap_or_default()));
        });
        let home = ui.sees("No games yet");
        // Offline with a Wi-Fi chip, the one button leads to Wi-Fi first; Add games sits right beside it on Home.
        assert!(home.contains("Connect to Wi-Fi") && !home.contains("Get the starter pack") && home.contains("Add games") && home.contains("phone or computer"), "{home}");
        // The pack's own page, from Settings → Games → Box art & downloads → Starter pack, still says when the Pocket is offline.

        // Hold the real starter-scan at its config read. The headless driver has completed startup and skips the
        // device startup jobs, so opening this FIFO belongs to that scan. This forces the slow-worker interleaving
        // which made waiting for the page's header lose the second A press on busy build machines.
        let config = ui.card.tmp.join("es_systems.cfg");
        let xml = std::fs::read(&config).unwrap();
        std::fs::remove_file(&config).unwrap();
        let fifo = std::ffi::CString::new(config.to_str().unwrap()).unwrap();
        assert_eq!(unsafe { libc::mkfifo(fifo.as_ptr(), 0o600) }, 0);
        ui.send("start\nr1\nr1\nr1\nr1\ndown\ndown\ndown\na\ndown\ndown\ndown\na");
        let loading = ui.sees("Looking at your games folder…");
        assert!(loading.contains("Starter pack"), "the header alone is visible before Confirm is accepted: {loading}");
        let mut fd = -1;
        ui.wait(|_| {
            fd = unsafe { libc::open(fifo.as_ptr(), libc::O_WRONLY | libc::O_NONBLOCK | libc::O_CLOEXEC) };
            fd >= 0
        });
        let mut scan = unsafe { std::fs::File::from_raw_fd(fd) };
        // The reader now owns the FIFO inode. Restore the path for future reads before releasing its current read.
        std::fs::remove_file(&config).unwrap();
        std::fs::write(&config, &xml).unwrap();
        scan.write_all(&xml).unwrap();
        drop(scan);

        let offered = pocket_ui::starter::games().iter().filter(|g| matches!(g.system.as_str(), "gb" | "segacd")).count();
        assert!(offered > 0);
        let ready = ui.sees(&format!("Get all {offered} games"));
        assert!(!ready.contains("Looking at your games folder"), "Confirm must follow the scan's result: {ready}");
        ui.send("a");
        ui.sees("This Pocket is offline");
        assert!(ui.card.tmp.join("offline-bin/ip.calls").is_file(), "the real network check used the child fixture");
        assert!(!ui.card.tmp.join("offline-bin/curl.calls").exists(), "offline refuses before trying a download");
    }

    /// A Driver on a card with no games, in this look.
    fn empty_card(name: &str, look: &str) -> Driver {
        let look = look.to_string();
        Driver::start(name, true, move |tmp, _| {
            for f in ["gb/Tobu Tobu Girl (World).gb", "segacd/Pocket CD Demo (USA).cue", "segacd/Pocket CD Demo (USA).bin"] {
                std::fs::remove_file(tmp.join(f)).unwrap();
            }
            std::fs::write(tmp.join("data/settings.json"), format!(r#"{{"onboarded":true,"seen_version":"9.9.9","motion":"off","art":"off","theme":"{look}"}}"#)).unwrap();
        })
    }

    /// Empty-card Home (new-player walk 2026-11-02): a second action, Add games (X), beside the starter pack. It opens
    /// the Add games page and B comes back to the hint; the first button and the way back are still there.
    #[test]
    fn an_empty_home_offers_add_games_as_a_second_action() {
        let mut ui = empty_card("empty-add", "shelf");
        let home = ui.sees("No games yet");
        // Offline (this test card has no network) the first button leads to Wi-Fi; the second one works either way.
        assert!((home.contains("Get the starter pack") || home.contains("Connect to Wi-Fi")) && home.contains("Add games") && home.contains("Look around"), "{home}");
        ui.send("x");
        let page = ui.sees("Add your games");
        assert!(!page.contains("No games yet"), "{page}");
        ui.send("b");
        let back = ui.sees("No games yet");
        assert!(back.contains("Add games") && back.contains("Look around"), "B comes back to the hint: {back}");
    }

    /// B steps past the hint: in every look the empty Home says so, nothing the pad can press crashes or opens a dead
    /// end, A brings the hint back, START still opens Settings and B leaves it again.
    #[test]
    fn looking_around_an_empty_home_works_in_every_look() {
        for look in ["shelf", "split", "cabinet"] {
            let mut ui = empty_card(&format!("empty-around-{look}"), look);
            ui.sees("Look around");
            ui.send("b");
            let around = ui.sees("Press A for the starter pack");
            assert!(around.contains("No games yet") && !around.contains("Look around"), "{look}: {around}");
            // Every button of the pad, twice; Home stays Home and says the same thing.
            ui.send("up\ndown\nleft\nright\nl1\nr1\nl2\nr2\nx\ny\nup\ndown");
            ui.send("select\nselect");
            let after = ui.sees("Press A for the starter pack");
            assert!(after.contains("No games yet"), "{look}: {after}");
            // Settings opens from here and B comes back to the same empty Home.
            ui.send("start");
            ui.wait(|d| !d.frame().contains("Press A for the starter pack"));
            ui.send("b");
            let home = ui.sees("Press A for the starter pack");
            assert!(home.contains("No games yet"), "{look}: {home}");
            // A brings the hint back, B puts it away again.
            ui.send("a");
            ui.sees("Look around");
            ui.send("b");
            ui.sees("Press A for the starter pack");
        }
    }

    /// Games arrive while the hint is away (or while it shows): the shelf is back, with them, and the hint is gone.
    #[test]
    fn games_appearing_end_the_empty_home() {
        let mut ui = empty_card("empty-games", "split");
        ui.sees("Look around");
        ui.send("b");
        ui.sees("Press A for the starter pack");
        // Copied over file sharing while the player looked around; the Add games page (from Settings) reads the card again.
        std::fs::create_dir_all(ui.card.tmp.join("gb")).unwrap();
        std::fs::write(ui.card.tmp.join("gb/Tobu Tobu Girl (World).gb"), vec![0u8; 32768]).unwrap();
        ui.send("start");
        ui.wait(|d| !d.frame().contains("Press A for the starter pack"));
        ui.send("b");
        ui.sees("Press A for the starter pack");
        ui.send("a");
        ui.sees("Look around");
        ui.send("x");
        ui.sees("Add your games");
        ui.send("b");
        let shelf = ui.sees("Game Boy");
        assert!(!shelf.contains("No games yet") && !shelf.contains("Look around"), "{shelf}");
    }

    /// Delete from the card: its own row on the card (21.11.: no player found it, as it
    /// sat under the description behind a "Hide or delete" sheet), the sheet with name and size, two A presses; the file
    /// is gone, the screen says so, and nothing is left of it: its place in Shelf space and its gamelist entry go too,
    /// its save stays.
    #[test]
    fn deleting_a_game_asks_twice_then_removes_the_file() {
        let mut ui = Driver::start("delete", true, |tmp, _| {
            let rom = tmp.join("gb/Tobu Tobu Girl (World).gb");
            std::fs::write(tmp.join("gb/Tobu Tobu Girl (World).srm"), b"save").unwrap();
            std::fs::write(tmp.join("gb/gamelist.xml"), "<gameList>\n  <game>\n    <path>./Tobu Tobu Girl (World).gb</path>\n    <name>Tobu Tobu Girl</name>\n  </game>\n</gameList>\n").unwrap();
            // Shelf space on, both games on the shelf (none in the crate, so Home looks as always).
            let cd = tmp.join("segacd/Pocket CD Demo (USA).cue");
            std::fs::write(tmp.join("data/shelf_space.json"), serde_json::json!({"limit": 3, "shelf": [rom.to_string_lossy(), cd.to_string_lossy()]}).to_string()).unwrap();
        });
        // With nothing played yet Home opens on the first console, not on the crate that Shelf space puts before it.
        ui.sees("Game Boy");
        ui.send(&"left\n".repeat(8));
        for _ in 0..8 {
            if ui.frame().contains("Game Boy") {
                break;
            }
            ui.send("right");
            std::thread::sleep(std::time::Duration::from_millis(150));
        }
        ui.sees("Game Boy");
        let rom = ui.card.tmp.join("gb/Tobu Tobu Girl (World).gb");
        ui.send("a\nx\nup\na");
        ui.sees("Delete from the card");
        ui.sees("Hide from the shelf");
        ui.send("up\nup\na");
        ui.sees("Delete Tobu Tobu Girl?");
        // The heading appears before the asynchronous file scan enables Delete: wait for its visible result.
        let sheet = ui.sees("Frees 1 KB: 1 file.");
        assert!(sheet.contains("Keep, 1 KB"), "saves kept unless asked: {sheet}");
        assert!(rom.exists(), "the sheet only asks: {sheet}");
        std::thread::sleep(pocket_ui::game_card::DELETE_A_GUARD + std::time::Duration::from_millis(50));
        ui.send("a");
        let again = ui.sees("Press A again to delete");
        assert!(rom.exists(), "one A is not enough: {again}");
        std::thread::sleep(pocket_ui::game_card::DELETE_A_GUARD + std::time::Duration::from_millis(50));
        ui.send("a");
        ui.sees("Deleted Tobu Tobu Girl");
        assert!(!rom.exists());
        assert!(ui.card.tmp.join("gb/Tobu Tobu Girl (World).srm").exists(), "the save stays");
        let gamelist = std::fs::read_to_string(ui.card.tmp.join("gb/gamelist.xml")).unwrap();
        assert_eq!(gamelist, "<gameList>\n</gameList>\n", "its gamelist entry is gone");
        let space = std::fs::read_to_string(ui.card.tmp.join("data/shelf_space.json")).unwrap_or_default();
        assert!(!space.contains("Tobu"), "its place on the shelf is free: {space}");
    }

    /// Two real ROM files and one cached checksum/DAT hit. B is deliberately absent from the DAT: resuming its
    /// hash must not create a new name-map change that accidentally repairs A's lost shelf refresh.
    fn named_cartridge_fixture(tmp: &Path, cmd: &mut Command) {
        let games = tmp.join("identified-games");
        std::fs::create_dir_all(&games).unwrap();
        // The card's own `gb` folder would be read as a second folder of the system (docs/OTHER-LAYOUTS.md); these journeys
        // are about exactly these two games.
        std::fs::remove_dir_all(tmp.join("gb")).unwrap();
        let known = games.join("Supar Mario Land 2.gb");
        std::fs::write(&known, b"recognized A").unwrap();
        std::fs::write(games.join("Unknown Homebrew.gb"), b"unknown B").unwrap();
        std::fs::write(tmp.join("es_systems.cfg"), format!(
            "<systemList><system><name>gb</name><fullname>Game Boy</fullname><path>{}</path><extension>.gb</extension><command>true</command></system></systemList>", games.display()
        )).unwrap();
        std::fs::write(tmp.join("data/settings.json"), r#"{"onboarded":true,"seen_version":"9.9.9","theme":"split","motion":"off","art":"off"}"#).unwrap();
        std::fs::write(tmp.join("data/curator.json"), r#"{"lens":false,"stickers":false,"history":false}"#).unwrap();
        let crc = pocket_ui::rom_id::checksums("gb", &known).unwrap().unwrap().crc;
        let dat = format!("game (\n name \"Super Mario Land 2 (USA)\"\n rom ( name \"a.gb\" size 12 crc {crc:08X} )\n)\n");
        let seeded = pocket_ui::rom_id::run_until(&tmp.join("data"), &[("gb".into(), known)], &|_| Some(dat.clone()), false, || false);
        assert_eq!(seeded.names.len(), 1);
        // Only this child's helpers are mocked. No external service or process-wide test environment is used.
        let bin = tmp.join("identify-bin");
        std::fs::create_dir(&bin).unwrap();
        executable(&bin.join("ip"), "#!/bin/sh\nexit 0\n");
        executable(&bin.join("nmcli"), "#!/bin/sh\nexit 1\n");
        executable(&bin.join("curl"), "#!/bin/sh\nexit 7\n");
        cmd.env("PATH", format!("{}:{}", bin.display(), std::env::var("PATH").unwrap_or_default()));
    }

    #[test]
    fn a_stopped_identification_updates_shelf_names_after_the_game() {
        let mut ui = Driver::start("identify-stop-resume", true, named_cartridge_fixture);
        ui.sees("Game Boy");
        ui.wait(|d| d.log().contains("curator: 2 games"));
        ui.send("a");
        ui.sees("Supar Mario Land 2");
        ui.send("a");
        ui.wait(|d| d.card.tmp.join("run-game.started").exists());
        ui.wait(|d| status_of(d).contains("\tgame=playing"));
        // The first game exit starts the real identify worker. Hold its cache read until another game starts.
        let cache = ui.card.tmp.join("data/identify/checksums.tsv");
        let bytes = std::fs::read(&cache).unwrap();
        std::fs::remove_file(&cache).unwrap();
        let fifo = std::ffi::CString::new(cache.to_str().unwrap()).unwrap();
        assert_eq!(unsafe { libc::mkfifo(fifo.as_ptr(), 0o600) }, 0);
        ui.send("home");
        ui.sees("Quit");
        ui.send("up\na");
        let mut fd = -1;
        ui.wait(|_| {
            fd = unsafe { libc::open(fifo.as_ptr(), libc::O_WRONLY | libc::O_NONBLOCK | libc::O_CLOEXEC) };
            fd >= 0
        });
        let mut held = unsafe { std::fs::File::from_raw_fd(fd) };
        ui.wait(|d| d.card.tmp.join("run-game.quit").exists());
        ui.sees("Supar Mario Land 2");
        std::fs::remove_file(ui.card.tmp.join("run-game.started")).unwrap();
        ui.send("a");
        ui.wait(|d| d.card.tmp.join("run-game.started").exists());
        ui.wait(|d| status_of(d).contains("\tgame=playing"));
        // Restore a normal pathname for later readers, then release only the old worker's open FIFO inode.
        std::fs::remove_file(&cache).unwrap();
        std::fs::write(&cache, &bytes).unwrap();
        held.write_all(&bytes).unwrap();
        drop(held);
        ui.wait(|d| d.log().contains("stopped for a game"));
        assert!(!ui.log().contains("identify: changed names kept for the shelf"), "the cancelled pass leaves the shelf alone");
        ui.send("home");
        ui.sees("Quit");
        ui.send("up\na");
        // Do not flood the headless event loop with frame requests while its timed Quit escalation runs.
        ui.wait(|d| d.log().lines().filter(|l| l.starts_with("game exited after ")).count() == 2);
        let seen = ui.sees("Super Mario Land 2");
        assert!(!seen.contains("Supar Mario Land 2") && seen.contains("Unknown Homebrew"), "actual library names after resumed identify and rescan: {seen}");
        assert!(ui.log().contains("library: read again (games recognised)"), "{}", ui.log());
    }

    fn focus_artwork(ui: &mut Driver) {
        ui.send("down\nright\na");
        ui.sees("Artwork & match");
        assert_eq!(focused_in(&nav_record(ui)).as_deref(), Some("Artwork & match"));
        ui.send("a");
        ui.sees("Look up artwork again");
    }

    #[test]
    fn game_options_patch_returns_to_the_same_game_and_saves_the_edition() {
        let mut ui = Driver::start("card-patch", true, |tmp, cmd| {
            cmd.env("POCKETUI_HOST_BIN", "/bin/true");
            std::fs::write(tmp.join("gb/Tobu Tobu Girl (World).ips"), b"PATCHEOF").unwrap();
        });
        ui.sees("Game Boy");
        ui.send("a\nx\nstart");
        ui.sees("ROM patch");
        ui.send("up\na");
        ui.sees("Original (unpatched)");
        ui.send("b");
        ui.sees("Game options · Game Boy");
        ui.send("a\nup\na");
        let rom = ui.card.tmp.join("gb/Tobu Tobu Girl (World).gb");
        let dir = ui.card.tmp.join("data");
        ui.wait(|_| pocket_ui::softpatch::selected_choice(&dir, &rom).as_deref() == Some("none"));
        ui.send("b\nstart");
        let page = ui.sees("Original (unpatched)");
        assert!(page.contains("ROM patch") && page.contains("Runs on"), "{page}");
    }

    #[test]
    fn refresh_artwork_is_a_card_action_on_both_platforms() {
        for android in [false, true] {
            let mut ui = Driver::start("card-artwork", true, |tmp, cmd| {
                cmd.env("POCKETUI_NAV_PROBE", tmp.join("nav.txt"));
                if android { cmd.env("POCKETUI_ANDROID_PROFILE", "1"); }
                std::fs::write(tmp.join("data/curator.json"), r#"{"lens":false}"#).unwrap();
            });
            ui.sees("Game Boy");
            ui.send("a");
            ui.sees("Tobu Tobu Girl");
            ui.send("x");
            ui.sees("3D Box");
            ui.send("y");
            let status = ui.sees("Status and rating");
            assert!(status.contains("My rating") && !status.contains("Wrong game?") && !status.contains("Look up artwork again"), "{status}");
            ui.send("b\na\ndown\ndown\na");
            ui.sees("Game options · Game Boy");
            ui.send("b");
            assert_eq!(focused_in(&nav_record(&mut ui)).as_deref(), Some("Game options"));
            ui.send("b");
            focus_artwork(&mut ui);
            ui.send("down\na");
            ui.sees("None of these");
            ui.send("b");
            assert_eq!(focused_in(&nav_record(&mut ui)).as_deref(), Some("Wrong game? Choose another"));
            if android {
                ui.send("down");
                assert_eq!(focused_in(&nav_record(&mut ui)).as_deref(), Some("Choose cover…"));
                ui.send("up");
            }
            ui.send("up\na");
            ui.sees("Connect to Wi-Fi first to look up pictures.");
        }
    }

    #[test]
    fn manual_cartridge_lookup_changes_and_removes_the_actual_shelf_title() {
        manual_cartridge_lookup("0");
    }

    #[test]
    fn manual_cartridge_lookup_with_slow_picture_helpers() {
        manual_cartridge_lookup("0.5");
    }

    fn manual_cartridge_lookup(curl_delay: &str) {
        let mut ui = Driver::start("identify-lookup", true, |tmp, cmd| {
            named_cartridge_fixture(tmp, cmd);
            // The saved setting is art_off, not art. Unwanted automatic covers
            // could own the scrape claim when A asked for the manual lookup.
            let settings = tmp.join("data/settings.json");
            let mut saved: serde_json::Value = serde_json::from_slice(&std::fs::read(&settings).unwrap()).unwrap();
            saved.as_object_mut().unwrap().remove("art");
            saved["art_off"] = true.into();
            std::fs::write(settings, serde_json::to_vec(&saved).unwrap()).unwrap();
            cmd.env("POCKETUI_NAV_PROBE", tmp.join("nav.txt"));
            // Emulate slow process scheduling on a loaded gate without networking.
            // Automatic picture downloads must stay off in this checksum-name journey.
            executable(&tmp.join("identify-bin/curl"), &format!("#!/bin/sh\nsleep {curl_delay}\nexit 7\n"));
            executable(&tmp.join("identify-bin/ip"), "#!/bin/sh\nprintf '2: wlan0 inet 203.0.113.42/24 scope global wlan0\\n'\n");
        });
        ui.sees("Game Boy");
        // Extras paints the actual cached IP state on every frame. Wait for online readiness before using a
        // network-dependent card action; curl is a child-local failing stub, so no request leaves the fixture.
        ui.send("start\nr1\nr1\nr1\nr1");
        ui.sees("Shelf space");
        for _ in 0..10 {
            if focused_in(&nav_record(&mut ui)).as_deref() == Some("Box art & downloads") { break; }
            ui.send("down");
        }
        assert_eq!(focused_in(&nav_record(&mut ui)).as_deref(), Some("Box art & downloads"));
        ui.send("a");
        let extras = ui.sees("Download");
        assert!(extras.contains("Box art & downloads") && extras.contains("Box art"), "online Box art & downloads is ready: {extras}");
        ui.send("b\nb");
        ui.sees("Game Boy");
        ui.send("a");
        ui.sees("Mario Land 2");
        ui.send("a");
        ui.wait(|d| d.card.tmp.join("run-game.started").exists());
        ui.send("home");
        ui.sees("Quit");
        ui.send("up\na");
        ui.wait(|d| d.log().contains("game exited after "));
        ui.sees("Super Mario Land 2");
        let rom = ui.card.tmp.join("identified-games/Supar Mario Land 2.gb");
        std::fs::write(&rom, b"recognized replacement").unwrap();
        let crc = pocket_ui::rom_id::checksums("gb", &rom).unwrap().unwrap().crc;
        let table = ui.card.tmp.join("data/identify/Nintendo - Game Boy.tsv");
        std::fs::write(&table, format!("{crc:08X}\tTetris (World)\n")).unwrap();
        let lookup = |ui: &mut Driver, prior_results: usize, expected: Option<&str>| {
            let applied_before = ui.log().matches("library: the list read again is on the shelf").count();
            ui.send("x");
            ui.sees("3D Box");
            focus_artwork(ui);
            ui.send("a");
            ui.wait(|d| d.log().lines().filter(|l| l.starts_with("look up again:") && l.contains(" -> ")).count() > prior_results);
            let path = ui.card.tmp.join("identified-games/Supar Mario Land 2.gb");
            let names = pocket_ui::rom_id::known(&ui.card.tmp.join("data"), &[("gb".into(), path.clone())]);
            assert_eq!(names.get(&path).map(String::as_str), expected, "the real lookup cache must contain the expected new mapping");
            // The worker logs its result before the UI handles LookedUp. That
            // event recreates the card: B before it races a later fresh card.
            ui.wait(|d| {
                d.frame();
                !std::fs::read_to_string(d.card.tmp.join("nav.txt")).unwrap().contains("@busy\tlookup\n")
            });
            ui.send("b");
            // A card holds a library swap off. Wait for that pending list to
            // reach the shelf before opening the next card.
            ui.wait(|d| d.log().matches("library: the list read again is on the shelf").count() > applied_before);
        };
        lookup(&mut ui, 0, Some("Tetris (World)"));
        let renamed = ui.sees("Tetris");
        assert!(!renamed.contains("Super Mario Land 2") && !renamed.contains("Supar Mario Land 2"), "manual lookup changes the library title: {renamed}");
        // The same path now has no DAT match. A removed mapping must undo its old checksum title too.
        std::fs::write(&rom, b"unknown replacement").unwrap();
        lookup(&mut ui, 1, None);
        let removed = ui.sees("Supar Mario Land 2");
        assert!(!removed.contains("Tetris") && removed.contains("Unknown Homebrew"), "removed lookup name restores the file-name fallback: {removed}");
    }

    #[test]
    fn a_card_opened_before_the_catalog_can_open_connections_when_its_built_event_arrives() {
        let mut ui = Driver::start("connections-before-catalog", true, |tmp, _| {
            let games = tmp.join("connection-games");
            std::fs::create_dir_all(&games).unwrap();
            // The card's own `gb` folder would be read as a second folder of the system (docs/OTHER-LAYOUTS.md); this journey
            // is about exactly these two games.
            std::fs::remove_dir_all(tmp.join("gb")).unwrap();
            for n in [2, 3] {
                std::fs::write(games.join(format!("Pocket Review Racer {n}.gb")), "x").unwrap();
            }
            std::fs::write(tmp.join("es_systems.cfg"), format!(
                "<systemList><system><name>gb</name><fullname>Game Boy</fullname><path>{}</path><extension>.gb</extension><command>true</command></system></systemList>", games.display()
            )).unwrap();
            std::fs::write(tmp.join("data/settings.json"), r#"{"onboarded":true,"seen_version":"9.9.9","theme":"split","motion":"off","art":"off"}"#).unwrap();
            std::fs::write(tmp.join("data/curator.json"), r#"{"lens":false,"stickers":false,"history":false}"#).unwrap();
            // The real catalog worker reads its checksum cache. A FIFO holds that read until the card is open;
            // releasing EOF lets the normal worker send its real Built event, with no synchronous snapshot build.
            let identify = tmp.join("data/identify");
            std::fs::create_dir_all(&identify).unwrap();
            assert!(Command::new("mkfifo").arg(identify.join("checksums.tsv")).status().unwrap().success());
        });
        let path = std::ffi::CString::new(ui.card.tmp.join("data/identify/checksums.tsv").to_str().unwrap()).unwrap();
        let mut fd = -1;
        ui.wait(|_| {
            fd = unsafe { libc::open(path.as_ptr(), libc::O_WRONLY | libc::O_NONBLOCK | libc::O_CLOEXEC) };
            fd >= 0
        });
        let catalog_read = unsafe { std::fs::File::from_raw_fd(fd) };
        ui.sees("Game Boy");
        ui.send("a\nx\ndown\na\na");
        let initial = ui.sees("No description yet");
        assert!(initial.contains("Pocket Review Racer 2"), "{initial}");
        ui.send("down");
        let initial = ui.frame();
        assert!(!initial.contains("Series") && !initial.contains("Open"), "no links before the worker finishes: {initial}");
        drop(catalog_read);
        ui.wait(|d| d.log().contains("curator: 2 games"));
        let updated = ui.sees("Series");
        assert!(updated.contains("Pocket Review Racer 2"), "still the same open card: {updated}");
        ui.send("down\na");
        let list = ui.sees("Pocket Review Racer series");
        assert!(list.contains("Pocket Review Racer 3"), "the updated link is usable without closing the card: {list}");
    }

    #[test]
    fn x_in_minimal_opens_the_info_page_and_b_returns() {
        let mut ui = Driver::start("info-page", true, |tmp, _| {
            std::fs::write(tmp.join("data/settings.json"), r#"{"onboarded":true,"seen_version":"9.9.9","motion":"off","art":"off","theme":"split"}"#).unwrap();
        });
        ui.sees("Game Boy");
        ui.send("a");
        ui.sees("Tobu Tobu Girl");
        ui.send("x\ndown\na\na");
        let page = ui.sees("None. Press Y");
        assert!(page.contains("Tobu Tobu Girl") && page.contains("Status") && page.contains("No description yet."), "{page}");
        // And why: a homebrew game has no article, which is not the same as having no Wi-Fi yet.
        assert!(page.contains("No Wikipedia article for this game"), "{page}");
        assert!(!page.contains("Turn over"), "the info page, not the box: {page}");
        ui.send("select");
        ui.sees("3D Box");
        // Info › Full details: the record, without the actions that live on the section pages.
        ui.send("a\ndown\na");
        let record = ui.sees("Your game");
        assert!(!record.contains("Artwork & match") && !record.contains("Hide from the shelf"), "{record}");
        ui.send("b");
        ui.sees("Full details");
        // R1 turns to Manual & media, where Artwork & match is, then to Cozy extras with Hide from the shelf.
        ui.send("r1");
        ui.sees("Artwork & match");
        ui.send("r1");
        ui.sees("Hide from the shelf");
        ui.send("b");
        ui.sees("3D Box");
        ui.send("b");
        let mut shelf = String::new();
        ui.wait(|d| {
            shelf = d.frame();
            shelf.contains("Tobu Tobu Girl") && !shelf.contains("3D Box")
        });
    }

    /// The Shelf look, a cartridge game: SELECT opens the unified rotatable 3D Box from Details,
    /// R1 turns it, Y opens the fullscreen readable back (and closes it again), B returns to Details, A starts the game.
    #[test]
    fn select_opens_a_cartridge_games_box_left_turns_it_b_closes_a_starts() {
        let mut ui = Driver::start("box-journey", true, |tmp, _| {
            std::fs::write(tmp.join("data/settings.json"), r#"{"onboarded":true,"seen_version":"9.9.9","motion":"off","theme":"shelf"}"#).unwrap();
        });
        ui.sees("Game Boy");
        ui.send("a");
        ui.sees("Tobu Tobu Girl");
        ui.send("x\nselect");
        let front = ui.sees("Full back");
        assert!(front.contains("Front") && front.contains("Spine") && front.contains("Back"), "{front}");
        ui.send("r1");
        ui.sees("Show front");
        ui.send("y");
        let back = ui.sees("No description yet.");
        assert!(back.contains("Game Boy") && back.contains("3D Box"), "the fullscreen back names its system and Y returns: {back}");
        ui.send("y");
        ui.wait(|d| !d.frame().contains("No description yet.") && d.frame().contains("Full back"));
        ui.send("b");
        ui.sees("3D Box");
        ui.send("b");
        ui.wait(|d| {
            let f = d.frame();
            f.contains("Tobu Tobu Girl") && !f.contains("Game options")
        });
        ui.send("a");
        ui.wait(|d| matches!(std::fs::read_to_string(d.card.tmp.join("run-game.started")).as_deref(), Ok("started\n")));
    }

    /// Old settings must never change where X lands, even after inspecting a box.
    #[test]
    fn game_details_always_precede_the_box() {
        let place = |d: &Driver| status_of(d).split('\t').find_map(|f| f.strip_prefix("place=").map(str::to_string)).unwrap_or_default();
        for (look, details_page) in [("shelf", false), ("split", false), ("shelf", true)] {
            let mut ui = Driver::start(&format!("card-b-{look}-{details_page}"), true, |tmp, _| {
                std::fs::write(
                    tmp.join("data/settings.json"),
                    format!(r#"{{"onboarded":true,"seen_version":"9.9.9","motion":"off","art":"off","theme":"{look}","details_page":{details_page}}}"#),
                )
                .unwrap();
            });
            ui.sees("Game Boy");
            ui.send("a");
            ui.sees("Tobu Tobu Girl");
            ui.send("x");
            for _ in 0..2 {
                let page = ui.sees("3D Box");
                assert!(page.contains("Saves") && page.contains("Play & options"), "{look}: {page}");
                ui.send("select");
                ui.wait(|d| place(d) == "box" && d.frame().contains("Full back"));
                ui.send("b");
                ui.wait(|d| place(d) == "card" && d.frame().contains("3D Box"));
                ui.send("b");
                ui.wait(|d| !matches!(place(d).as_str(), "box" | "card") && !d.frame().contains("3D Box"));
                ui.send("x");
            }
            ui.sees("3D Box");
        }
    }

    /// Bluetooth page with a speaker/headphone-class device (the mock's JBL Flip 5): search, pair, trust, connect,
    /// and the page says it is connected.
    #[test]
    fn bluetooth_page_connects_an_audio_device() {
        let mut ui = Driver::new("bluetooth", true);
        ui.sees("Game Boy");
        ui.send("start\nl1\ndown\na");
        ui.sees("Search for devices");
        ui.send("down\na");
        ui.sees("JBL Flip 5");
        ui.send(&"down\n".repeat(5));
        ui.send("a");
        let text = ui.sees("JBL Flip 5 is connected");
        assert!(!text.contains("Couldn't") && !text.contains("Failed"), "{text}");
        ui.wait(|d| d.log().contains("bluetooth audio: connected headphones now play SBC"));
        // Right below it: Low latency, on out of the box. Off brings back the speaker's own codec (AAC in the mock), is
        // kept for that speaker, and On goes back to the quick one.
        ui.send("down");
        let text = ui.sees("Low latency");
        assert!(text.contains("On"), "{text}");
        ui.send("a");
        ui.sees("JBL Flip 5 now uses AAC.");
        // The speaker's address is the one device switched off; On again empties the list.
        let kept = ui.card.tmp.join("data/bluetooth-audio.json");
        let off = |path: &Path| -> Option<usize> {
            let v: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(path).ok()?).ok()?;
            v["low_latency_off"].as_array().map(Vec::len)
        };
        ui.wait(|_| off(&kept) == Some(1));
        ui.send("a");
        ui.sees("JBL Flip 5 now uses SBC.");
        ui.wait(|_| off(&kept) == Some(0));
    }

    /// RG556 29.11.2026: the D-pad stopped (InputPlumber behind a hung PMIC) while the power key, straight from gpio-keys,
    /// still came; the open power menu could not reach Restart and the device had to be cut off. Only the power key here:
    /// held opens the menu, a short press moves to Restart, held again and let go restarts. Nothing sleeps on the way.
    #[test]
    fn the_power_key_alone_restarts_from_the_power_menu() {
        let mut ui = Driver::start("power-key-only", true, |tmp, cmd| {
            cmd.env("POCKETUI_POWER_KEY", "1")
                .env("POCKETUI_BACKLIGHT", tmp.join("no-backlight"))
                .env("POCKETUI_REBOOT_CMD", format!(": >> '{0}'; sleep 0.2; echo reboot >> '{0}'", tmp.join("power.log").display()));
        });
        ui.sees("Quick settings");
        ui.send("powerdown");
        ui.wait(|d| d.log().contains("sleep: power key held, power menu"));
        ui.sees("Power off");
        ui.send("powerup");
        ui.wait(|d| d.log().contains("LongEnd"));
        // Short press: the next entry (Restart), no sleep.
        ui.send("power");
        ui.wait(|d| d.log().contains("power key in the power menu: Next"));
        ui.sees("Power off");
        // Held: the selected line says what letting go does; let go: Restart runs.
        ui.send("powerdown");
        ui.wait(|d| d.log().contains("power key in the power menu: Held"));
        ui.sees("Let go to confirm");
        assert!(!ui.card.tmp.join("power.log").exists(), "holding alone runs nothing");
        ui.send("powerup");
        assert_eq!(ui.written("power.log"), "reboot\n");
        let log = ui.log();
        assert!(!log.contains("sleep: power key\n") && !log.contains("sleep: suspending"), "nothing slept on the way: {log}");
    }

    #[test]
    fn power_menu_powers_off_once_and_disarms_the_alarm_once() {
        let mut ui = Driver::new("power", true);
        // Start-up clears a stale alarm on its own thread (`Sleep::spawn_rtc_check`; the driver seeded "+3600"). Arm ours
        // only after that check has logged, or a late check clears our alarm as stale and the power off reads `before=none`.
        let log_path = ui.card.tmp.join("data/logs/shutdown.log");
        ui.wait(|_| std::fs::read_to_string(&log_path).is_ok_and(|text| text.contains("start: RTC alarm disarm verified")));
        let start_log = std::fs::read_to_string(&log_path).unwrap();
        assert!(start_log.contains("before=+3600"), "the start-up check clears the stale alarm the card was left with: {start_log}");
        // Verified disarm reads the alarm back: model sysfs with a regular file, not a write-only FIFO.
        let alarm = ui.card.tmp.join("wakealarm");
        std::fs::write(&alarm, "1793051031").unwrap();
        ui.send("powermenu");
        ui.sees("Power off");
        ui.send("down\ndown\na\na");
        let power = ui.written("power.log");
        ui.sees("Switching off");
        assert_eq!(power, "poweroff\n");
        assert_eq!(std::fs::read_to_string(alarm).unwrap(), "0");
        let log = ui.card.tmp.join("data/logs/shutdown.log");
        ui.wait(|_| std::fs::read_to_string(&log).is_ok_and(|text| text.contains("ended: exit 0")));
        let log = std::fs::read_to_string(log).unwrap();
        assert_eq!(log.matches("PowerOff: RTC alarm disarm verified").count(), 1, "{log}");
        assert!(log.contains("before=1793051031 write=ok after=none"), "{log}");
        assert!(log.contains("tries=1"), "one verified clear, without retries: {log}");
        let disarm = log.find("PowerOff: RTC alarm disarm verified").unwrap();
        let command = log.find("PowerOff: running").unwrap();
        assert!(disarm < command, "verified before issuing poweroff: {log}");
    }


    /// A small PNG (a picture of 200 x 280 pixels, no game's art).
    fn picture(path: &Path) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let mut enc = png::Encoder::new(std::fs::File::create(path).unwrap(), 200, 280);
        enc.set_color(png::ColorType::Rgb);
        enc.set_depth(png::BitDepth::Eight);
        let px: Vec<u8> = (0..200 * 280).flat_map(|i| [(i % 200) as u8, (i / 200 % 256) as u8, 90]).collect();
        enc.write_header().unwrap().write_image_data(&px).unwrap();
    }


    /// The status file's fields (`<dir>/ui.status` under the test driver).
    fn status_of(d: &Driver) -> String {
        std::fs::read_to_string(d.card.tmp.join("ui.status")).unwrap_or_default()
    }

    /// Pocket Media in a test build: a card with (`games`) or without games, with or without a film.
    fn media_card(name: &str, theme: &str, games: bool, on: bool, film: bool) -> Driver {
        let theme = theme.to_string();
        Driver::start(name, true, move |tmp, cmd| {
            if !games {
                for id in ["gb", "segacd"] {
                    std::fs::remove_dir_all(tmp.join(id)).unwrap();
                    std::fs::create_dir(tmp.join(id)).unwrap();
                }
            }
            if film {
                std::fs::create_dir(tmp.join("Videos")).unwrap();
                std::fs::write(tmp.join("Videos/Paper Boats.mkv"), "not a real film").unwrap();
            }
            let settings = serde_json::json!({
                "onboarded": true, "seen_version": "9.9.9", "motion": "off", "art": "off", "theme": theme, "pocket_media": {"on": on},
            });
            std::fs::write(tmp.join("data/settings.json"), settings.to_string()).unwrap();
            cmd.env("POCKETUI_POCKET_MEDIA_TEST", "library");
        })
    }

    /// The words of a frame without the clock.
    fn words(d: &mut Driver) -> String {
        d.frame().lines().filter(|l| !(l.len() <= 5 && l.contains(':'))).collect::<Vec<_>>().join("\n")
    }

    /// Presses `key` until Pocket Media is the one selected.
    fn to_media(d: &mut Driver, key: &str, cabinet: bool) {
        let mut passed = Vec::new();
        for _ in 0..8 {
            let seen = words(d);
            passed.push(format!("{}: {}", place_of(d), seen.lines().take(12).collect::<Vec<_>>().join(" | ")));
            // The Cabinet shows no line under a name; there only this case is opened, a game is played.
            let here = cabinet && seen.contains("Pocket Media") && seen.lines().any(|l| l == "Open");
            if here || seen.contains("Your own films and music") {
                return;
            }
            // In the Cabinet it stands on Continue's shelf, beside Just Play.
            d.send(if cabinet && place_of(d) == "shelf:Home" { "right" } else { key });
        }
        panic!("no Pocket Media on Home, passed:\n{}", passed.join("\n"));
    }

    /// From every look's Home, and from the starter screen of a card without games, A opens Pocket Media and B (or HOME)
    /// goes back to exactly the place it was opened from. The folder is looked at when the page opens, not at the start.
    #[test]
    fn pocket_media_opens_from_every_home_and_b_goes_back_to_the_same_place() {
        for (theme, key) in [("shelf", "up"), ("split", "up"), ("cabinet", "up"), ("big", "left")] {
            let mut d = media_card(&format!("media-{theme}"), theme, true, true, theme != "split");
            d.wait_frame(|f| f.contains("Game Boy") || f.contains("Tobu"));
            to_media(&mut d, key, theme == "cabinet");
            let (home, place) = (words(&mut d), place_of(&d));
            assert!(place.starts_with("shelf:"), "{theme}: {place}");
            assert_eq!(d.card.tmp.join("Videos").exists(), theme != "split", "{theme}: nothing is made before the page opens");
            d.send("a");
            let page = d.sees(if theme == "split" { "No videos yet" } else { "Paper Boats" });
            assert!(page.contains("Videos") && page.contains("Music"), "{theme}: {page}");
            assert!(d.card.tmp.join("Videos").exists() && d.card.tmp.join("Music").exists(), "{theme}: the folders are there to put films in");
            for leave in ["b", "home"] {
                d.send(leave);
                d.wait(|d| place_of(d) == place);
                assert_eq!(words(&mut d), home, "{theme}: {leave}");
                d.send("a");
                d.sees("Music");
                d.wait(|d| place_of(d) != place);
            }
            // Deep in the page B goes one step, never past it.
            if theme != "split" {
                d.sees("Paper Boats");
                d.send("x");
                d.sees("Look at the card again");
                d.send("b");
                d.sees("Paper Boats");
            }
        }
    }

    #[test]
    fn a_card_with_only_films_opens_them_from_the_starter_screen() {
        let mut d = media_card("media-starter", "shelf", false, true, true);
        let first = d.sees("No games yet");
        assert!(first.contains("Pocket Media") && first.contains("Add games"), "{first}");
        d.send("right\nright\nright");
        let home = words(&mut d);
        d.send("a");
        d.sees("Paper Boats");
        d.send("b");
        d.sees("No games yet");
        assert_eq!(words(&mut d), home, "back on the same button");
        d.send("a");
        d.sees("Paper Boats");
    }

    /// Switched off, or in Kids Mode, Home and the starter screen are what they are without it, with films on the card or not.
    #[test]
    fn without_pocket_media_and_in_kids_mode_nothing_of_it_shows() {
        for games in [true, false] {
            let mut d = media_card(&format!("media-off-{games}"), "split", games, false, true);
            d.sees(if games { "Game Boy" } else { "No games yet" });
            for _ in 0..5 {
                assert!(!words(&mut d).contains("Pocket Media"), "{}", words(&mut d));
                d.send("down");
            }
            std::fs::write(d.card.tmp.join("data/kids.json"), r#"{"on":true}"#).unwrap();
            let was = std::fs::read(d.card.tmp.join("data/settings.json")).unwrap();
            let mut settings: serde_json::Value = serde_json::from_slice(&was).unwrap();
            settings["pocket_media"] = serde_json::json!({"on": true});
            std::fs::write(d.card.tmp.join("data/settings.json"), settings.to_string()).unwrap();
            d.restart(|_, cmd| {
                cmd.env("POCKETUI_POCKET_MEDIA_TEST", "library");
            });
            for key in ["down", "right", "right", "right", "left", "up"] {
                assert!(!words(&mut d).contains("Pocket Media"), "Kids Mode: {}", words(&mut d));
                d.send(key);
            }
        }
    }

    /// Where an add-on can be had, System has its page: it says what is there without being asked to go online. The clock's page
    /// is under Advanced, and B leads back to exactly the row on both.
    #[test]
    fn add_ons_opens_from_system_and_time_from_advanced() {
        let mut d = Driver::start("add-ons", true, |tmp, cmd| {
            let settings = serde_json::json!({ "onboarded": true, "seen_version": "9.9.9", "motion": "off", "art": "off", "theme": "shelf" });
            std::fs::write(tmp.join("data/settings.json"), settings.to_string()).unwrap();
            cmd.env("POCKETUI_NAV_PROBE", tmp.join("nav.txt")).env("POCKETUI_POCKET_MEDIA_TEST", "1").env("POCKETUI_CARD_PLACES", tmp.join("nothing-here"));
        });
        let to = |d: &mut Driver, row: &str| {
            let mut passed = Vec::new();
            for _ in 0..80 {
                let on = Record::of(&nav_record(d)).selected().first().cloned().unwrap_or_default();
                if on == row {
                    return;
                }
                let round = passed.iter().filter(|p| **p == on).count() > 0;
                passed.push(on);
                d.send(if round { passed.clear(); "r1" } else { "down" });
            }
            panic!("no row {row}");
        };
        d.sees("Game Boy");
        d.send("start");
        d.wait(|d| place_of(d).contains("List"));
        to(&mut d, "Add-ons");
        d.send("a");
        let page = d.sees("Install");
        assert!(page.contains("Pocket Media") && page.contains("Downloads it over Wi-Fi"), "{page}");
        assert!(!d.card.tmp.join("data/addons").exists(), "looking makes nothing");
        d.send("b");
        d.wait(|d| place_of(d).contains("List"));
        assert_eq!(Record::of(&nav_record(&mut d)).selected().first().map(String::as_str), Some("Add-ons"));
        to(&mut d, "Advanced");
        d.send("a");
        d.sees("Time zone, date and network time.");
        assert_eq!(Record::of(&nav_record(&mut d)).selected().first().map(String::as_str), Some("Time"));
        d.send("a");
        d.sees("Network time");
        d.send("b");
        d.sees("Time zone, date and network time.");
        d.send("b");
        d.wait(|d| place_of(d).contains("List"));
        assert_eq!(Record::of(&nav_record(&mut d)).selected().first().map(String::as_str), Some("Advanced"));
    }

    /// Without the test switch, System has the Add-ons page on BaseOS and on no other system.
    #[cfg(feature = "brick")]
    #[test]
    fn add_ons_is_there_on_baseos_only() {
        for host in ["baseos", "paperplane", "darkos", "brick-card", "linux"] {
            let mut d = Driver::start(&format!("add-ons-{host}"), true, |tmp, cmd| {
                let settings = serde_json::json!({ "onboarded": true, "seen_version": "9.9.9", "motion": "off", "art": "off", "theme": "shelf" });
                std::fs::write(tmp.join("data/settings.json"), settings.to_string()).unwrap();
                on_host(cmd, host);
                cmd.env_remove("POCKETUI_POCKET_MEDIA_TEST").env("POCKETUI_NAV_PROBE", tmp.join("nav.txt")).env("POCKETUI_CARD_PLACES", tmp.join("nothing-here"));
            });
            d.sees("Game Boy");
            d.send("start");
            d.wait(|d| place_of(d).contains("List"));
            // Down through one category after the other, until the whole of System has been seen (Language is on every system).
            let mut rows: Vec<String> = Vec::new();
            for _ in 0..120 {
                let on = Record::of(&nav_record(&mut d)).selected().first().cloned().unwrap_or_default();
                if !rows.contains(&on) {
                    rows.push(on);
                    d.send("down");
                } else if rows.iter().any(|r| r == "Language") {
                    break;
                } else {
                    rows.clear();
                    d.send("r1");
                }
            }
            assert!(rows.iter().any(|r| r == "Language") && rows.iter().any(|r| r == "Advanced"), "{host}: not all of System: {rows:?}");
            assert_eq!(rows.iter().any(|r| r == "Add-ons"), host == "baseos", "{host}: {rows:?}");
            if host == "baseos" {
                for _ in 0..rows.len() {
                    if Record::of(&nav_record(&mut d)).selected().first().is_some_and(|r| r == "Add-ons") {
                        break;
                    }
                    d.send("down");
                }
                d.send("a");
                let page = d.sees("Install");
                assert!(page.contains("Pocket Media") && page.contains("Downloads it over Wi-Fi"), "{page}");
            }
        }
    }

    /// Pocket Media is a page of its own: Settings has no row for it in any category.
    #[test]
    fn settings_has_no_row_for_pocket_media() {
        let mut d = media_card("media-settings", "shelf", true, true, true);
        d.sees("Game Boy");
        d.send("start");
        d.wait(|d| place_of(d).contains("List"));
        let mut seen = std::collections::BTreeSet::new();
        for _ in 0..12 {
            let place = place_of(&d);
            if !seen.insert(place.clone()) {
                break;
            }
            for _ in 0..12 {
                assert!(!words(&mut d).contains("Pocket Media"), "{place}: {}", words(&mut d));
                d.send("down");
            }
            d.send("r1");
            d.wait(|d| place_of(d) != place);
        }
        assert!(seen.len() >= 5, "{seen:?}");
    }

    /// A card with two recent games over its two systems (four shelf rows), a controller of its own for presses held
    /// across pages (`tbtn 21 …`), and the navigation record.
    fn release_card(name: &str) -> Driver {
        let mut d = Driver::start(name, true, |tmp, cmd| {
            let recents = serde_json::json!([
                {"system": "gb", "name": "Tobu Tobu Girl", "path": tmp.join("gb/Tobu Tobu Girl (World).gb"), "last_played": 1794100000u64, "play_secs": 60},
                {"system": "segacd", "name": "Pocket CD Demo", "path": tmp.join("segacd/Pocket CD Demo (USA).cue"), "last_played": 1794000000u64, "play_secs": 60},
            ]);
            std::fs::write(tmp.join("data/recents.json"), recents.to_string()).unwrap();
            // The controls card of a console's first start would take the first key of a game start.
            std::fs::write(tmp.join("data/controls-card-seen"), "gb\nsegacd\n").unwrap();
            // A list of rows with the focus mark (`kit::shelf_row`), which the navigation record reads.
            std::fs::write(tmp.join("data/settings.json"), r#"{"onboarded":true,"seen_version":"9.9.9","motion":"off","art":"off","theme":"split"}"#).unwrap();
            cmd.env("POCKETUI_NAV_PROBE", tmp.join("nav.txt"));
        });
        d.sees("Game Boy");
        d.send("tconnect 21 builtin Pocket");
        d.wait(|d| status_of(d).contains("\tplace=shelf:Home\tcover=none\t"));
        d
    }

    /// One rule for releases (2026-11-09, audit #4): a release, and the repeat of a held direction, count on the page
    /// that saw the press. A direction held on the shelf repeated on behind a page that opened without a key (the power
    /// menu from a long press elsewhere, the dialog SELECT + START opens): the shelf moved under it. Missed: review ended the
    /// repeat on the next key, and no key came.
    #[test]
    fn a_held_direction_never_moves_the_shelf_behind_a_page_that_opened_over_it() {
        let mut d = release_card("release-repeat");
        let first = focused_in(&nav_record(&mut d));
        d.send("tbtn 21 down down");
        let mut after_step = None;
        d.wait(|d| {
            after_step = focused_in(&nav_record(d));
            after_step.is_some() && after_step != first
        });
        d.send("powermenu");
        d.wait(|d| status_of(d).contains("cover=power"));
        // Well past the repeat's delay and several of its steps.
        std::thread::sleep(Duration::from_millis(1500));
        d.send("tbtn 21 down up\nb");
        d.wait(|d| status_of(d).contains("\tplace=shelf:Home\tcover=none\t"));
        assert_eq!(focused_in(&nav_record(&mut d)), after_step, "the shelf stayed where the press left it");
    }

    /// START and SELECT open Settings and Recent games on their release, alone on the shelf. Pressed on the shelf and let go
    /// after the power menu came over it, their release opened Settings (or Recent games) behind the menu.
    #[test]
    fn a_tap_let_go_on_another_page_opens_nothing() {
        for (key, opens) in [("start", "settings:"), ("select", "recent games")] {
            let mut d = release_card(&format!("release-tap-{key}"));
            d.send(&format!("tbtn 21 {key} down"));
            std::thread::sleep(Duration::from_millis(150));
            d.send("powermenu");
            d.wait(|d| status_of(d).contains("cover=power"));
            d.send(&format!("tbtn 21 {key} up"));
            std::thread::sleep(Duration::from_millis(400));
            d.send("b");
            d.wait(|d| !status_of(d).contains("cover=power"));
            std::thread::sleep(Duration::from_millis(300));
            let status = status_of(&d);
            assert!(status.contains("\tplace=shelf:Home\tcover=none\t") && !status.contains(opens), "{key}'s release behind the power menu: {status}");
        }
    }

    /// A press that changes the page by itself (another key opening one) still ends the repeat, and B comes back
    /// to the same row.
    #[test]
    fn a_held_direction_ends_when_another_key_opens_a_page() {
        let mut d = release_card("release-repeat-key");
        d.send("tbtn 21 down down");
        let mut after_step = None;
        d.wait(|d| {
            after_step = focused_in(&nav_record(d));
            after_step.as_deref().is_some_and(|f| !f.starts_with("Tobu"))
        });
        d.send("start");
        d.wait(|d| status_of(d).contains("\tplace=settings:List Look\t"));
        std::thread::sleep(Duration::from_millis(1500));
        d.send("tbtn 21 down up\nb");
        d.wait(|d| status_of(d).contains("\tplace=shelf:Home\tcover=none\t"));
        assert_eq!(focused_in(&nav_record(&mut d)), after_step);
    }

    /// Holding Up or Down on the 2D Cabinet flips smoothly across console shelves (not just Left/Right
    /// within one shelf), stops immediately on release, and never leaks into Search at the top shelf.
    #[test]
    fn cabinet_up_and_down_hold_flips_across_shelves_and_stops_cleanly() {
        let mut d = Driver::start("hold-repeat-cabinet", true, |tmp, _| {
            let mut cfg = String::from("<systemList>\n");
            for (id, name, ext, rom) in [
                ("gb", "Game Boy", ".gb", "Alpha.gb"),
                ("gba", "Game Boy Advance", ".gba", "Beta.gba"),
                ("nes", "NES", ".nes", "Gamma.nes"),
                ("snes", "Super Nintendo", ".sfc", "Delta.sfc"),
                ("segacd", "Sega CD", ".cue", "Epsilon.cue"),
            ] {
                let folder = tmp.join(id);
                std::fs::create_dir_all(&folder).unwrap();
                std::fs::write(folder.join(rom), "x").unwrap();
                cfg += &format!(
                    "  <system><name>{id}</name><fullname>{name}</fullname><path>{}</path><extension>{ext}</extension><command>true</command></system>\n",
                    folder.display()
                );
            }
            cfg += "</systemList>\n";
            std::fs::write(tmp.join("es_systems.cfg"), cfg).unwrap();
            std::fs::write(
                tmp.join("data/settings.json"),
                r#"{"onboarded":true,"seen_version":"9.9.9","motion":"off","art":"off","theme":"cabinet"}"#,
            )
            .unwrap();
        });
        let place_of = |d: &Driver| {
            status_of(d)
                .split('\t')
                .find_map(|f| f.strip_prefix("place=").map(str::to_string))
                .unwrap_or_default()
        };
        d.sees("Alpha");
        d.send("tconnect 21 builtin Pocket");
        d.wait(|d| place_of(d).starts_with("shelf:"));
        let top_shelf = place_of(&d);

        // Hold Down once: must advance across at least 3 shelves without additional presses.
        let mut seen = vec![top_shelf.clone()];
        d.send("tbtn 21 down down");
        d.wait(|d| {
            let p = place_of(d);
            if p.starts_with("shelf:") && !seen.contains(&p) {
                seen.push(p);
            }
            seen.len() >= 4
        });
        d.send("tbtn 21 down up");
        let _ = d.frame();
        let landed = place_of(&d);
        std::thread::sleep(Duration::from_millis(450));
        assert_eq!(place_of(&d), landed, "releasing Down must stop shelf repeat immediately");
        assert_ne!(landed, top_shelf, "holding Down must leave the top shelf");

        // Hold Up once: must climb back across multiple shelves and stay on the shelf (never leaking into Search).
        let mut seen_up = vec![landed.clone()];
        d.send("tbtn 21 up down");
        d.wait(|d| {
            let p = place_of(d);
            if p.starts_with("shelf:") && !seen_up.contains(&p) {
                seen_up.push(p);
            }
            seen_up.len() >= 3 && (place_of(d) == top_shelf || place_of(d) == "shelf:Home")
        });
        std::thread::sleep(Duration::from_millis(450));
        d.send("tbtn 21 up up");
        let _ = d.frame();
        let top_after = place_of(&d);
        assert!(top_after.starts_with("shelf:"), "holding Up at the top shelf must not leak into Search: {top_after}");
        std::thread::sleep(Duration::from_millis(350));
        assert_eq!(place_of(&d), top_after, "releasing Up must stop shelf repeat immediately");
    }

    /// After the first game a new player's Cabinet goes from Continue down to the consoles: Curator's shelf, which only
    /// holds Play history and Mystery Box while the Lens stands by itself on Home, comes after the last of them.
    #[test]
    fn the_cabinet_goes_from_the_game_played_to_the_consoles_and_ends_with_curator() {
        use pocket_ui::play_log;
        let mut d = Driver::start("cabinet-consoles-first", true, |tmp, cmd| {
            let path = tmp.join("gb/Tobu Tobu Girl (World).gb").to_string_lossy().into_owned();
            let recents = serde_json::json!([{"system": "gb", "name": "Tobu Tobu Girl", "path": path, "last_played": 1794100000u64, "play_secs": 600}]);
            std::fs::write(tmp.join("data/recents.json"), recents.to_string()).unwrap();
            let game = play_log::Game { path, name: "Tobu Tobu Girl".into(), system: "gb".into() };
            let session = play_log::Session { start: 1_794_100_000, secs: 600, ended: true, emulator: "pocket-core".into(), ..Default::default() };
            std::fs::write(tmp.join("data").join(play_log::FILE), play_log::encode(&play_log::build(vec![game], vec![session], Vec::new(), Vec::new()))).unwrap();
            // As the first start leaves it: the Lens by itself, no smart shelf yet.
            std::fs::write(tmp.join("data/curator.json"), r#"{"lens":true,"lens_row":true,"just_play":true,"history":true}"#).unwrap();
            std::fs::write(tmp.join("data/settings.json"), r#"{"onboarded":true,"seen_version":"9.9.9","motion":"off","art":"off","theme":"cabinet"}"#).unwrap();
            cmd.env_remove("POCKETUI_NO_HISTORY").env("POCKETUI_MOCK_NOW", "1794139200").env("TZ", "UTC");
        });
        d.sees("Continue");
        // The log is read moments after the first frame, and its shelf stands from then on: three with two consoles.
        d.wait_frame(|t| t.lines().any(|l| l.trim().ends_with("/ 4")));
        let mut shelves: Vec<String> = Vec::new();
        for _ in 0..3 {
            d.send("down");
            let frame = d.frame();
            // The top line: the clock, then the shelf's name.
            shelves.push(frame.lines().nth(1).unwrap_or_default().trim().to_string());
        }
        assert_eq!(shelves, ["Game Boy", "Mega-CD", "Curator"], "{}", d.frame());
    }

    /// Holding Down scrolls continuously through Settings lists and long Settings subpages, stops on
    /// release, never scrolls behind a cover opened over Settings, and never carries over after closing Settings.
    #[test]
    fn settings_hold_scrolls_lists_and_subpages_and_stops_on_release_or_cover() {
        let mut d = release_card("hold-repeat-settings");
        d.send("start");
        d.wait(|d| status_of(d).contains("\tplace=settings:List Look\t"));

        // Hold Down in Settings > Look: must advance across at least 4 distinct rows.
        let mut seen_look: Vec<String> = focused_in(&nav_record(&mut d)).into_iter().collect();
        d.send("tbtn 21 down down");
        d.wait(|d| {
            if let Some(row) = focused_in(&nav_record(d)) {
                if !seen_look.contains(&row) {
                    seen_look.push(row);
                }
            }
            seen_look.len() >= 4
        });
        d.send("tbtn 21 down up");
        let landed = focused_in(&nav_record(&mut d));
        std::thread::sleep(Duration::from_millis(400));
        assert_eq!(focused_in(&nav_record(&mut d)), landed, "releasing Down must stop Settings list repeat");

        // Open Controls > Controller setup (long Settings subpage) and verify hold-repeat scrolls it too.
        d.send("r1\nr1");
        d.wait(|d| status_of(d).contains("\tplace=settings:List Controls\t"));
        d.send("down\na");
        d.wait(|d| status_of(d).contains("\tplace=settings:Controllers\t"));
        let mut seen_sub: Vec<String> = focused_in(&nav_record(&mut d)).into_iter().collect();
        d.send("tbtn 21 down down");
        d.wait(|d| {
            if let Some(row) = focused_in(&nav_record(d)) {
                if !seen_sub.contains(&row) {
                    seen_sub.push(row);
                }
            }
            seen_sub.len() >= 4
        });
        d.send("tbtn 21 down up");
        let sub_landed = focused_in(&nav_record(&mut d));
        std::thread::sleep(Duration::from_millis(400));
        assert_eq!(focused_in(&nav_record(&mut d)), sub_landed, "releasing Down must stop subpage repeat");

        // Return to Settings > Controls list; holding Down while powermenu opens must stop repeat immediately.
        d.send("b");
        d.wait(|d| status_of(d).contains("\tplace=settings:List Controls\t"));
        let before_hold = focused_in(&nav_record(&mut d));
        d.send("tbtn 21 down down");
        let mut after_step = None;
        d.wait(|d| {
            after_step = focused_in(&nav_record(d));
            after_step.is_some() && after_step != before_hold
        });
        d.send("powermenu");
        d.wait(|d| status_of(d).contains("cover=power"));
        std::thread::sleep(Duration::from_millis(1200));
        d.send("tbtn 21 down up\nb");
        d.wait(|d| status_of(d).contains("\tplace=settings:List Controls\tcover=none\t"));
        assert_eq!(focused_in(&nav_record(&mut d)), after_step, "Settings must not scroll behind the power menu");

        // Closing Settings with B while holding Down must stop repeat and never scroll the shelf underneath.
        d.send("tbtn 21 down down");
        let mut moved_again = None;
        d.wait(|d| {
            moved_again = focused_in(&nav_record(d));
            moved_again.is_some() && moved_again != after_step
        });
        d.send("b");
        d.wait(|d| status_of(d).contains("\tplace=shelf:Home\tcover=none\t"));
        let shelf_row = focused_in(&nav_record(&mut d));
        std::thread::sleep(Duration::from_millis(800));
        d.send("tbtn 21 down up");
        assert_eq!(focused_in(&nav_record(&mut d)), shelf_row, "closing Settings while holding Down must not scroll the shelf");
    }

    /// HOME on a Settings page goes to the shelf on its press; its release there is no HOME tap that opens the quick
    /// settings (the case `Sys::cancel_home_tap` was made for).
    #[test]
    fn home_from_settings_lands_on_the_shelf_without_the_quick_settings() {
        let mut d = release_card("release-home-settings");
        d.send("start");
        d.wait(|d| status_of(d).contains("\tplace=settings:List Look\t"));
        d.send("tbtn 21 home down");
        d.wait(|d| status_of(d).contains("\tplace=shelf:Home\t"));
        d.send("tbtn 21 home up");
        std::thread::sleep(Duration::from_millis(400));
        assert!(status_of(&d).contains("\tplace=shelf:Home\tcover=none\t"), "{}", status_of(&d));
    }

    /// HOME held while the game ends by itself (a crash, the emulator's own quit): its release lands on the shelf and is no
    /// HOME tap there (the quick settings stay closed).
    #[test]
    fn home_held_while_the_game_ends_opens_nothing_on_the_shelf() {
        let mut d = release_card("release-home-game");
        // The recent game on the first row: A starts it (the stand-in).
        d.send("a");
        d.wait(|d| d.card.tmp.join("run-game.started").exists());
        d.wait(|d| status_of(d).contains("\tgame=playing"));
        d.send("tbtn 21 home down");
        // Synchronize over the same FIFO so pocket-ui has processed HOME-down while game=playing before SIGTERM.
        let _ = d.frame();
        // The game ends by itself while HOME is down.
        let pid = d.log().lines().find_map(|l| l.strip_prefix("test game pid ").and_then(|p| p.trim().parse::<i32>().ok())).expect("the stand-in's pid");
        unsafe {
            libc::kill(-pid, libc::SIGTERM);
        }
        d.wait(|d| status_of(d).contains("\tplace=shelf:Home\t") && status_of(d).contains("\tgame=none"));
        d.send("tbtn 21 home up");
        // Synchronize over the same FIFO so pocket-ui has processed HOME-up on the shelf before asserting `cover=none`.
        let _ = d.frame();
        assert!(status_of(&d).contains("\tcover=none\t"), "the release opened something: {}", status_of(&d));
    }

    /// The text drawn inside the focus mark of a navigation record (`‹nav:focus›`), if any.
    fn focused_in(record: &str) -> Option<String> {
        let rect = |l: &str| -> Option<([i32; 4], String)> {
            let v: Vec<&str> = l.splitn(5, '\t').collect();
            let n = |i: usize| v.get(i)?.parse::<i32>().ok();
            Some(([n(0)?, n(1)?, n(2)?, n(3)?], v.get(4)?.to_string()))
        };
        let all: Vec<([i32; 4], String)> = record.lines().filter_map(rect).collect();
        let (f, _) = all.iter().find(|(_, s)| s == "‹nav:focus›")?;
        all.iter()
            .filter(|(r, s)| !s.starts_with('‹') && r[0] >= f[0] - 2 && r[2] <= f[2] + 2 && r[1] >= f[1] - 2 && r[3] <= f[3] + 2)
            .map(|(_, s)| s.clone())
            .next()
    }

    /// The navigation record now (`nav`), without a key.
    fn nav_record(d: &mut Driver) -> String {
        let nav = d.nav.clone().expect("POCKETUI_NAV_PROBE");
        let mut record = String::new();
        let _ = std::fs::remove_file(&nav);
        d.send("nav");
        d.wait(|_| {
            record = std::fs::read_to_string(&nav).unwrap_or_default();
            record.ends_with("@end\n")
        });
        record
    }

    /// Report a problem (from the dialog SELECT + START opens) writes its report on a thread, and About shows "Writing…"
    /// until it is done; the "OK" row comes by itself then. The navigation record says the page is busy meanwhile, as it
    /// does for a Wi-Fi scan: the explorer took that row's coming for a move of Down's (2026-11-09, gate, 640x480:
    /// "settings:About: 1 move, 0 ticks, 0 sounds"). Held here by the one file only the report reads, a FIFO.
    #[test]
    fn about_says_it_is_busy_while_its_report_is_written() {
        let mut d = Driver::start("report-busy", true, |tmp, cmd| {
            std::fs::create_dir_all(tmp.join("data/logs")).unwrap();
            let fifo = std::ffi::CString::new(tmp.join("data/logs/portal-last.html").to_str().unwrap()).unwrap();
            assert_eq!(unsafe { libc::mkfifo(fifo.as_ptr(), 0o600) }, 0);
            cmd.env("POCKETUI_NAV_PROBE", tmp.join("nav.txt")).env("POCKETUI_REPORTS", tmp.join("reports"));
        });
        d.sees("Game Boy");
        d.send("leave");
        d.sees("Report a problem");
        for _ in 0..8 {
            if focused_in(&nav_record(&mut d)).is_some_and(|f| f.starts_with("Report a problem")) {
                break;
            }
            d.send("down");
        }
        assert!(focused_in(&nav_record(&mut d)).is_some_and(|f| f.starts_with("Report a problem")), "the dialog's Report a problem row");
        d.send("a");
        let mut record = String::new();
        d.wait(|d| {
            record = nav_record(d);
            record.contains("@where\tsettings:About")
        });
        assert!(record.contains("@busy\treport"), "while the report is written the page says it is busy:\n{record}");
        // Let the report read its last file: it finishes, and the page is no longer busy.
        let fifo = d.card.tmp.join("data/logs/portal-last.html");
        let writer = std::thread::spawn(move || {
            let _ = std::fs::write(fifo, "<html>sign-in</html>\n");
        });
        d.wait(|d| !nav_record(d).contains("@busy\treport"));
        writer.join().unwrap();
    }

    /// The navigation record painted immediately after processing `key` (`nav-after <key>`).
    fn nav_after(d: &mut Driver, key: &str) -> Record {
        let nav = d.nav.clone().expect("POCKETUI_NAV_PROBE");
        let mut record = String::new();
        let _ = std::fs::remove_file(&nav);
        d.send(&format!("nav-after {key}"));
        d.wait(|_| {
            record = std::fs::read_to_string(&nav).unwrap_or_default();
            record.ends_with("@end\n")
        });
        Record::of(&record)
    }

    /// A navigation record taken apart: where the UI is, its list's selected row and length, each row's area (`@hit`), and
    /// every string and mark with its place.
    struct Record {
        at: String,
        busy: bool,
        list: Option<(usize, usize)>,
        hits: Vec<[i32; 4]>,
        placed: Vec<([i32; 4], String)>,
    }

    impl Record {
        fn of(record: &str) -> Record {
            let mut r = Record { at: String::new(), busy: false, list: None, hits: Vec::new(), placed: Vec::new() };
            for l in record.lines() {
                let v: Vec<&str> = l.split('\t').collect();
                let n = |i: usize| v.get(i).and_then(|s| s.parse::<i32>().ok());
                match v[0] {
                    "@where" => r.at = v.get(1).unwrap_or(&"").to_string(),
                    "@busy" => r.busy = true,
                    "@list" => r.list = Some((n(1).unwrap_or(0) as usize, n(2).unwrap_or(0) as usize)),
                    "@hit" => r.hits.push([n(1).unwrap(), n(2).unwrap(), n(3).unwrap(), n(4).unwrap()]),
                    _ => {
                        if let (Some(x0), Some(y0), Some(x1), Some(y1)) = (n(0), n(1), n(2), n(3)) {
                            r.placed.push(([x0, y0, x1, y1], l.splitn(5, '\t').nth(4).unwrap_or_default().to_string()));
                        }
                    }
                }
            }
            r
        }
        /// The strings and marks inside `area` (the probe's own marks left out), left to right.
        fn inside(&self, a: [i32; 4]) -> Vec<String> {
            let mut v: Vec<&([i32; 4], String)> = self.placed.iter()
                .filter(|(b, s)| !s.starts_with("‹nav:") && b[0] >= a[0] - 2 && b[2] <= a[2] + 2 && (b[1] + b[3]) / 2 >= a[1] && (b[1] + b[3]) / 2 <= a[3])
                .collect();
            v.sort_by_key(|(b, _)| b[0]);
            v.into_iter().map(|(_, s)| s.clone()).collect()
        }
        /// Each row's strings and marks (its name first).
        fn rows(&self) -> Vec<Vec<String>> {
            self.hits.iter().map(|h| self.inside(*h)).collect()
        }
        /// The selected row's: the row the focus mark is on.
        fn selected(&self) -> Vec<String> {
            let f = self.placed.iter().find(|(_, s)| s == "‹nav:focus›").map(|(b, _)| *b).expect("a focus mark");
            let mid = (f[1] + f[3]) / 2;
            // A panel over the page (the quick settings) keeps its own touch map: its rows are the focus mark's own.
            self.hits.iter().find(|h| h[1] <= mid && mid <= h[3]).map_or_else(|| self.inside(f), |h| self.inside(*h))
        }
        /// Every string and mark of the frame but the clock's figures.
        fn text(&self) -> Vec<String> {
            self.placed.iter().map(|(_, s)| s.clone())
                .filter(|s| !s.starts_with("‹nav:") && !(s.contains(':') && s.chars().all(|c| c.is_ascii_digit() || c == ':')))
                .collect()
        }
        fn says(&self, word: &str) -> bool {
            self.placed.iter().any(|(_, s)| s == word)
        }
    }

    /// Records until one satisfies `ok`, for at most 10 seconds (a level or a language takes a moment to show).
    fn record_until(d: &mut Driver, ok: impl Fn(&Record) -> bool) -> Option<Record> {
        let until = Instant::now() + test_clock::timeout(Duration::from_secs(10));
        loop {
            let r = Record::of(&nav_record(d));
            if ok(&r) {
                return Some(r);
            }
            if Instant::now() > until {
                return None;
            }
            std::thread::sleep(Duration::from_millis(30));
        }
    }

    /// A hand walk for 0.5.1: Zoom in the pause menu changed only with A (or X), and which rows open a page and which
    /// change in place wasn't clear. The whole class, as a player walks it: every row of every Settings category either
    /// opens a page (the hint "A Open", its value ends in the drawn angle ">" on every row) or changes in place (the
    /// hint "< > Change", no angle; the selected one between ‹ ›), and every row that changes in place takes Left and
    /// Right: one changes it, the other takes it back. A still changes it (or does nothing, on a level) and never
    /// leaves the list. Then the same for the quick settings' rows with ‹ ›. Missed before: tests asserted the rows' names
    /// and places, never what Left/Right do on each of them.
    #[test]
    fn every_row_that_changes_in_place_takes_left_and_right_and_every_page_row_shows_its_angle() {
        let mut d = Driver::start("settings-rows", true, |tmp, cmd| {
            // POCKETUI_LANG would pin the language, and the Language row could not change it: English from the locale.
            cmd.env("POCKETUI_NAV_PROBE", tmp.join("nav.txt")).env_remove("POCKETUI_LANG").env("LANG", "en_US.UTF-8").env("LC_ALL", "en_US.UTF-8");
        });
        d.sees("Game Boy");
        d.send("start");
        d.sees("Layout");
        let (mut values, mut pages, mut seen) = (Vec::new(), Vec::new(), std::collections::HashSet::new());
        // Walk all 8 top-level categories plus System › Advanced (opened from the Advanced row).
        let walk_list = |d: &mut Driver, list_prefix: &str, values: &mut Vec<String>, pages: &mut Vec<String>, seen: &mut std::collections::HashSet<String>| {
            let first = Record::of(&nav_record(d));
            let (_, len) = first.list.expect("a Settings list");
            for _ in 0..len {
                let r = Record::of(&nav_record(d));
                assert!(r.at.starts_with(list_prefix), "{}", r.at);
                let row = r.selected();
                let name = row.first().cloned().unwrap_or_default();
                if !seen.insert(name.clone()) {
                    break;
                }
                // Page rows end in their angle on every row, the selected one and the others alike.
                for other in r.rows() {
                    let page = other.last().is_some_and(|m| m == ">");
                    let arrows = other.iter().any(|m| m == "‹" || m == "›");
                    assert!(!(page && arrows), "{name}: a row has both a page's angle and a switch's arrows: {other:?}");
                }
                if r.says("Change") {
                    assert!(!row.iter().any(|m| m == ">"), "{name} changes in place, so it has no page's angle: {row:?}");
                    assert!(row.iter().any(|m| m == "‹") && row.last().is_some_and(|m| m == "›"), "{name}: the selected value between ‹ ›: {row:?}");
                    // Shelf space switched on asks which games go on the shelf first (a dialog over the list): its own
                    // journey, `shelf_space_on_a_swap_and_off_again_puts_every_game_back`.
                    if name == "Shelf space" {
                        values.push(name);
                        d.send("down");
                        continue;
                    }
                    // Brightness and Volume load their levels on a background thread (`Sys::watch_levels`): wait until
                    // all visible level rows have settled (no "…") before snapshotting `before`, so a background reply
                    // never lands mid-step and makes `left` appear not to restore `before`.
                    let mut r = r;
                    if matches!(name.as_str(), "Brightness" | "Volume") {
                        r = record_until(d, |q| {
                            q.rows()
                                .iter()
                                .filter(|row| matches!(row.first().map(String::as_str), Some("Brightness" | "Volume")))
                                .all(|row| !row.iter().any(|s| s == "…"))
                        })
                        .expect("Brightness and Volume rows settled");
                    }
                    let before = r.rows();
                    // One way changes it, the other takes it back (a level at its end: the other way first).
                    // Use the synchronous post-key barrier (`nav-after`) so boundary no-ops do not wait 10 s;
                    // only poll longer when the page reports `@busy`.
                    let after_right = nav_after(d, "right");
                    let right_changed = after_right.rows() != before
                        || (after_right.busy && record_until(d, |q| q.rows() != before).is_some());
                    let (one, back) = if right_changed {
                        ("right", "left")
                    } else {
                        let after_left = nav_after(d, "left");
                        let left_changed = after_left.rows() != before
                            || (after_left.busy && record_until(d, |q| q.rows() != before).is_some());
                        assert!(left_changed, "{name}: neither Right nor Left changes it");
                        ("left", "right")
                    };
                    let after_back = nav_after(d, back);
                    assert!(
                        after_back.rows() == before || record_until(d, |q| q.rows() == before).is_some(),
                        "{name}: {back} takes {one} back"
                    );
                    // A: changes it in place (or nothing on a level), never opens a page.
                    let after_a = nav_after(d, "a");
                    let after = if after_a.at.starts_with(list_prefix) {
                        if after_a.rows() == before && after_a.busy {
                            record_until(d, |q| q.at.starts_with(list_prefix) && q.rows() != before).unwrap_or(after_a)
                        } else {
                            after_a
                        }
                    } else {
                        record_until(d, |q| q.at.starts_with(list_prefix))
                            .unwrap_or_else(|| panic!("{name}: A left the list (at {})", after_a.at))
                    };
                    if after.rows() != before {
                        // Menu sounds: A switches them off and on at the level they had, while Right from Off starts at
                        // the lowest step (`ui_sound::Config::slide`, the RG40XX V tester's "Left to Off"). So A again
                        // is its way back; Left/Right would land on 10 %, not on the level before.
                        let back: &[&str] = if name == "Menu sounds" { &["a"] } else { &["left", "right"] };
                        let mut cur = after;
                        for &key in back {
                            if cur.rows() != before {
                                cur = nav_after(d, key);
                                if cur.rows() != before && cur.busy {
                                    if let Some(done) = record_until(d, |q| q.rows() == before) {
                                        cur = done;
                                    }
                                }
                            }
                        }
                        assert!(cur.rows() == before || record_until(d, |q| q.rows() == before).is_some(), "{name}: A then {back:?} comes back");
                    }
                    values.push(name);
                } else {
                    assert!(r.says("Open"), "{name}: a row that doesn't change in place opens a page: {:?}", r.placed);
                    assert!(row.last().is_some_and(|m| m == ">"), "{name} opens a page and ends in its angle: {row:?}");
                    pages.push(name);
                }
                d.send("down");
            }
        };
        for _ in 0..8 {
            walk_list(&mut d, "settings:List", &mut values, &mut pages, &mut seen);
            d.send("r1");
        }
        // Walk System › Advanced as well (L1 x3 from Look → System, down to Advanced, A, walk, B back).
        d.send("l1\nl1\nl1");
        d.sees("Updates");
        for _ in 0..12 {
            if Record::of(&nav_record(&mut d)).selected().first().map(String::as_str) == Some("Advanced") {
                break;
            }
            d.send("down");
        }
        d.send("a");
        d.sees("Screen colour");
        walk_list(&mut d, "settings:Advanced", &mut values, &mut pages, &mut seen);
        d.send("b");
        d.sees("Updates");
        // The rows of the hand walk, and the four switches that took only A.
        for name in ["Zoom in the pause menu", "Continue where I quit", "Console boot screen", "Remind me where I was", "Text size", "Language", "Shelf space"] {
            assert!(values.iter().any(|v| v == name), "{name} was walked as a row that changes in place: {values:?}");
        }
        assert!(pages.iter().any(|p| p == "Layout") && pages.iter().any(|p| p == "Cozy extras") && pages.iter().any(|p| p == "Advanced"), "{pages:?}");
        // The quick settings: every row with a value but Power… changes with Left/Right, the selected one between ‹ ›.
        d.send("b");
        d.sees("Game Boy");
        d.send("home");
        d.sees("Brightness");
        // Wait until the initial background poll has filled every quick-settings row ("…") and no radio is switching,
        // so an arriving poll reply never changes `before` mid-step.
        let settled = |q: &Record| !q.text().iter().any(|t| t == "…" || t.starts_with("Switching"));
        assert!(record_until(&mut d, settled).is_some(), "quick settings rows settled");
        let mut walked = Vec::new();
        for _ in 0..12 {
            let r = record_until(&mut d, settled).expect("quick settings row settled");
            let row = r.selected();
            let name = row.first().cloned().unwrap_or_default();
            if walked.contains(&name) {
                break;
            }
            walked.push(name.clone());
            if row.iter().any(|m| m == "‹") {
                let before = r.text();
                let async_radio = matches!(name.as_str(), "Wi-Fi" | "Bluetooth");
                let after_left = nav_after(&mut d, "left");
                let left_changed = (after_left.text() != before && settled(&after_left))
                    || ((async_radio || after_left.busy || !settled(&after_left))
                        && record_until(&mut d, |q| q.text() != before && settled(q)).is_some());
                let (one, back) = if left_changed {
                    ("left", "right")
                } else {
                    let after_right = nav_after(&mut d, "right");
                    let right_changed = (after_right.text() != before && settled(&after_right))
                        || ((async_radio || after_right.busy || !settled(&after_right))
                            && record_until(&mut d, |q| q.text() != before && settled(q)).is_some());
                    assert!(right_changed, "quick settings, {name}: neither Left nor Right changes it");
                    ("right", "left")
                };
                let after_back = nav_after(&mut d, back);
                assert!(
                    after_back.text() == before || record_until(&mut d, |q| q.text() == before).is_some(),
                    "quick settings, {name}: {back} takes {one} back"
                );
            }
            d.send("down");
        }
        for name in ["Brightness", "Volume", "Night light", "Wi-Fi"] {
            assert!(walked.iter().any(|w| w == name), "{name} in the quick settings: {walked:?}");
        }
    }

    /// The hand test of 0.5 (17.11.2026), in the game: which pause menu rows open a page wasn't clear, and a value
    /// changed only with A. The whole class, as a player walks it with the stand-in game: on the main page every row
    /// but the ones that act right there (Continue, Save, Load, Earlier, Disc, Quit) opens a page, ends in the drawn
    /// angle ">" and A's hint says Open; on Options and every list it opens, a row either opens a page (hint Open, its
    /// angle, A leaves for that page) or changes in place (the selected value between ‹ ›, the hint "< > Change", Left or
    /// Right changes it and the other way takes it back) or does a thing (neither). Missed before: the pause menu's
    /// tests read its rows' names and titles, never their marks or what Left/Right do; Settings had its walk (the test
    /// above), the pause menu not.
    #[test]
    fn every_pause_menu_row_that_changes_in_place_takes_left_and_right_and_every_page_row_shows_its_angle() {
        // A pocket-core game (the stand-in host), as most games of the handhelds: Save, Load and Options' pages.
        let mut d = Driver::start("pause-rows", true, |tmp, cmd| {
            std::fs::write(tmp.join("data/curator.json"), r#"{"lens":false}"#).unwrap();
            let host = tmp.join("pocket-core-stand-in");
            std::fs::write(&host, "").unwrap();
            cmd.env("POCKETUI_HOST_BIN", host).env("POCKETUI_STATES", tmp.join("states")).env("POCKETUI_NAV_PROBE", tmp.join("nav.txt"));
        });
        d.sees("Game Boy");
        d.send("a");
        d.sees("Tobu Tobu Girl");
        d.send("a");
        d.wait(|d| matches!(std::fs::read_to_string(d.card.tmp.join("run-game.started")).as_deref(), Ok("started\n")));
        d.send("home");
        d.sees("Continue");
        let acts = ["Continue", "Save", "Load", "Earlier", "Disc", "Save & quit", "Quit"];
        // The page with its focus painted (a frame taken while it opens may have neither yet).
        let on_main = |q: &Record| q.at == "pause:Main" && q.placed.iter().any(|(_, s)| s == "‹nav:focus›");
        // The main page from its selected row down, until a name comes again (the list wraps).
        let mut main: Vec<String> = Vec::new();
        for _ in 0..12 {
            let r = record_until(&mut d, on_main).unwrap_or_else(|| panic!("the pause menu's main page: {main:?}\n{}", nav_record(&mut d)));
            let row = r.selected();
            let name = row.first().cloned().unwrap_or_default();
            if main.contains(&name) {
                break;
            }
            main.push(name.clone());
            if acts.contains(&name.as_str()) {
                assert!(!row.iter().any(|m| m == ">"), "main page, {name} acts right there, so no page's angle: {row:?}");
                if row.iter().any(|m| m == "‹") {
                    let before = r.selected();
                    d.send("right");
                    assert!(record_until(&mut d, |q| on_main(q) && q.selected() != before).is_some(), "main page, {name}: Right steps its value");
                    d.send("left");
                    assert!(record_until(&mut d, |q| on_main(q) && q.selected() == before).is_some(), "main page, {name}: Left takes it back");
                }
            } else {
                assert!(row.last().is_some_and(|m| m == ">"), "main page, {name} opens a page and ends in its angle: {row:?}");
                assert!(r.says("Open"), "main page, {name}: A's hint says Open: {:?}", r.text());
            }
            d.send("down");
        }
        // The walk ended on its first row again: down to Options, A.
        let to = main.iter().position(|n| n == "Options").unwrap_or_else(|| panic!("Options on the main page: {main:?}"));
        for _ in 0..to {
            d.send("down");
        }
        d.send("a");
        assert!(record_until(&mut d, |q| q.at == "pause:Options").is_some(), "A on Options opens it: {main:?}\n{}", nav_record(&mut d));
        let mut opened = Vec::new();
        let rows = walk_pause_page(&mut d, "pause:Options", &mut opened);
        // Zoom no longer second, under Picture: after the groups (0.5.1, as Settings' Zoom in the pause menu went down to
        // Playing).
        let pos = |n: &str| rows.iter().position(|r| r == n);
        assert!(pos("Speed, rumble, fan").is_some() && pos("Zoom") > pos("Speed, rumble, fan"), "Options: {rows:?}");
        for name in ["Picture", "Shortcuts", "Speed, rumble, fan", "Runs on"] {
            assert!(opened.iter().any(|o| o == name), "Options › {name} was opened: {opened:?}");
        }
    }

    /// B-006: headphones paired once in Settings switch in the middle of a game, as a player does it: the pause menu,
    /// Options, Bluetooth (a page that opens, its angle and A Open), the paired devices with their state and nothing
    /// found nearby. A on the connected headphones disconnects them while the menu keeps answering (Disconnecting shows
    /// first: the work runs on a thread), the game is told to look at its sound again (`audio route` on its command
    /// pipe), A again connects them; B goes back to Options on the Bluetooth row, B again to the main page, and
    /// Continue lets the game play on.
    #[test]
    fn bluetooth_headphones_switch_in_the_pause_menu_and_the_game_follows_the_sound() {
        let pipe = std::sync::Arc::new(std::sync::Mutex::new(String::new()));
        let heard = pipe.clone();
        let mut d = Driver::start("pause-bluetooth", true, move |tmp, cmd| {
            std::fs::write(tmp.join("data/curator.json"), r#"{"lens":false}"#).unwrap();
            let host = tmp.join("pocket-core-stand-in");
            std::fs::write(&host, "").unwrap();
            // The game's command pipe in the card's folder (`control::pocket_core` with POCKET_CORE_TEST), read as
            // pocket-core reads it: every line pocket-ui sends the game.
            let fifo = tmp.join("pocket-core.cmd");
            let c = std::ffi::CString::new(fifo.to_str().unwrap()).unwrap();
            assert_eq!(unsafe { libc::mkfifo(c.as_ptr(), 0o600) }, 0);
            std::thread::spawn(move || loop {
                use std::io::Read;
                let Ok(mut f) = std::fs::File::open(&fifo) else { break };
                let mut text = String::new();
                let _ = f.read_to_string(&mut text);
                heard.lock().unwrap().push_str(&text);
            });
            cmd.env("POCKETUI_HOST_BIN", host).env("POCKETUI_STATES", tmp.join("states")).env("POCKETUI_NAV_PROBE", tmp.join("nav.txt"))
                .env("POCKET_CORE_TEST", "1").env("TMPDIR", tmp);
        });
        let said = |line: &str| pipe.lock().unwrap().lines().filter(|l| *l == line).count();
        // Paired once, in Settings › Connections › Bluetooth (the mock's speaker), and connected there.
        d.sees("Game Boy");
        d.send("start\nl1\ndown\na");
        d.sees("Search for devices");
        d.send("down\na");
        d.sees("JBL Flip 5");
        d.send(&"down\n".repeat(5));
        d.send("a");
        d.sees("JBL Flip 5 is connected");
        d.send("b");
        d.wait(|d| !d.frame().contains("Search for devices"));
        d.send("b");
        d.sees("Game Boy");
        d.send("a");
        d.sees("Tobu Tobu Girl");
        d.send("a");
        d.wait(|d| matches!(std::fs::read_to_string(d.card.tmp.join("run-game.started")).as_deref(), Ok("started\n")));
        d.send("home");
        d.sees("Continue");
        let on = |at: &'static str| move |q: &Record| q.at == at && q.placed.iter().any(|(_, s)| s == "‹nav:focus›");
        let walk_to = |d: &mut Driver, at: &'static str, name: &str| -> Record {
            for _ in 0..16 {
                let r = record_until(d, on(at)).unwrap_or_else(|| panic!("{at}\n{}", nav_record(d)));
                if r.selected().first().is_some_and(|n| n == name) {
                    return r;
                }
                d.send("down");
            }
            panic!("{name} is not on {at}: {}", nav_record(d));
        };
        walk_to(&mut d, "pause:Main", "Options");
        d.send("a");
        let row = walk_to(&mut d, "pause:Options", "Bluetooth");
        assert!(row.selected().last().is_some_and(|m| m == ">") && row.says("Open"), "Options › Bluetooth opens a page: {:?}", row.selected());
        d.send("a");
        let page = record_until(&mut d, on("pause:Bluetooth")).unwrap_or_else(|| panic!("A opens Options › Bluetooth\n{}", nav_record(&mut d)));
        assert!(page.says("Options › Bluetooth") || page.text().iter().any(|t| t.contains("Bluetooth")), "{:?}", page.text());
        let text = d.sees("JBL Flip 5");
        assert!(text.contains("Xbox Wireless Controller") && text.contains("Connected"), "the paired devices with their state: {text}");
        for found in ["8BitDo Ultimate 2C Wireless", "DualSense Wireless Controller", "Search for devices"] {
            assert!(!text.contains(found), "nothing found nearby, no search in the game: {found}: {text}");
        }
        let speaker = walk_to(&mut d, "pause:Bluetooth", "JBL Flip 5");
        assert!(speaker.says("Disconnect"), "A's hint says what it does: {:?}", speaker.text());
        let before = said("audio route");
        d.send("a");
        d.sees("Disconnecting");
        d.sees("JBL Flip 5 is disconnected.");
        d.wait(|_| said("audio route") == before + 1);
        assert!(d.log().contains("disconnected, the game's sound follows (told the game: true)"), "{}", d.log());
        let speaker = walk_to(&mut d, "pause:Bluetooth", "JBL Flip 5");
        assert!(speaker.says("Connect"), "{:?}", speaker.text());
        d.send("a");
        d.sees("Connecting");
        d.sees("JBL Flip 5 is connected.");
        d.wait(|_| said("audio route") == before + 2);
        // B: back on Options' Bluetooth row; B again: the main page; Continue: the game plays on.
        d.send("b");
        let back = record_until(&mut d, on("pause:Options")).unwrap_or_else(|| panic!("B goes back to Options\n{}", nav_record(&mut d)));
        assert_eq!(back.selected().first().map(String::as_str), Some("Bluetooth"));
        d.send("b");
        walk_to(&mut d, "pause:Main", "Continue");
        let resumes = said("resume");
        d.send("a");
        assert!(record_until(&mut d, |q| q.at == "game").is_some(), "Continue goes back to the game\n{}", nav_record(&mut d));
        d.wait(|_| said("resume") > resumes);
    }

    /// Options → Picture → Mode 7 (`mode7_hd`), as a player reaches it in every language: a Super Nintendo game on a
    /// handheld that offers it (the Mini V2's chip, bsnes-hd's file on the card), the pause menu, Options, Picture, down
    /// to Mode 7; its value changes in place (‹ Original ›, "< > Change", Right → HD) and is kept, so the next start plays
    /// HD (`mode7_hd::start_core`'s test takes it from the file to the core). Other consoles have no such row.
    #[test]
    fn mode7_is_reached_in_the_pause_menu_in_every_language_and_its_change_is_kept() {
        let tr = |lang: &str, en: &str| -> String {
            if lang == "en" {
                return en.to_string();
            }
            let tsv = std::fs::read_to_string(format!("{}/assets/i18n/{lang}.tsv", env!("CARGO_MANIFEST_DIR"))).unwrap();
            tsv.lines().find_map(|l| l.split_once('\t').filter(|(k, _)| *k == en).map(|(_, v)| v.to_string())).unwrap_or_else(|| en.to_string())
        };
        for lang in ["en", "de", "fr", "es", "it", "pt"] {
            let mut d = Driver::start(&format!("mode7-{lang}"), true, |tmp, cmd| {
                // A Super Nintendo shelf only, a real-looking game, bsnes-hd's file where the card has it.
                let snes = tmp.join("snes");
                std::fs::create_dir_all(&snes).unwrap();
                std::fs::write(snes.join("F-Zero (USA).sfc"), "x").unwrap();
                std::fs::write(tmp.join("es_systems.cfg"), format!("<?xml version=\"1.0\"?>\n<systemList>\n  <system><name>snes</name><fullname>Super Nintendo</fullname><path>{}</path><extension>.sfc</extension><command>true</command></system>\n</systemList>\n", snes.display())).unwrap();
                std::fs::write(tmp.join("data/curator.json"), r#"{"lens":false}"#).unwrap();
                let cores = tmp.join("cores");
                std::fs::create_dir_all(&cores).unwrap();
                std::fs::write(cores.join("bsnes_hd_beta_libretro.so"), "x").unwrap();
                let host = tmp.join("pocket-core-stand-in");
                std::fs::write(&host, "").unwrap();
                cmd.env("POCKETUI_HOST_BIN", host).env("POCKETUI_STATES", tmp.join("states")).env("POCKETUI_NAV_PROBE", tmp.join("nav.txt"))
                    .env("POCKETUI_DEVICE", "miniv2").env("POCKETUI_CORES", &cores).env("POCKETUI_LANG", lang);
            });
            d.sees("Super Nintendo");
            d.send("a");
            d.sees("F-Zero");
            d.send("a");
            d.wait(|d| matches!(std::fs::read_to_string(d.card.tmp.join("run-game.started")).as_deref(), Ok("started\n")));
            d.send("home");
            let on = |at: &str| { let at = at.to_string(); move |q: &Record| q.at == at && q.placed.iter().any(|(_, s)| s == "‹nav:focus›") };
            // Main page: down to Options.
            let options = tr(lang, "Options");
            let mut seen = Vec::new();
            loop {
                let r = record_until(&mut d, on("pause:Main")).unwrap_or_else(|| panic!("{lang}: the pause menu\n{}", nav_record(&mut d)));
                let name = r.selected().first().cloned().unwrap_or_default();
                if name == options {
                    break;
                }
                assert!(!seen.contains(&name) && seen.len() < 12, "{lang}: no {options} on the main page: {seen:?}");
                seen.push(name);
                d.send("down");
            }
            d.send("a");
            // Options: Picture.
            let picture = tr(lang, "Picture");
            let mut seen = Vec::new();
            loop {
                let r = record_until(&mut d, on("pause:Options")).unwrap_or_else(|| panic!("{lang}: Options\n{}", nav_record(&mut d)));
                let name = r.selected().first().cloned().unwrap_or_default();
                if name == picture {
                    break;
                }
                assert!(!seen.contains(&name) && seen.len() < 20, "{lang}: no {picture} on Options: {seen:?}");
                seen.push(name);
                d.send("down");
            }
            d.send("a");
            let group = record_until(&mut d, |q| q.at.starts_with("pause:Group") && q.placed.iter().any(|(_, s)| s == "‹nav:focus›"))
                .unwrap_or_else(|| panic!("{lang}: Picture opens\n{}", nav_record(&mut d)));
            let at = group.at.clone();
            // Picture: down to Mode 7, the last row.
            let mut seen = Vec::new();
            let row = loop {
                let r = record_until(&mut d, on(&at)).unwrap_or_else(|| panic!("{lang}: back on {at}"));
                let row = r.selected();
                let name = row.first().cloned().unwrap_or_default();
                if name == "Mode 7" {
                    assert!(r.says(&tr(lang, "Change")), "{lang}: Mode 7 changes in place: {:?}", r.text());
                    break row;
                }
                assert!(!seen.contains(&name) && seen.len() < 20, "{lang}: no Mode 7 on Picture: {seen:?}");
                seen.push(name);
                d.send("down");
            };
            assert!(row.iter().any(|m| *m == tr(lang, "Original")), "{lang}: Mode 7 starts on Original: {row:?}");
            assert!(row.iter().any(|m| m == "‹"), "{lang}: its value between ‹ ›: {row:?}");
            d.send("right");
            let hd = record_until(&mut d, |q| on(&at)(q) && q.selected().iter().any(|m| m == "HD")).unwrap_or_else(|| panic!("{lang}: Right → HD\n{}", nav_record(&mut d)));
            assert!(hd.selected().first().is_some_and(|n| n == "Mode 7"));
            // Kept: the next start reads HD from the game's or the console's file.
            d.send("b");
            d.wait(|d| {
                let dir = d.card.tmp.join("data/game-settings");
                [dir.join("snes.json"), dir.join("snes/F-Zero (USA).json")].iter().any(|f| std::fs::read_to_string(f).is_ok_and(|t| t.contains("\"mode7\": \"hd\"") || t.contains("\"mode7\":\"hd\"")))
            });
        }
    }

    /// Options → Picture → Widescreen (`dc_widescreen`), as a player reaches it in every language: a Dreamcast game on the
    /// Mini V2, the pause menu, Options, Picture, down to Widescreen; its value changes in place (‹ Off ›, "< > Change",
    /// Right → Patch) and is kept, so the next start sets Flycast's widescreen patches (`dc_widescreen`'s start test takes
    /// it from the file to the core options).
    #[test]
    fn dreamcast_widescreen_is_reached_in_the_pause_menu_in_every_language_and_its_change_is_kept() {
        let tr = |lang: &str, en: &str| -> String {
            if lang == "en" {
                return en.to_string();
            }
            let tsv = std::fs::read_to_string(format!("{}/assets/i18n/{lang}.tsv", env!("CARGO_MANIFEST_DIR"))).unwrap();
            tsv.lines().find_map(|l| l.split_once('\t').filter(|(k, _)| *k == en).map(|(_, v)| v.to_string())).unwrap_or_else(|| en.to_string())
        };
        for lang in ["en", "de", "fr", "es", "it", "pt"] {
            let mut d = Driver::start(&format!("dcws-{lang}"), true, |tmp, cmd| {
                // A Dreamcast shelf only, a real-looking game.
                let dc = tmp.join("dreamcast");
                std::fs::create_dir_all(&dc).unwrap();
                std::fs::write(dc.join("Sonic Adventure (USA).chd"), "x").unwrap();
                std::fs::write(tmp.join("es_systems.cfg"), format!("<?xml version=\"1.0\"?>\n<systemList>\n  <system><name>dreamcast</name><fullname>Dreamcast</fullname><path>{}</path><extension>.chd</extension><command>true</command></system>\n</systemList>\n", dc.display())).unwrap();
                std::fs::write(tmp.join("data/curator.json"), r#"{"lens":false}"#).unwrap();
                let host = tmp.join("pocket-core-stand-in");
                std::fs::write(&host, "").unwrap();
                cmd.env("POCKETUI_HOST_BIN", host).env("POCKETUI_STATES", tmp.join("states")).env("POCKETUI_NAV_PROBE", tmp.join("nav.txt"))
                    .env("POCKETUI_DEVICE", "miniv2").env("POCKETUI_LANG", lang);
            });
            d.sees("Dreamcast");
            d.send("a");
            d.sees("Sonic Adventure");
            d.send("a");
            d.wait(|d| matches!(std::fs::read_to_string(d.card.tmp.join("run-game.started")).as_deref(), Ok("started\n")));
            d.send("home");
            let on = |at: &str| { let at = at.to_string(); move |q: &Record| q.at == at && q.placed.iter().any(|(_, s)| s == "‹nav:focus›") };
            // Main page: down to Options.
            let options = tr(lang, "Options");
            let mut seen = Vec::new();
            loop {
                let r = record_until(&mut d, on("pause:Main")).unwrap_or_else(|| panic!("{lang}: the pause menu\n{}", nav_record(&mut d)));
                let name = r.selected().first().cloned().unwrap_or_default();
                if name == options {
                    break;
                }
                assert!(!seen.contains(&name) && seen.len() < 12, "{lang}: no {options} on the main page: {seen:?}");
                seen.push(name);
                d.send("down");
            }
            d.send("a");
            // Options: Picture.
            let picture = tr(lang, "Picture");
            let mut seen = Vec::new();
            loop {
                let r = record_until(&mut d, on("pause:Options")).unwrap_or_else(|| panic!("{lang}: Options\n{}", nav_record(&mut d)));
                let name = r.selected().first().cloned().unwrap_or_default();
                if name == picture {
                    break;
                }
                assert!(!seen.contains(&name) && seen.len() < 20, "{lang}: no {picture} on Options: {seen:?}");
                seen.push(name);
                d.send("down");
            }
            d.send("a");
            let group = record_until(&mut d, |q| q.at.starts_with("pause:Group") && q.placed.iter().any(|(_, s)| s == "‹nav:focus›"))
                .unwrap_or_else(|| panic!("{lang}: Picture opens\n{}", nav_record(&mut d)));
            let at = group.at.clone();
            // Picture: down to Widescreen, the last row.
            let widescreen = tr(lang, "Widescreen");
            let mut seen = Vec::new();
            let row = loop {
                let r = record_until(&mut d, on(&at)).unwrap_or_else(|| panic!("{lang}: back on {at}"));
                let row = r.selected();
                let name = row.first().cloned().unwrap_or_default();
                if name == widescreen {
                    assert!(r.says(&tr(lang, "Change")), "{lang}: Widescreen changes in place: {:?}", r.text());
                    break row;
                }
                assert!(name != "Mode 7", "{lang}: Mode 7 is the Super Nintendo's");
                assert!(!seen.contains(&name) && seen.len() < 20, "{lang}: no {widescreen} on Picture: {seen:?}");
                seen.push(name);
                d.send("down");
            };
            assert!(row.iter().any(|m| *m == tr(lang, "Off")), "{lang}: Widescreen starts Off: {row:?}");
            assert!(row.iter().any(|m| m == "‹"), "{lang}: its value between ‹ ›: {row:?}");
            d.send("right");
            let patch = tr(lang, "Patch");
            let on_patch = record_until(&mut d, |q| on(&at)(q) && q.selected().iter().any(|m| *m == patch)).unwrap_or_else(|| panic!("{lang}: Right → {patch}\n{}", nav_record(&mut d)));
            assert!(on_patch.selected().first().is_some_and(|n| *n == widescreen));
            // Kept: the next start reads Patch from the game's or the console's file.
            d.send("b");
            d.wait(|d| {
                let dir = d.card.tmp.join("data/game-settings");
                [dir.join("dreamcast.json"), dir.join("dreamcast/Sonic Adventure (USA).json")].iter().any(|f| std::fs::read_to_string(f).is_ok_and(|t| t.contains("\"dc_widescreen\": \"patch\"") || t.contains("\"dc_widescreen\":\"patch\"")))
            });
        }
    }

    /// Walks the pause menu page whose `@where` is `at` from its selected row down until a name comes again: each row
    /// opens a page (hint Open, its angle; A leaves for it, a list there is walked the same way, B comes back; the
    /// row's name goes to `opened`), changes in place (‹ ›, "< > Change", Left/Right) or does a thing (neither).
    /// Returns the rows' names in order.
    fn walk_pause_page(d: &mut Driver, at: &str, opened: &mut Vec<String>) -> Vec<String> {
        let here = |q: &Record| q.at == at && q.placed.iter().any(|(_, s)| s == "‹nav:focus›");
        let mut names: Vec<String> = Vec::new();
        for _ in 0..40 {
            let r = record_until(d, here).unwrap_or_else(|| panic!("back on {at}"));
            let row = r.selected();
            let name = row.first().cloned().unwrap_or_default();
            if names.contains(&name) {
                break;
            }
            names.push(name.clone());
            let page_row = row.last().is_some_and(|m| m == ">");
            assert_eq!(page_row, r.says("Open"), "{at}, {name}: a page's angle and A's hint Open go together: {row:?} {:?}", r.text());
            if page_row {
                assert!(!row.iter().any(|m| m == "‹"), "{at}, {name}: a page's angle and a value's arrows: {row:?}");
                // Zoom shows the paused game's picture larger: the stand-in has none, and Zoom refuses then (`app_zoom`).
                if name == "Zoom" {
                    d.send("down");
                    continue;
                }
                d.send("a");
                let next = record_until(d, |q| q.at != at && !q.at.is_empty()).unwrap_or_else(|| panic!("{at}, {name}: A opens its page"));
                opened.push(name.clone());
                let list = ["pause:Group", "pause:Controls", "pause:Cheats", "pause:Emulator"].iter().any(|p| next.at.starts_with(p));
                if list && next.placed.iter().any(|(_, s)| s == "‹nav:focus›") {
                    walk_pause_page(d, &next.at.clone(), opened);
                }
                d.send("b");
                assert!(record_until(d, here).is_some(), "{at}, {name}: B comes back from {}", next.at);
            } else if row.iter().any(|m| m == "‹") {
                assert!(r.says("Change"), "{at}, {name} changes in place: the hint says < > Change: {:?}", r.text());
                let before = r.selected();
                d.send("right");
                let (one, back) = match record_until(d, |q| here(q) && q.selected() != before) {
                    Some(_) => ("right", "left"),
                    None => {
                        d.send("left");
                        assert!(record_until(d, |q| here(q) && q.selected() != before).is_some(), "{at}, {name}: neither Right nor Left changes it");
                        ("left", "right")
                    }
                };
                d.send(back);
                assert!(record_until(d, |q| here(q) && q.selected() == before).is_some(), "{at}, {name}: {back} takes {one} back");
            } else {
                assert!(!r.says("Change"), "{at}, {name}: the hint says Change, so its value stands between ‹ ›: {row:?}");
            }
            d.send("down");
        }
        names
    }


    /// The navigation record after `key` (`POCKETUI_NAV_PROBE`): where the UI is and what the key asked for (`@feedback`:
    /// "tick" for the haptic tick, "sound:Nav"…), whether or not menu haptics and sounds are on.
    fn feedback_of(d: &mut Driver, key: &str) -> (String, String) {
        let nav = d.nav.clone().expect("POCKETUI_NAV_PROBE");
        let mut record = String::new();
        // A record first, so only `key`'s feedback is in the next one.
        for keys in ["nav".to_string(), format!("{key}\nnav")] {
            let _ = std::fs::remove_file(&nav);
            d.send(&keys);
            d.wait(|_| {
                record = std::fs::read_to_string(&nav).unwrap_or_default();
                record.ends_with("@end\n")
            });
        }
        let field = |name: &str| record.lines().find_map(|l| l.strip_prefix(&format!("@{name}\t"))).unwrap_or_default().to_string();
        (field("where"), field("feedback"))
    }

    /// Every move of the selection asks for the haptic tick and a sound, on the pages of the shelf too (the navigation
    /// explorer walks the menus): until 2026-11-08 the switcher, a card's pickers and the console page moved without a tick
    /// (`App::ui_position` didn't list them). The settings stay as they are: haptics off by default, the sounds as set.
    #[test]
    fn every_move_on_the_shelf_side_asks_for_a_tick_and_a_sound() {
        let mut d = Driver::start("feedback-shelf", true, |tmp, cmd| {
            std::fs::write(tmp.join("data/settings.json"), r#"{"onboarded":true,"seen_version":"9.9.9","motion":"off","art":"off","theme":"split"}"#).unwrap();
            let recents = serde_json::json!([
                {"system": "gb", "name": "Tobu Tobu Girl", "path": tmp.join("gb/Tobu Tobu Girl (World).gb"), "last_played": 1794100000u64, "play_secs": 60},
                {"system": "segacd", "name": "Pocket CD Demo", "path": tmp.join("segacd/Pocket CD Demo (USA).cue"), "last_played": 1794000000u64, "play_secs": 60},
            ]);
            std::fs::write(tmp.join("data/recents.json"), recents.to_string()).unwrap();
            cmd.env("POCKETUI_NAV_PROBE", tmp.join("nav.txt"));
        });
        d.sees("Game Boy");
        let mut gaps = Vec::new();
        let mut moved = |d: &mut Driver, want: &str, key: &str| {
            let (at, said) = feedback_of(d, key);
            assert!(at.starts_with(want), "expected {want}, at {at}");
            let words: Vec<&str> = said.split(' ').collect();
            if !words.contains(&"tick") || !words.iter().any(|w| w.starts_with("sound:")) {
                gaps.push(format!("{at}: {key} gave \"{said}\""));
            }
        };
        moved(&mut d, "shelf:Home", "down");
        moved(&mut d, "shelf:Home", "up");
        // Recent games (SELECT held).
        d.send("selecthold");
        d.sees("Recent games");
        moved(&mut d, "recent games", "down");
        d.send("b");
        d.wait(|d| !d.frame().contains("Recent games"));
        // A game's card (X on the first recent game), and its status picker (Y).
        d.send("x");
        d.sees("3D Box");
        d.send("select");
        d.sees("Full back");
        d.send("b");
        d.sees("3D Box");
        d.send("y");
        d.wait(|d| d.frame().contains("Playing now"));
        moved(&mut d, "card:Status", "down");
        d.send("b");
        d.send("b");
        d.wait(|d| !d.frame().contains("3D Box"));
        // A system's console page (X on Game Boy, below the recent games).
        let (at, _) = feedback_of(&mut d, "down\ndown");
        assert!(at.starts_with("shelf:"), "{at}");
        d.send("x");
        d.wait(|d| d.nav.clone().is_some_and(|_| true) && d.frame().contains("Game Boy"));
        let (at, _) = feedback_of(&mut d, "");
        if at == "console" {
            moved(&mut d, "console", "down");
        }
        assert!(gaps.is_empty(), "moves without a tick or a sound:\n{}", gaps.join("\n"));
    }

    /// scripts/ui-status.sh, as a helper on a device runs it, against this UI's status file and command FIFO: its exit code,
    /// what it printed and what it said on stderr.
    fn ui_status(d: &Driver, args: &[&str]) -> (i32, String, String) {
        let out = Command::new("sh")
            .arg(format!("{ROOT}/scripts/ui-status.sh"))
            .args(args)
            .env("POCKETUI_STATUS", d.card.tmp.join("ui.status"))
            .env("POCKETUI_FIFO", d.card.tmp.join("ui.in"))
            .output()
            .unwrap();
        (out.status.code().unwrap_or(-1), String::from_utf8_lossy(&out.stdout).into_owned(), String::from_utf8_lossy(&out.stderr).into_owned())
    }

    /// A second UI on the Brick once replaced the owner's public status. A private probe must keep the
    /// old destination intact while publishing its own changing page and PID to the requested path.
    #[test]
    fn a_probe_publishes_its_own_status_without_replacing_the_owner_status() {
        let mut d = Driver::start("private-status", true, |tmp, cmd| {
            std::fs::write(tmp.join("ui.status"), "owner status\n").unwrap();
            cmd.env("POCKETUI_STATUS", tmp.join("probe.status"));
        });
        d.sees("Quick settings");
        d.wait(|d| std::fs::read_to_string(d.card.tmp.join("probe.status")).is_ok_and(|s| s.contains("place=shelf:Home")));
        d.send("start");
        d.wait(|d| std::fs::read_to_string(d.card.tmp.join("probe.status")).is_ok_and(|s| s.contains("place=settings:List Look")));
        let status = std::fs::read_to_string(d.card.tmp.join("probe.status")).unwrap();
        assert!(status.contains(&format!("\tpid={}\t", d.child.id())), "{status}");
        assert_eq!(std::fs::read_to_string(d.card.tmp.join("ui.status")).unwrap(), "owner status\n");
    }

    /// Device-test incident 2026-11-08: a key helper pressed B to leave a page, then A for the page it expected, and the
    /// A landed on the shelf and started a game. The helper reads where the UI is (/tmp/pocket-ui.status, here
    /// <dir>/ui.status) before every key: `--at` waits for the page, A where it would start a game is refused, and a dark
    /// screen is woken by `wake`, which no page takes as a button. Missed before because nothing on a device could say
    /// where the UI was: `@where` existed only for the headless explorer.
    #[test]
    fn a_helper_reads_where_the_ui_is_and_never_starts_a_game_blind() {
        let mut d = Driver::start("ui-status", true, |tmp, cmd| {
            std::fs::write(tmp.join("data/sleep.json"), r#"{"screen_off_secs":0,"sleep_after_min":0,"short_press":"screen_off"}"#).unwrap();
            cmd.env("POCKETUI_POWER_KEY", "1").env("POCKETUI_BACKLIGHT", tmp.join("no-backlight"));
        });
        d.sees("Quick settings");
        let (rc, out, err) = ui_status(&d, &["expect", "shelf:Home", "20"]);
        assert_eq!((rc, out.trim()), (0, "shelf:Home"), "{err}");
        let line = std::fs::read_to_string(d.card.tmp.join("ui.status")).unwrap();
        assert!(line.starts_with("v=1\trev=") && line.contains("\tplace=shelf:Home\tcover=none\tsleep=awake\tgame=none"), "{line}");
        // The incident's shape, guarded: Settings open, then "B, A" for a page that is no longer there.
        assert_eq!(ui_status(&d, &["send", "--at", "shelf:Home", "start"]).0, 0);
        assert_eq!(ui_status(&d, &["expect", "settings:List Look", "10"]).0, 0);
        let (rc, _, err) = ui_status(&d, &["send", "--at", "settings:List Look", "b", "a"]);
        assert_eq!(rc, 3, "A on the shelf after B must be refused: {err}");
        assert!(err.contains("starts a game"), "{err}");
        assert_eq!(ui_status(&d, &["expect", "shelf:Home", "5"]).0, 0, "B went back to the shelf");
        // --at a page the UI isn't on: nothing pressed.
        let (rc, _, err) = ui_status(&d, &["send", "--at", "settings:*", "a"]);
        assert_eq!(rc, 3, "{err}");
        std::thread::sleep(Duration::from_millis(500));
        assert!(!d.card.tmp.join("run-game.started").exists(), "no game was started: {}", d.log());
        // A dark screen: a key would only wake it (and the next one would land on a page the helper didn't mean).
        assert_eq!(ui_status(&d, &["send", "start"]).0, 0);
        assert_eq!(ui_status(&d, &["expect", "settings:List Look", "10"]).0, 0);
        d.send("power");
        d.wait(|d| d.log().contains("sleep: power key, screen off"));
        d.wait(|d| std::fs::read_to_string(d.card.tmp.join("ui.status")).is_ok_and(|l| l.contains("\tsleep=light\t")));
        let (rc, _, err) = ui_status(&d, &["send", "b"]);
        assert_eq!(rc, 4, "a key on a dark screen is refused: {err}");
        let (rc, _, err) = ui_status(&d, &["send", "wake"]);
        assert_eq!(rc, 0, "{err}");
        let (rc, out, err) = ui_status(&d, &["expect", "settings:List Look", "5"]);
        assert_eq!((rc, out.trim()), (0, "settings:List Look"), "wake pressed nothing: still on the page it woke on ({err})");
    }

    /// The lines of the journey's trace (`POCKETUI_TRACE`): the event of each, in order.
    fn traced(d: &Driver) -> Vec<String> {
        let text = std::fs::read_to_string(d.card.tmp.join("trace.txt")).unwrap_or_default();
        text.lines().filter_map(|l| l.split_whitespace().nth(3)).map(str::to_string).collect()
    }

    fn traced_count(d: &Driver, event: &str) -> usize {
        traced(d).iter().filter(|e| *e == event).count()
    }

    /// Home with Continue on `file` of `system`, signed in to RetroAchievements and on Wi-Fi, the server never answering
    /// (`curl` fails and leaves a line for each call).
    fn signed_in_without_a_server(name: &str, system: &'static str, file: &'static str) -> Driver {
        Driver::start(name, true, |tmp, cmd| {
            let data = tmp.join("data");
            pocket_ui::achievements::account::Account { username: "RetroFan".into(), token: "Tk".into(), ..Default::default() }.save(&data).unwrap();
            let recent = serde_json::json!([{"system": system, "name": "Played Before", "path": tmp.join(system).join(file), "last_played": pocket_ui::recents::now_secs(), "play_secs": 50}]);
            std::fs::write(data.join("recents.json"), recent.to_string()).unwrap();
            std::fs::create_dir_all(tmp.join("net/wlan0")).unwrap();
            std::fs::write(tmp.join("net/wlan0/operstate"), "up\n").unwrap();
            let bin = tmp.join("bin");
            std::fs::create_dir_all(&bin).unwrap();
            executable(&bin.join("curl"), "#!/bin/sh\necho \"$*\" >> \"$0.calls\"\nexit 7\n");
            cmd.env("PATH", format!("{}:{}", bin.display(), std::env::var("PATH").unwrap_or_default()))
                .env("POCKETUI_NET_CLASS", tmp.join("net"))
                .env("POCKETUI_WIFI_IFACE", "wlan0")
                .env("POCKETUI_BACKLIGHT", tmp.join("no-backlight"))
                .env("POCKETUI_TRACE", tmp.join("trace.txt"));
        })
    }

    /// A handheld left on a game whose achievements can't be looked up (a disc image without a hash; a server that
    /// doesn't answer) used all of a CPU and its fan until the battery was empty: painting the shelf asked about the game,
    /// the empty answer asked for a frame, and that frame asked again. Now a look that brought nothing rests, and its
    /// answer brings no frame.
    #[test]
    fn a_lookup_that_brings_nothing_is_not_asked_again_with_every_frame() {
        for (name, system, file) in [
            ("ra-no-hash", "segacd", "Pocket CD Demo (USA).cue"),
            ("ra-no-server", "gb", "Tobu Tobu Girl (World).gb"),
        ] {
            let mut ui = signed_in_without_a_server(name, system, file);
            ui.wait(|d| {
                d.frame();
                traced_count(d, "ra-answer") > 0
            });
            for _ in 0..20 {
                ui.frame();
            }
            std::thread::sleep(Duration::from_millis(300));
            assert_eq!((traced_count(&ui, "ra-ask"), traced_count(&ui, "ra-answer")), (1, 1), "{name}: one question for all frames");
            let trace = traced(&ui);
            let at = trace.iter().position(|e| e == "ra-answer").unwrap();
            let after: Vec<&String> = trace[at + 1..].iter().take_while(|e| *e != "event").collect();
            assert!(!after.iter().any(|e| *e == "redraw"), "{name}: the empty answer asks for no frame: {after:?}");
            let calls = std::fs::read_to_string(ui.card.tmp.join("bin/curl.calls")).unwrap_or_default();
            assert_eq!(calls.lines().filter(|l| l.contains("dorequest")).count(), usize::from(system == "gb"), "{name}: {calls}");
        }
    }

    /// The dark screen of light sleep: no question goes out and no frame is asked for, whatever comes meanwhile; the wake
    /// brings the frame, and that one asks.
    #[test]
    fn a_dark_screen_asks_nothing_and_gets_no_frame_until_the_wake() {
        let mut ui = signed_in_without_a_server("ra-dark", "gb", "Tobu Tobu Girl (World).gb");
        let sleeps = |d: &Driver, state: &str| std::fs::read_to_string(d.card.tmp.join("ui.status")).is_ok_and(|l| l.contains(&format!("\tsleep={state}")));
        ui.send("dark");
        ui.wait(|d| sleeps(d, "light"));
        let before = traced_count(&ui, "redraw");
        for _ in 0..10 {
            ui.frame();
        }
        std::thread::sleep(Duration::from_millis(300));
        assert!(sleeps(&ui, "light"), "{}", ui.log());
        assert_eq!(traced_count(&ui, "ra-ask"), 0, "nothing is looked up in the dark");
        assert_eq!(traced_count(&ui, "redraw"), before, "no frame is asked for in the dark");
        ui.send("wake");
        ui.wait(|d| traced_count(d, "redraw") > before);
        ui.wait(|d| {
            d.frame();
            traced_count(d, "ra-ask") == 1
        });
    }

    /// Whatever moves (here a start being prepared, which asks for a frame at every refresh) stands still in the dark, on
    /// every device: a compositor goes on showing frames to a panel whose backlight is off.
    #[test]
    fn nothing_moves_behind_a_dark_screen() {
        let mut ui = Driver::start("dark-moves", true, |tmp, cmd| {
            cmd.env("POCKETUI_BACKLIGHT", tmp.join("no-backlight")).env("POCKETUI_TEST_PREPARE_MS", "2000").env("POCKETUI_TRACE", tmp.join("trace.txt"));
        });
        ui.sees("Game Boy");
        ui.send("a\na");
        ui.wait(|d| std::fs::read_to_string(d.card.tmp.join("trace.txt")).unwrap_or_default().contains("launch preparation begin"));
        let moving = traced_count(&ui, "redraw");
        ui.wait(|d| traced_count(d, "redraw") > moving + 5);
        ui.send("dark");
        ui.wait(|d| std::fs::read_to_string(d.card.tmp.join("ui.status")).is_ok_and(|l| l.contains("\tsleep=light")));
        let dark = traced_count(&ui, "redraw");
        std::thread::sleep(Duration::from_millis(500));
        assert_eq!(traced_count(&ui, "redraw"), dark, "no frame in the dark");
        ui.send("wake");
        ui.wait(|d| traced_count(d, "redraw") > dark);
    }

    #[test]
    fn an_analog_trigger_wakes_the_screen_without_moving_the_shelf() {
        let mut ui = Driver::start("trigger-wake", true, |tmp, cmd| {
            std::fs::write(tmp.join("data/sleep.json"), r#"{"screen_off_secs":0,"sleep_after_min":0,"short_press":"screen_off"}"#).unwrap();
            // No real backlight or suspend backend: only the application input/sleep state is exercised.
            cmd.env("POCKETUI_POWER_KEY", "1").env("POCKETUI_BACKLIGHT", tmp.join("no-backlight"));
        });
        let clockless = |t: String| t.lines().filter(|l| !(l.len() == 5 && l.as_bytes()[2] == b':')).collect::<Vec<_>>().join("\n");
        let shelf = clockless(ui.sees("Quick settings"));
        ui.send("power");
        ui.wait(|d| d.log().contains("sleep: power key, screen off"));
        // Extra travel after the waking edge belongs to that same pull, including inside the wake guard.
        ui.send("r2axis");
        ui.wait(|d| d.log().contains("sleep: awake"));
        assert_eq!(clockless(ui.frame()), shelf, "the entire wake pull is swallowed: {}", ui.log());
        assert!(!ui.card.tmp.join("run-game.started").exists());
    }

    /// Settings → Games → Shelf space (`app_crate`), as a player does it: switched on (10 places, the games played last),
    /// a game taken out of the crate for one on the shelf, switched off again; then every game is back on the shelf
    /// and Home has no crate. Fourteen Game Boy games and the Sega CD one: five in the crate.
    #[test]
    fn shelf_space_on_a_swap_and_off_again_puts_every_game_back() {
        let mut d = Driver::start("shelf-space", true, |tmp, cmd| {
            for i in 0..13 {
                std::fs::write(tmp.join(format!("gb/Made-up Puzzle {i:02} (World).gb")), "x").unwrap();
            }
            std::fs::write(tmp.join("data/settings.json"), r#"{"onboarded":true,"seen_version":"9.9.9","motion":"off","art":"off","theme":"shelf"}"#).unwrap();
            cmd.env("POCKETUI_NAV_PROBE", tmp.join("nav.txt"));
        });
        let data = d.card.tmp.join("data");
        let space = |d: &Driver| std::fs::read_to_string(d.card.tmp.join("data/shelf_space.json")).unwrap_or_default();
        // Settings → Games → Shelf space (row 0 of Games, right at the start of game management).
        let to_the_row = |d: &mut Driver| {
            d.send("start");
            d.sees("Layout");
            d.send("r1\nr1\nr1\nr1");
            d.sees("Against the backlog.");
        };
        // Home's entries one by one from the first: the one whose words contain `want`, or None.
        let find_on_home = |d: &mut Driver, want: &str| -> Option<String> {
            let len = Record::of(&nav_record(d)).list.map_or(30, |l| l.1);
            d.send(&"left\n".repeat(len + 2));
            for _ in 0..len {
                let f = d.frame();
                if f.contains(want) {
                    return Some(f);
                }
                d.send("right");
            }
            None
        };
        d.sees("Game Boy");
        to_the_row(&mut d);
        // Right: Off → 10, and the question; the games played last is chosen already.
        d.send("right");
        let ask = d.sees("Which games go on the shelf?");
        assert!(ask.contains("The games I played last") && ask.contains("My favourites") && ask.contains("Cancel"), "{ask}");
        d.send("a");
        d.wait(|d| space(d).contains(r#""limit":10"#));
        // Home: the crate, saying what is in it (B once returns directly from Games to Home).
        d.send("b");
        d.sees("Game Boy");
        assert!(find_on_home(&mut d, "5 games in the crate, the shelf is full").is_some(), "Home's Crate row: {}", d.frame());
        // Into the crate; A on its first game: the shelf is full, so the shelf's game played longest ago makes room.
        d.send("a");
        d.sees("Swap");
        d.send("a");
        d.sees("goes into the crate for");
        let before = space(&d);
        d.send("a");
        d.sees("is on the shelf now");
        let after = space(&d);
        assert_ne!(before, after, "the swap is saved");
        assert_eq!(after.matches(".gb\"").count() + after.matches(".cue\"").count(), 10, "still ten on the shelf: {after}");
        // Off again: every game back on the shelf, Home without the crate, Game Boy's list all fourteen. B from the crate
        // lands on its row.
        d.send("b");
        d.sees("games in the crate");
        to_the_row(&mut d);
        d.send("left");
        d.wait(|d| space(d).contains(r#""limit":null"#));
        d.send("b");
        d.wait_frame(|f| f.contains("Quick settings"));
        assert!(find_on_home(&mut d, "in the crate").is_none(), "Off: no crate on Home");
        find_on_home(&mut d, "Your games").expect("Game Boy on Home");
        d.send("a");
        d.wait(|d| Record::of(&nav_record(d)).list.is_some_and(|l| l.1 == 14));
    }

    /// Shelf space in the Easy look (19.11.2026: Easy listed every game on the card, the crate's too, and counted them all):
    /// only the shelf's games, counted as the shelf's. Three of the fifteen games on the shelf.
    #[test]
    fn easy_shows_only_the_shelf_s_games_with_shelf_space_on() {
        let mut d = Driver::start("shelf-space-easy", true, |tmp, _cmd| {
            for i in 0..13 {
                std::fs::write(tmp.join(format!("gb/Made-up Puzzle {i:02} (World).gb")), "x").unwrap();
            }
            let shelf: Vec<String> = (0..3).map(|i| tmp.join(format!("gb/Made-up Puzzle {i:02} (World).gb")).to_string_lossy().into_owned()).collect();
            std::fs::write(tmp.join("data/shelf_space.json"), serde_json::json!({"limit": 3, "shelf": shelf}).to_string()).unwrap();
            std::fs::write(tmp.join("data/settings.json"), r#"{"onboarded":true,"seen_version":"9.9.9","motion":"off","art":"off","theme":"big"}"#).unwrap();
        });
        let f = d.wait_frame(|f| f.contains(" of ") && f.contains("Game Boy"));
        assert!(f.contains("1 of 3"), "Easy counts the shelf's three games: {f}");
        // Right through the list: it goes round after the third.
        d.send("right\nright\nright");
        let f = d.wait_frame(|f| f.contains("1 of 3"));
        assert!(f.contains("Made-up Puzzle 00"), "back on the first after three: {f}");
    }


    /// Beginner journeys (05.12.2026): what someone new to a handheld really does, on the screens pocket-ui OS runs on
    /// (640x480 H700, the RG CubeXX's 720x720, the Brick's 1024x768, the Mini V2's 1240x1080) and in English, German and
    /// Japanese. Each frame on the way is read like a player reads it: something visible on every page, no text cut short
    /// or run into other text, no hint dropped from the bar that English keeps.
    mod beginner {
        use super::*;

        /// The screens a journey runs on, with the device each stands for.
        const SCREENS: [(&str, &str); 4] = [("640x480", "rg35xx-plus"), ("720x720", "rgcubexx"), ("1024x768", "brick"), ("1240x1080", "miniv2")];

        /// The Driver's command for this screen and language, with the text record (boxes, navigation probe) of every frame.
        fn on_screen(tmp: &Path, cmd: &mut Command, (size, device): (&str, &str), lang: &str) {
            cmd.env("POCKETUI_SNAPSHOT_SIZE", size)
                .env("POCKETUI_DEVICE", device)
                .env("POCKETUI_LANG", lang)
                .env("POCKETUI_TEXT_BOXES", tmp.join("frame.boxes"))
                .env("POCKETUI_NAV_PROBE", tmp.join("frame.nav"))
                .env("POCKETUI_FONTS_DIR", format!("{ROOT}/assets/fonts"));
        }

        /// A card with nothing on it but the system folders.
        fn empty(tmp: &Path) {
            for f in ["gb/Tobu Tobu Girl (World).gb", "segacd/Pocket CD Demo (USA).cue", "segacd/Pocket CD Demo (USA).bin"] {
                std::fs::remove_file(tmp.join(f)).unwrap();
            }
        }

        fn dump(ui: &mut Driver, step: &str) -> String {
            let f = ui.frame();
            let boxes = std::fs::read_to_string(ui.card.tmp.join("frame.boxes")).unwrap_or_default();
            let hints: Vec<String> = std::fs::read_to_string(ui.card.tmp.join("frame.nav")).unwrap_or_default().lines().filter(|l| l.contains("‹nav:hint")).map(str::to_string).collect();
            println!("=== {step}\n{f}\n--- boxes\n{boxes}--- hints {hints:?}");
            f
        }

        /// Settings → Games → Game check, from the shelf (both the tabbed Settings and the older groups).
        fn open_game_check(ui: &mut Driver) -> String {
            ui.send("start");
            ui.wait(|d| {
                d.frame();
                status_of(d).contains("place=settings:")
            });
            let groups = status_of(ui).contains("place=settings:Groups");
            ui.send(if groups { "down\ndown\ndown\ndown\na" } else { "r1\nr1\nr1\nr1" });
            ui.sees("Add games");
            ui.send("down\ndown\ndown\ndown\na");
            ui.wait_frame(|f| f.contains("games ready") || f.contains("No games yet") || f.contains("All good"))
        }

        /// A zip holding one file, made by python3's zipfile (the tests need python3 already).
        fn zip(path: &Path, inner: &str) {
            let out = Command::new("python3")
                .args(["-I", "-c", "import sys, zipfile\nwith zipfile.ZipFile(sys.argv[1], 'w', zipfile.ZIP_DEFLATED) as z: z.writestr(sys.argv[2], b'x' * 32768)"])
                .arg(path).arg(inner).output().unwrap();
            assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        }

        /// A beginner's card with only packed or misnamed files (a .rar, a typo in the file type, a copy that stopped): no
        /// game is on the shelf, but Home must not look as if the copy never happened. It says files were found that can't
        /// be read and where to look, and Game check names each file with what to do.
        #[test]
        fn a_card_with_only_files_that_cant_be_read_says_so_on_home_and_game_check_names_them() {
            for (place, file, what, todo) in [
                ("gb", "Packed Demo.rar", ".rar", "Unpack it on a computer"),
                ("gb", "Typo Demo.gbb", "Typo in the file type", "Rename it to Typo Demo.gb"),
                ("gb", "Half Demo.gb.part", "not copied to the end", ""),
                // Straight into roms, next to the system folders.
                ("", "Root Demo.gb", "not in a system's folder", "Move it to"),
            ] {
                let mut ui = Driver::start("beginner-unread", true, |tmp, cmd| {
                    empty(tmp);
                    cmd.env("POCKETUI_TEST_UNREAD", "1");
                    std::fs::write(tmp.join(place).join(file), vec![0u8; 32768]).unwrap();
                });
                // The count of what can't be read comes from a look of its own, after the start.
                ui.sees("No games yet");
                let home = ui.wait_frame(|f| f.contains("couldn't be read"));
                assert!(home.lines().collect::<Vec<_>>().join(" ").contains("Game check"), "{file}: Home says where to look: {home}");
                let check = open_game_check(&mut ui);
                assert!(check.contains("Wrong folder or file type"), "{file}: {check}");
                ui.send("a");
                ui.sees(file);
                ui.send("a");
                let detail = ui.wait_frame(|f| f.contains(what));
                assert!(detail.lines().collect::<Vec<_>>().join(" ").contains(todo), "{file}: the detail says what to do: {detail}");
            }
        }

        /// The same beginner's card: Y on Home's warning goes straight to Game check, and B there comes
        /// back to Home, not into Settings. After B (Look around) the empty shelf still says files can't be read, and Y
        /// opens Game check from there too.
        #[test]
        fn an_empty_home_with_unreadable_files_opens_game_check_with_y_and_keeps_the_warning_after_look_around() {
            let mut ui = Driver::start("beginner-unread-y", true, |tmp, cmd| {
                empty(tmp);
                cmd.env("POCKETUI_TEST_UNREAD", "1");
                std::fs::write(tmp.join("gb/Packed Demo.rar"), vec![0u8; 32768]).unwrap();
            });
            ui.sees("No games yet");
            ui.wait_frame(|f| f.contains("couldn't be read"));
            ui.send("y");
            ui.wait(|d| { d.frame(); place_of(d) == "settings:GameCheck" });
            ui.wait_frame(|f| f.contains("Wrong folder or file type"));
            ui.send("b");
            ui.wait(|d| { d.frame(); !place_of(d).starts_with("settings:") });
            ui.wait_frame(|f| f.contains("Look around"));
            // B: the empty shelf, with the warning still on it.
            ui.send("b");
            let around = ui.wait_frame(|f| f.contains("Show the starter pack"));
            assert!(around.contains("couldn't be read"), "the warning stays after Look around: {around}");
            ui.send("y");
            ui.wait(|d| { d.frame(); place_of(d) == "settings:GameCheck" });
            // B from that check: back to the empty shelf, not into Settings.
            ui.send("b");
            ui.wait(|d| { d.frame(); !place_of(d).starts_with("settings:") });
            ui.wait_frame(|f| f.contains("Show the starter pack"));
        }

        /// The same card with PC streaming on Home: after B the shelf holds its tile, so it is not the
        /// empty shelf with the warning's line; the warning comes up as the shelf's notice, and its A opens Game check.
        #[test]
        fn with_pc_streaming_on_home_the_unread_warning_after_look_around_is_a_notice() {
            let mut ui = Driver::start("beginner-unread-streaming", true, |tmp, cmd| {
                empty(tmp);
                cmd.env("POCKETUI_TEST_UNREAD", "1");
                std::fs::write(tmp.join("gb/Packed Demo.rar"), vec![0u8; 32768]).unwrap();
                let moonlight = tmp.join("moonlight-stub");
                executable(&moonlight, "#!/bin/sh\nexit 0\n");
                cmd.env("POCKETUI_MOONLIGHT", &moonlight);
                std::fs::write(tmp.join("data/settings.json"), r#"{"onboarded":true,"seen_version":"9.9.9","motion":"off","art":"off","streaming_on_home":true}"#).unwrap();
            });
            ui.sees("No games yet");
            ui.wait_frame(|f| f.contains("couldn't be read"));
            ui.send("b");
            let shelf = ui.wait_frame(|f| f.contains("can't be read"));
            assert!(shelf.contains("PC streaming"), "the shelf holds the streaming tile: {shelf}");
            ui.send("a");
            ui.wait(|d| { d.frame(); place_of(d) == "settings:GameCheck" });
            ui.wait_frame(|f| f.contains("Wrong folder or file type"));
            // B: back to the shelf the notice was on, not into Settings.
            ui.send("b");
            ui.wait(|d| { d.frame(); !place_of(d).starts_with("settings:") });
            ui.wait_frame(|f| f.contains("PC streaming"));
        }

        /// Games copied the way a beginner does: the folder named in capitals, with a space after it, as the console's
        /// whole name, and a game zipped. Each is on the shelf under its console without a word;
        /// a Sega CD game without its BIOS is named in Game check with the file it needs.
        #[test]
        fn games_in_misnamed_folders_and_zips_are_on_the_shelf() {
            let mut ui = Driver::start("beginner-folders", true, |tmp, _| {
                empty(tmp);
                let cfg = tmp.join("es_systems.cfg");
                add_system(tmp, "gba", "Game Boy Advance", ".gba .zip .7z", &[]);
                for (folder, game) in [("GBA", "Upper Demo.gba"), ("gba ", "Space Demo.gba"), ("Gameboy Advance", "Name Demo.gba")] {
                    std::fs::create_dir_all(tmp.join(folder)).unwrap();
                    // Not all zeros: Game check calls such a file empty.
                    std::fs::write(tmp.join(folder).join(game), vec![b'x'; 32768]).unwrap();
                }
                zip(&tmp.join("gb/Zipped Demo.zip"), "Zipped Demo.gb");
                std::fs::write(tmp.join("segacd/Pocket CD Demo (USA).cue"), "FILE \"Pocket CD Demo (USA).bin\" BINARY\n  TRACK 01 MODE1/2352\n    INDEX 01 00:00:00\n").unwrap();
                std::fs::write(tmp.join("segacd/Pocket CD Demo (USA).bin"), vec![0u8; 32768]).unwrap();
            });
            // Each folder's games under Game Boy Advance on the shelf.
            ui.sees("Game Boy");
            ui.send("right");
            let gba = ui.wait_frame(|f| f.contains("Game Boy Advance"));
            assert!(gba.contains("3 games"), "the three folders' games are one console's: {gba}");
            // Every game counted, none of the folders taken for a stray one; only the disc waits for its BIOS.
            let check = open_game_check(&mut ui);
            assert!(check.contains("4 of 5 games ready") && check.contains("BIOS files"), "{check}");
            assert!(!check.contains("Wrong folder or file type") && !check.contains("Zips that won't start"), "{check}");
            ui.send("a");
            ui.sees("Sega CD");
            ui.send("a");
            let bios = ui.wait_frame(|f| f.contains("bios_CD_U.bin"));
            assert!(bios.contains("bios"), "the BIOS detail names the file and the folder: {bios}");
        }

        /// No network at all: `ip` finds no address and `curl` can't connect (the build host's own network never counts).
        fn offline(tmp: &Path, cmd: &mut Command) {
            let bin = tmp.join("offline-bin");
            std::fs::create_dir_all(&bin).unwrap();
            executable(&bin.join("ip"), "#!/bin/sh\nexit 0\n");
            executable(&bin.join("nmcli"), "#!/bin/sh\nexit 1\n");
            executable(&bin.join("curl"), "#!/bin/sh\nprintf 'called\\n' >> \"$0.calls\"\nexit 7\n");
            cmd.env("PATH", format!("{}:{}", bin.display(), std::env::var("PATH").unwrap_or_default()));
        }

        /// Down until the selected row starts with `name` (at most 20 presses): the page's rows as the player meets them.
        fn to_row(ui: &mut Driver, name: &str) {
            for _ in 0..20 {
                if focused_in(&nav_record(ui)).is_some_and(|f| f.starts_with(name)) {
                    return;
                }
                ui.send("down");
            }
            panic!("no row {name:?}: {}", ui.frame());
        }

        /// ScreenScraper switched on with no Wi-Fi (Settings › Games › Box art & downloads): the page says Wi-Fi comes
        /// first, the switch is kept, nothing is sent and nothing hangs: the page still answers B.
        #[test]
        fn screenscraper_switched_on_offline_says_wifi_comes_first_and_never_hangs() {
            let mut ui = Driver::start("beginner-ss-offline", true, |tmp, cmd| {
                offline(tmp, cmd);
                cmd.env("POCKETUI_SCREENSCRAPER_ROW", "1").env("POCKETUI_NAV_PROBE", tmp.join("frame.nav"));
            });
            ui.sees("Game Boy");
            ui.send("start");
            ui.wait(|d| {
                d.frame();
                status_of(d).contains("place=settings:")
            });
            let groups = status_of(&ui).contains("place=settings:Groups");
            ui.send(if groups { "down\ndown\ndown\ndown\na" } else { "r1\nr1\nr1\nr1" });
            ui.sees("Add games");
            to_row(&mut ui, "Box art & downloads");
            ui.send("a");
            ui.sees("ScreenScraper");
            to_row(&mut ui, "ScreenScraper");
            ui.send("a");
            // On: the hint bar offers the sign-in (X), which Off has no use for.
            let on = ui.wait_frame(|f| f.contains("X\nSign in"));
            assert!(on.contains("Connect to Wi-Fi first to use these."), "On without a network: the page says Wi-Fi comes first: {on}");
            ui.wait(|d| settings_json(d)["screenscraper"] == true);
            assert!(!ui.card.tmp.join("offline-bin/curl.calls").exists(), "nothing is asked offline");
            ui.send("b");
            ui.wait_frame(|f| !f.contains("Sign in") && !f.contains("Real spines"));
        }

        /// The Updates page on a handheld with Wi-Fi, not connected: Check says there is no Wi-Fi connection, not only that
        /// the card has no update file (a beginner with Wi-Fi off was told only about a file on the card).
        #[test]
        fn updates_without_wifi_say_why_and_offer_the_card() {
            let mut ui = Driver::start("beginner-update-offline", true, |tmp, cmd| {
                offline(tmp, cmd);
                cmd.env("POCKETUI_DEVICE", "rg35xx-plus").env("POCKETUI_CARD_PLACES", tmp.join("update-card"));
            });
            ui.sees("Game Boy");
            ui.send("start");
            ui.wait(|d| {
                d.frame();
                status_of(d).contains("place=settings:")
            });
            let groups = status_of(&ui).contains("place=settings:Groups");
            ui.send(if groups { "down\ndown\ndown\ndown\ndown\na" } else { "l1\nl1\nl1" });
            ui.sees("Updates");
            ui.send("a");
            // Offline, the check looks on the card next (`UpdateAction::Check`); with nothing there the page says why
            // nothing was checked online and both ways on: Wi-Fi, or the update file on the card.
            let page = ui.wait_frame(|f| f.contains("update file") && !f.contains("Checking for updates"));
            let flat = page.lines().collect::<Vec<_>>().join(" ");
            assert!(flat.contains("Wi-Fi") && flat.contains("Look on the card") && flat.contains("pocketui.xyz/install"), "the way on without Wi-Fi: {page}");
        }

        /// Desk charge mode with the factory times (Screen off and the clock both after two minutes, here six seconds):
        /// a full battery on the cable shows the clock and keeps it, a pulled cable brings the shelf back with the screen
        /// off only after its usual time, a press or a tap wakes the shelf, and the lid still darkens the screen.
        #[test]
        fn the_desk_clock_stays_while_a_full_handheld_is_on_the_cable() {
            fn cable(tmp: &Path, plugged: bool) {
                std::fs::write(tmp.join("power/usb/online"), if plugged { "1\n" } else { "0\n" }).unwrap();
                std::fs::write(tmp.join("power/battery/status"), if plugged { "Full\n" } else { "Discharging\n" }).unwrap();
            }
            const CLOCK: &str = "FULL \u{b7} 100%";
            let mut ui = Driver::start("beginner-desk-clock", true, |tmp, cmd| {
                std::fs::write(tmp.join("data/settings.json"), r#"{"onboarded":true,"seen_version":"9.9.9","theme":"shelf","motion":"off","art":"off","extras":{"desk_charge_mode":true}}"#).unwrap();
                for dir in ["power/battery", "power/usb", "backlight"] {
                    std::fs::create_dir_all(tmp.join(dir)).unwrap();
                }
                for (file, value) in [("power/battery/capacity", "100"), ("power/battery/type", "Battery"), ("power/usb/type", "USB"), ("backlight/brightness", "100"), ("backlight/max_brightness", "100")] {
                    std::fs::write(tmp.join(file), format!("{value}\n")).unwrap();
                }
                cable(tmp, true);
                cmd.env("POCKETUI_BATTERY", tmp.join("power/battery"))
                    .env("POCKETUI_BACKLIGHT", tmp.join("backlight"))
                    .env("POCKETUI_POWER_KEY", "1")
                    .env("POCKETUI_SLEEP_MINUTE_SECS", "3");
            });
            let light = |d: &Driver| std::fs::read_to_string(d.card.tmp.join("backlight/brightness")).unwrap_or_default().trim().to_string();
            let idle = Duration::from_secs(6);
            ui.sees(CLOCK);
            std::thread::sleep(idle * 2);
            assert_eq!(light(&ui), "100", "the screen stays on under the clock: {}", ui.log());
            assert!(ui.frame().contains(CLOCK), "the clock stays");
            cable(&ui.card.tmp, false);
            ui.sees("Game Boy");
            assert_eq!(light(&ui), "100", "pulling the cable does not darken the screen at once: {}", ui.log());
            ui.wait(|d| light(d) == "0");
            // Plugged in again and woken by a press: the clock comes back, and the next press only wakes the shelf.
            cable(&ui.card.tmp, true);
            ui.send("a");
            ui.wait(|d| light(d) == "100");
            ui.sees(CLOCK);
            ui.send("a");
            ui.sees("Game Boy");
            ui.sees(CLOCK);
            // A tap wakes the shelf and the cable goes at once: the screen off counts from the tap. The wait is longer
            // than the battery's next reading (3 s) and shorter than the idle time.
            ui.send("tap 0.5 0.5");
            ui.sees("Game Boy");
            cable(&ui.card.tmp, false);
            std::thread::sleep(idle * 2 / 3);
            assert_eq!(light(&ui), "100", "the tap starts the idle time anew: {}", ui.log());
            cable(&ui.card.tmp, true);
            ui.sees(CLOCK);
            ui.send("tlid closed");
            ui.wait(|d| light(d) == "0");
            std::thread::sleep(idle);
            assert_eq!(light(&ui), "0", "a closed lid stays dark on the cable: {}", ui.log());
        }

        /// An update offered at 15 % battery, not on the charger: Install asks first and says to plug in the charger.
        #[test]
        fn an_update_at_low_battery_says_to_plug_in_the_charger_first() {
            let mut ui = Driver::start("beginner-update-battery", true, |tmp, cmd| {
                let battery = tmp.join("power/battery");
                std::fs::create_dir_all(&battery).unwrap();
                for (file, value) in [("capacity", "15"), ("status", "Discharging"), ("present", "1"), ("type", "Battery")] {
                    std::fs::write(battery.join(file), format!("{value}\n")).unwrap();
                }
                cmd.env("POCKETUI_BATTERY", &battery).env("POCKETUI_UPDATE_HINT", "99.0.0");
            });
            ui.sees("pocket-ui 99.0.0 is ready");
            ui.send("a");
            ui.sees("Install pocket-ui 99.0.0");
            ui.send("a");
            let ask = ui.sees("Install now");
            let flat = ask.lines().collect::<Vec<_>>().join(" ");
            assert!(flat.contains("15%") && flat.contains("charger"), "the battery and the charger are said before the install: {ask}");
        }

        /// Power off while the first game runs (the power menu over the game, Power off twice): the game is asked to quit
        /// (it saves on the way) before the handheld switches off, once, and a note says which game was playing. The next
        /// start opens that game again by itself, so "where was I?" needs no press.
        #[test]
        fn power_off_while_the_first_game_runs_quits_it_first_and_the_next_start_resumes_it() {
            let mut ui = Driver::new("beginner-power-in-game", true);
            ui.sees("Game Boy");
            ui.send("a\na");
            ui.wait(|d| matches!(std::fs::read_to_string(d.card.tmp.join("run-game.started")).as_deref(), Ok("started\n")));
            ui.send("powermenu");
            ui.sees("Power off");
            ui.send("down\ndown\na\na");
            let power = ui.written("power.log");
            assert_eq!(
                std::fs::read_to_string(ui.card.tmp.join("power.quit-before")).ok().as_deref(),
                Some("yes\n"),
                "the game had already quit before poweroff was invoked (checked before the 0.2 s write delay): {}",
                ui.log()
            );
            assert!(ui.card.tmp.join("run-game.quit").exists(), "the game was asked to quit before the power went: {}", ui.log());
            assert_eq!(power, "poweroff\n", "switched off once");
            let note = std::fs::read_to_string(ui.card.tmp.join("data/resume.json")).expect("the note of the game that was playing");
            assert!(note.contains("Tobu Tobu Girl"), "{note}");
            // The next start: the same note on a fresh card (its own game file), and the game opens with no press.
            let mut next = Driver::start("beginner-power-next", true, |tmp, _| {
                let moved = note.replace(&ui.card.tmp.display().to_string(), &tmp.display().to_string());
                std::fs::write(tmp.join("data/resume.json"), moved).unwrap();
            });
            next.wait(|d| matches!(std::fs::read_to_string(d.card.tmp.join("run-game.started")).as_deref(), Ok("started\n")));
            assert!(next.log().contains("Tobu Tobu Girl"), "{}", next.log());
        }

        /// Pictures of the pages these journeys changed, for a look by eye: `BEGINNER_SHOTS=<dir>` (dark and light, the
        /// smallest screen in English, German and Japanese, and the Brick's in English).
        #[test]
        #[ignore = "pictures for review: BEGINNER_SHOTS=<dir>"]
        fn beginner_shots_for_review() {
            let Some(dir) = std::env::var_os("BEGINNER_SHOTS").map(PathBuf::from) else { return };
            std::fs::create_dir_all(&dir).unwrap();
            let runs = [(SCREENS[0], "en"), (SCREENS[0], "de"), (SCREENS[0], "ja"), (SCREENS[2], "en")];
            for ((screen, code), appearance) in runs.iter().flat_map(|r| [(r, "dark"), (r, "light")]) {
                let settings = format!(r#"{{"onboarded":true,"seen_version":"9.9.9","motion":"off","art":"off","appearance":"{appearance}"}}"#);
                let name = format!("{}-{code}-{appearance}", screen.0);
                let mut home = Driver::start("beginner-shot-home", true, |tmp, cmd| {
                    empty(tmp);
                    std::fs::write(tmp.join("data/settings.json"), &settings).unwrap();
                    std::fs::write(tmp.join("gb/Packed Demo.rar"), vec![b'x'; 32768]).unwrap();
                    on_screen(tmp, cmd, *screen, code);
                    cmd.env("POCKETUI_TEST_UNREAD", "1");
                });
                let line = pocket_ui::i18n::tr_in(lang_of(code), "Some game files couldn't be read. Press Y to see why in Game check.");
                // Its first letters: the line is wrapped on the page.
                let first: String = line.chars().take(4).collect();
                home.wait_frame(|f| f.lines().any(|l| l.starts_with(&first)));
                std::fs::copy(home.card.tmp.join("frame.png"), dir.join(format!("home-unread-{name}.png"))).unwrap();
                let mut updates = Driver::start("beginner-shot-updates", true, |tmp, cmd| {
                    std::fs::write(tmp.join("data/settings.json"), &settings).unwrap();
                    offline(tmp, cmd);
                    on_screen(tmp, cmd, *screen, code);
                    cmd.env("POCKETUI_CARD_PLACES", tmp.join("update-card"));
                });
                updates.wait(|d| { d.frame(); place_of(d).starts_with("shelf") });
                updates.send("start");
                updates.wait(|d| { d.frame(); place_of(d).starts_with("settings:") });
                let groups = place_of(&updates).contains("Groups");
                updates.send(if groups { "down\ndown\ndown\ndown\ndown\na" } else { "l1\nl1\nl1" });
                // Its Updates row; opening the page checks, offline it looks on the card next.
                updates.send("a");
                updates.wait_frame(|f| f.contains("pocketui.xyz/install"));
                std::fs::copy(updates.card.tmp.join("frame.png"), dir.join(format!("updates-offline-{name}.png"))).unwrap();
            }
        }

        /// One page of a journey as a player met it: where the UI was, its words, its hints and what can't be read.
        struct Page {
            at: String,
            words: String,
            hints: usize,
            faults: Vec<String>,
        }

        /// The frame now, read like a player reads it (`POCKETUI_TEXT_BOXES` of `on_screen`): text cut at an edge (E),
        /// into other text (O), run together (T), a word broken inside (W), half off the picture (V).
        fn page(ui: &mut Driver) -> Page {
            let words = ui.frame();
            let boxes = std::fs::read_to_string(ui.card.tmp.join("frame.boxes")).unwrap_or_default();
            let faults = boxes.lines().filter(|l| l.starts_with(['E', 'O', 'V', 'W', 'T'])).map(str::to_string).collect();
            let nav = std::fs::read_to_string(ui.card.tmp.join("frame.nav")).unwrap_or_default();
            let hints = nav.lines().filter(|l| l.contains("‹nav:hint›")).count();
            let at = place_of(ui);
            Page { at, words, hints, faults }
        }

        /// Where the UI is now, as the status file says it (`place=setup:wifi`).
        fn place_of(ui: &Driver) -> String {
            status_of(ui).split(['\t', '\n']).find_map(|f| f.strip_prefix("place=")).unwrap_or_default().to_string()
        }

        /// The screens of the journeys, and Android's Handheld view on the Mini V2's screen.
        fn screens() -> Vec<((&'static str, &'static str), bool)> {
            SCREENS.iter().map(|s| (*s, false)).chain([(("1240x1080", "miniv2"), true)]).collect()
        }

        fn lang_of(code: &str) -> pocket_ui::i18n::Lang {
            pocket_ui::i18n::Lang::from_locale(code)
        }

        /// A first start on an empty card, as a beginner walks it: the welcome, Wi-Fi left offline, "Add your games"
        /// (which says where games go), "I'll add games later", the look and how cozy, then Home. Home is never an empty
        /// gap: it says there are no games yet and offers Add games. On every screen and in English, German and
        /// Japanese, no page has text cut short or run into other text, and German and Japanese keep every hint English shows.
        #[test]
        fn a_first_start_on_an_empty_card_says_where_games_go_on_every_screen_and_language() {
            let mut failed = Vec::new();
            for (screen, android) in screens() {
                let mut english: Vec<(String, usize)> = Vec::new();
                for code in ["en", "de", "ja"] {
                    let lang = lang_of(code);
                    let t = |s: &str| pocket_ui::i18n::tr_in(lang, s);
                    let name = format!("{}{} {code}", screen.0, if android { " Android" } else { "" });
                    let mut ui = Driver::start("beginner-empty", false, |tmp, cmd| {
                        empty(tmp);
                        offline(tmp, cmd);
                        on_screen(tmp, cmd, screen, code);
                        if android {
                            cmd.env("POCKETUI_ANDROID_PROFILE", "1");
                        }
                    });
                    let mut walked: Vec<Page> = Vec::new();
                    // The welcome: its language row and its first button.
                    ui.wait(|d| { d.frame(); place_of(d) == "setup:welcome" });
                    walked.push(page(&mut ui));
                    ui.send("a");
                    // Wi-Fi (not on Android, which owns its Wi-Fi), left by its last row.
                    if !android {
                        ui.wait(|d| { d.frame(); place_of(d) == "setup:wifi" });
                        walked.push(page(&mut ui));
                        ui.send("down\n".repeat(20).trim_end());
                        let offline = t("Continue offline");
                        ui.wait(|d| focused_in(&nav_record(d)).is_some_and(|f| f == offline));
                        ui.send("a");
                    }
                    // The time zone's card when the zone isn't sure (its first row keeps or takes it), then "Add your
                    // games": what to do with games, said before anything is asked.
                    // The card takes A once its zone has loaded (A is ignored before); a country's list of zones has no
                    // "keep": B goes back to Wi-Fi, and Continue goes on (asked once).
                    ui.wait(|d| { d.frame(); let at = place_of(d); at.starts_with("setup:zone") || at == "setup:your games" });
                    let mut zone_seen = false;
                    for _ in 0..50 {
                        let at = place_of(&ui);
                        if at == "setup:your games" {
                            break;
                        }
                        if !zone_seen && at.starts_with("setup:zone") {
                            walked.push(page(&mut ui));
                            zone_seen = true;
                        }
                        match at.as_str() {
                            "setup:zone" => ui.send("a"),
                            "setup:wifi" => {
                                ui.send("down\n".repeat(20).trim_end());
                                let offline = t("Continue offline");
                                ui.wait(|d| focused_in(&nav_record(d)).is_some_and(|f| f == offline));
                                ui.send("a");
                            }
                            z if z.starts_with("setup:zone") => ui.send("b"),
                            _ => {}
                        }
                        std::thread::sleep(Duration::from_millis(100));
                        ui.frame();
                    }
                    // The zone's page shows in every language's walk or in none (the same made-up zone), so the walks
                    // stay alike for the hint check.
                    ui.wait_frame(|f| f.contains(&t("Add your games")));
                    walked.push(page(&mut ui));
                    // "I'll add games later" is the row under "Add games…".
                    let later = t("I'll add games later");
                    let mut found = false;
                    for _ in 0..6 {
                        if focused_in(&nav_record(&mut ui)).is_some_and(|f| f == later) {
                            found = true;
                            break;
                        }
                        ui.send("down");
                    }
                    if !found {
                        failed.push(format!("{name}: no row {later:?} on Add your games: {}", ui.frame()));
                        continue;
                    }
                    ui.send("a");
                    // The look, then how cozy: A on each takes what is offered; each press waits for the next page.
                    for _ in 0..5 {
                        let mut at = String::new();
                        ui.wait(|d| { d.frame(); at = place_of(d); at != "setup:your games" });
                        if !at.starts_with("setup:") {
                            break;
                        }
                        walked.push(page(&mut ui));
                        ui.send("a");
                        ui.wait(|d| { d.frame(); place_of(d) != at });
                    }
                    let home = ui.wait_frame(|f| f.contains(&t("No games yet")));
                    walked.push(page(&mut ui));
                    if !home.contains(&t("Add games")) {
                        failed.push(format!("{name}: the empty Home offers no Add games: {home}"));
                    }
                    for (i, p) in walked.iter().enumerate() {
                        if !p.faults.is_empty() {
                            failed.push(format!("{name}: page {i} ({}): {:?}", p.at, p.faults));
                        }
                        if p.words.lines().filter(|l| !l.trim().is_empty()).count() < 3 {
                            failed.push(format!("{name}: page {i} ({}) shows almost nothing: {:?}", p.at, p.words));
                        }
                    }
                    // The walks compared without the time zone's page: whether it shows depends on how fast the zone's
                    // guess comes from its thread (a slow first start opens the step, which takes a clear answer by itself,
                    // `Setup::leave_wifi`), not on the language (05.12.2026: only the very first walk, 640x480 English, had
                    // it). Where it shows it is checked above like every page.
                    let hints: Vec<(String, usize)> = walked.iter().filter(|p| !p.at.starts_with("setup:zone")).map(|p| (p.at.clone(), p.hints)).collect();
                    if code == "en" {
                        english = hints;
                    } else if hints.len() == english.len() {
                        for ((at, n), (_, en)) in hints.iter().zip(&english) {
                            if n < en {
                                failed.push(format!("{name}: {at}: {n} hints where English shows {en}"));
                            }
                        }
                    } else {
                        failed.push(format!("{name}: another walk than English's: {hints:?} vs {english:?}"));
                    }
                    println!("{name}: {:?}", walked.iter().map(|p| (&p.at, p.hints)).collect::<Vec<_>>());
                }
            }
            assert!(failed.is_empty(), "{}", failed.join("\n"));
        }
    }

    /// End-to-end key-to-screen routing per handheld family: loads the verified input descriptors from
    /// `tests/fixtures/input/*.json`, decodes each family's physical evdev / Android keycodes through the real
    /// production decoder (`Decoder::with_caps_for_device` / `pad::android::button`), and proves the live `pocket-ui`
    /// binary opens the exact expected screens (Quick Settings, Search on SELECT tap, Recent games on SELECT hold,
    /// Power menu on POWER hold, and Pause menu in-game).
    #[test]
    fn per_device_physical_keys_open_the_right_screens() {
        use evdev::InputEvent;
        use pocket_ui::pad::{decode::Decoder, Button, PadEvent};

        #[derive(serde::Deserialize)]
        struct InputFixture {
            nodes: Vec<InputNode>,
        }
        #[derive(serde::Deserialize)]
        struct InputId {
            bustype: u16,
            vendor: u16,
            product: u16,
            version: u16,
        }
        #[derive(serde::Deserialize)]
        struct InputNode {
            name: String,
            id: InputId,
            keys: Vec<u16>,
            abs: Vec<[i32; 6]>,
        }
        #[derive(serde::Deserialize)]
        struct AndroidFixture {
            expected_keys: Vec<AndroidKey>,
        }
        #[derive(serde::Deserialize)]
        struct AndroidKey {
            keycode: i32,
        }

        fn ev_at(ms: u64, kind: u16, code: u16, value: i32) -> InputEvent {
            let d = Duration::from_millis(1_000_000 + ms);
            InputEvent::from(libc::input_event {
                time: libc::timeval { tv_sec: d.as_secs() as _, tv_usec: d.subsec_micros() as _ },
                type_: kind,
                code,
                value,
            })
        }

        fn send_pad_events(ui: &mut Driver, events: &[PadEvent]) {
            for e in events {
                let PadEvent::Button { button, pressed, .. } = *e else { continue };
                let state = if pressed { "down" } else { "up" };
                let cmd = match button {
                    Button::Mode => format!("tbtn 0 home {state}"),
                    Button::Select => format!("tbtn 0 select {state}"),
                    Button::Start => format!("tbtn 0 start {state}"),
                    Button::Power => if pressed { "powerdown".into() } else { "powerup".into() },
                    _ => continue,
                };
                ui.send(&cmd);
            }
        }

        struct Family {
            label: &'static str,
            fixture: &'static str,
            device: Option<&'static str>,
            host: Option<&'static str>,
            android: bool,
            home_code: i32,
            select_code: i32,
            select_guide_echo: Option<u16>,
            power_code: Option<u16>,
            non_mode_check: Option<u16>,
        }

        #[allow(unused_mut)]
        let mut families = vec![
            Family {
                label: "r36s-rk3326",
                fixture: "r36s-rk3326.json",
                device: Some("r36s"),
                host: None,
                android: false,
                home_code: 316,
                select_code: 314,
                select_guide_echo: None,
                power_code: Some(116),
                non_mode_check: None,
            },
            Family {
                label: "rk3566-rgb30",
                fixture: "rk3566-rgb30.json",
                device: Some("rgb30"),
                host: None,
                android: false,
                // On RGB30, right-stick click (318) is HOME and InputPlumber echoes BTN_MODE (316) behind SELECT (314).
                home_code: 318,
                select_code: 314,
                select_guide_echo: Some(316),
                power_code: Some(116),
                non_mode_check: None,
            },
            Family {
                label: "trimui-smart-pro",
                fixture: "trimui-smart-pro.json",
                device: Some("smartpro"),
                host: None,
                android: false,
                home_code: 316,
                select_code: 314,
                select_guide_echo: None,
                power_code: Some(116),
                // On Smart Pro, 317 (L3) must remain a stick click, never F1 or HOME.
                non_mode_check: Some(317),
            },
            Family {
                label: "rg-cubexx",
                fixture: "rg-cubexx.json",
                device: Some("rgcubexx"),
                host: None,
                android: false,
                home_code: 316,
                select_code: 314,
                select_guide_echo: None,
                power_code: Some(116),
                non_mode_check: None,
            },
            Family {
                label: "rg-rotate",
                fixture: "rg-rotate.json",
                device: Some("rgrotate"),
                host: None,
                android: false,
                home_code: 316,
                select_code: 314,
                select_guide_echo: None,
                power_code: Some(116),
                non_mode_check: None,
            },
            Family {
                label: "android-pad",
                fixture: "android-pad.json",
                device: None,
                host: None,
                android: true,
                home_code: 110,
                select_code: 109,
                select_guide_echo: None,
                power_code: None,
                non_mode_check: None,
            },
        ];
        #[cfg(feature = "brick")]
        families.push(Family {
            label: "r36s-darkos",
            fixture: "r36s-darkos.json",
            device: Some("darkos-r36s"),
            host: Some("darkos"),
            android: false,
            home_code: 708,
            select_code: 704,
            select_guide_echo: None,
            power_code: Some(116),
            non_mode_check: None,
        });

        for fam in families {
            let path = PathBuf::from(format!("{ROOT}/tests/fixtures/input/{}", fam.fixture));
            let raw = std::fs::read(&path).unwrap_or_else(|e| panic!("read {}: {e}", path.display()));
            let model = fam.device.and_then(|k| pocket_ui::device::from_override(k).model);

            let (mut pad_dec, mut pwr_dec) = if fam.android {
                let af: AndroidFixture = serde_json::from_slice(&raw).unwrap();
                assert!(af.expected_keys.iter().any(|k| k.keycode == fam.home_code), "{}: missing home keycode", fam.label);
                assert!(af.expected_keys.iter().any(|k| k.keycode == fam.select_code), "{}: missing select keycode", fam.label);
                (None, None)
            } else {
                let f: InputFixture = serde_json::from_slice(&raw).unwrap();
                let pad_node = f.nodes.iter().find(|n| n.keys.contains(&(fam.home_code as u16)))
                    .unwrap_or_else(|| panic!("{}: no node advertises home code {}", fam.label, fam.home_code));
                assert!(pad_node.keys.contains(&(fam.select_code as u16)), "{}: pad node missing select code {}", fam.label, fam.select_code);
                let pad = Decoder::with_caps_for_device(
                    (pad_node.id.bustype, pad_node.id.vendor, pad_node.id.product, pad_node.id.version),
                    &pad_node.name,
                    pad_node.keys.clone(),
                    pad_node.abs.iter().map(|a| (a[0] as u16, a[1], a[2])).collect(),
                    false,
                    model,
                );
                let pwr = fam.power_code.map(|code| {
                    let pnode = f.nodes.iter().find(|n| n.keys.contains(&code))
                        .unwrap_or_else(|| panic!("{}: no node advertises power code {code}", fam.label));
                    Decoder::with_caps_for_device(
                        (pnode.id.bustype, pnode.id.vendor, pnode.id.product, pnode.id.version),
                        &pnode.name,
                        pnode.keys.clone(),
                        pnode.abs.iter().map(|a| (a[0] as u16, a[1], a[2])).collect(),
                        false,
                        model,
                    )
                });
                (Some(pad), pwr)
            };

            let decode_android = |code: i32, pressed: bool| -> Vec<PadEvent> {
                let button = match code {
                    110 => Some(Button::Mode),
                    other => pocket_ui::pad::android::button(other),
                };
                button.map(|button| PadEvent::Button { source: 0, button, pressed }).into_iter().collect()
            };

            let mut ui = Driver::start(&format!("keys-{}", fam.label), true, |tmp, cmd| {
                std::fs::write(
                    tmp.join("data/settings.json"),
                    r#"{"onboarded":true,"seen_version":"9.9.9","motion":"off","art":"off","theme":"split"}"#,
                )
                .unwrap();
                std::fs::write(tmp.join("data/curator.json"), r#"{"lens":false}"#).unwrap();
                cmd.env("POCKETUI_POWER_KEY", "1")
                    .env("POCKETUI_BACKLIGHT", tmp.join("no-backlight"));
                if let Some(dev) = fam.device {
                    cmd.env("POCKETUI_DEVICE", dev);
                }
                if let Some(host) = fam.host {
                    cmd.env("POCKETUI_HOST", host);
                }
                if fam.android {
                    cmd.env("POCKETUI_ANDROID_PROFILE", "1");
                }
            });
            ui.sees("Game Boy");
            let mut ts = 100u64;

            // Optional guard: a stick-click code on TrimUI Smart Pro must decode to L3, never Mode/F1.
            if let Some(code) = fam.non_mode_check {
                let dec = pad_dec.as_mut().unwrap();
                let mut evs = dec.event(0, ev_at(ts, 1, code, 1));
                ts += 50;
                evs.extend(dec.event(0, ev_at(ts, 1, code, 0)));
                ts += 200;
                assert!(
                    evs.iter().any(|e| matches!(e, PadEvent::Button { button: Button::L3, pressed: true, .. }))
                        && evs.iter().all(|e| matches!(e, PadEvent::Button { button: Button::L3, .. })),
                    "{}: code {code} must stay L3, got {evs:?}",
                    fam.label
                );
            }

            // 1. Physical MENU / FN / R3 / MODE key on the shelf opens Quick Settings.
            let home_events = if fam.android {
                [decode_android(fam.home_code, true), decode_android(fam.home_code, false)].concat()
            } else {
                let dec = pad_dec.as_mut().unwrap();
                let mut v = dec.event(0, ev_at(ts, 1, fam.home_code as u16, 1));
                ts += 50;
                v.extend(dec.event(0, ev_at(ts, 1, fam.home_code as u16, 0)));
                ts += 250;
                v
            };
            assert!(
                home_events.iter().any(|e| matches!(e, PadEvent::Button { button: Button::Mode, pressed: true, .. })),
                "{}: physical home code {} must decode to Mode, got {home_events:?}",
                fam.label,
                fam.home_code
            );
            send_pad_events(&mut ui, &home_events);
            ui.wait(|d| {
                let f = d.frame();
                status_of(d).contains("cover=quick") && f.contains("Quick settings") && (f.contains("Brightness") || f.contains("Volume"))
            });
            ui.send("b");
            ui.wait(|d| {
                d.frame();
                status_of(d).contains("cover=none")
            });

            // 2. Physical SELECT tap on the shelf opens Search (including RK3566 InputPlumber's echoed BTN_MODE).
            let select_tap = if fam.android {
                [decode_android(fam.select_code, true), decode_android(fam.select_code, false)].concat()
            } else {
                let dec = pad_dec.as_mut().unwrap();
                let mut v = dec.event(0, ev_at(ts, 1, fam.select_code as u16, 1));
                if let Some(echo) = fam.select_guide_echo {
                    v.extend(dec.event(0, ev_at(ts + 5, 1, echo, 1)));
                    v.extend(dec.event(0, ev_at(ts + 45, 1, echo, 0)));
                }
                v.extend(dec.event(0, ev_at(ts + 55, 1, fam.select_code as u16, 0)));
                ts += 300;
                v
            };
            assert!(
                !select_tap.iter().any(|e| matches!(e, PadEvent::Button { button: Button::Mode, .. })),
                "{}: SELECT tap must not emit Mode, got {select_tap:?}",
                fam.label
            );
            send_pad_events(&mut ui, &select_tap);
            ui.wait(|d| {
                let f = d.frame();
                status_of(d).contains("place=search") && f.contains("Any game, by its name") && !status_of(d).contains("cover=quick")
            });
            ui.send("b");
            ui.wait(|d| {
                d.frame();
                status_of(d).contains("place=shelf:")
            });

            // 3. Holding physical SELECT on the shelf opens Recent games.
            let select_down = if fam.android {
                decode_android(fam.select_code, true)
            } else {
                let dec = pad_dec.as_mut().unwrap();
                let mut v = dec.event(0, ev_at(ts, 1, fam.select_code as u16, 1));
                if let Some(echo) = fam.select_guide_echo {
                    v.extend(dec.event(0, ev_at(ts + 5, 1, echo, 1)));
                }
                ts += 800;
                v
            };
            send_pad_events(&mut ui, &select_down);
            ui.wait(|d| {
                let f = d.frame();
                status_of(d).contains("place=recent games") && f.contains("Recent games")
            });
            let select_up = if fam.android {
                decode_android(fam.select_code, false)
            } else {
                let dec = pad_dec.as_mut().unwrap();
                let mut v = Vec::new();
                if let Some(echo) = fam.select_guide_echo {
                    v.extend(dec.event(0, ev_at(ts, 1, echo, 0)));
                }
                v.extend(dec.event(0, ev_at(ts + 10, 1, fam.select_code as u16, 0)));
                ts += 300;
                v
            };
            send_pad_events(&mut ui, &select_up);
            ui.send("b");
            ui.wait(|d| {
                d.frame();
                status_of(d).contains("place=shelf:")
            });

            // 4. Holding physical POWER key (116) opens the Power menu on Linux handhelds.
            if let (Some(code), Some(pdec)) = (fam.power_code, pwr_dec.as_mut()) {
                let pdown = pdec.event(1, ev_at(ts, 1, code, 1));
                assert!(pdown.iter().any(|e| matches!(e, PadEvent::Button { button: Button::Power, pressed: true, .. })), "{}: power down", fam.label);
                send_pad_events(&mut ui, &pdown);
                ui.wait(|d| d.log().contains("sleep: power key held, power menu"));
                ui.wait(|d| {
                    let f = d.frame();
                    status_of(d).contains("cover=power") && f.contains("Power off")
                });
                let pup = pdec.event(1, ev_at(ts + 900, 1, code, 0));
                ts += 1200;
                send_pad_events(&mut ui, &pup);
                ui.wait(|d| d.log().contains("LongEnd"));
                ui.send("b");
                ui.wait(|d| {
                    d.frame();
                    status_of(d).contains("cover=none")
                });
            }

            // 5. Physical MENU / FN / R3 / MODE key during a running game opens the Pause menu.
            ui.send("a");
            ui.sees("Tobu Tobu Girl");
            ui.send("a");
            ui.wait(|d| matches!(std::fs::read_to_string(d.card.tmp.join("run-game.started")).as_deref(), Ok("started\n")));
            ui.wait(|d| status_of(d).contains("game=playing"));

            let pause_events = if fam.android {
                [decode_android(fam.home_code, true), decode_android(fam.home_code, false)].concat()
            } else {
                let dec = pad_dec.as_mut().unwrap();
                let mut v = dec.event(0, ev_at(ts, 1, fam.home_code as u16, 1));
                ts += 50;
                v.extend(dec.event(0, ev_at(ts, 1, fam.home_code as u16, 0)));
                v
            };
            send_pad_events(&mut ui, &pause_events);
            ui.wait(|d| {
                let f = d.frame();
                status_of(d).contains("game=paused") && f.contains("Continue")
            });
            // Quit back to shelf cleanly.
            ui.send("up\na");
            ui.wait(|d| d.log().contains("game exited"));
            ui.wait(|d| !status_of(d).contains("game=playing") && !status_of(d).contains("game=paused"));
        }
    }
}

#[test]
fn wifi_timeout_explains_the_next_step_without_nmcli_diagnostics() {
    let card = Card::new("wifi-timeout");
    let text = shot(&card.tmp, card.stub.as_ref(), "setup:wifi-timeout", "large");
    assert!(text.contains("Network timed out. Try again."), "{text}");
    assert!(!text.contains("Timeout expired") && !text.contains("45 seconds") && !text.contains("Error:"), "{text}");
}

/// Large text on a 4:3 screen (960 lines, the Mini V1): the readout panel of Performance & fan keeps clear of the hint bar,
/// the descriptions above it give way (found by `scripts/size-sweep.sh`, 2026-10-29: "Battery draw" ran under the hints).
#[test]
fn performance_readout_stays_above_the_hints_at_large_text_on_960_lines() {
    let card = Card::new("perf-960");
    let boxes = card.tmp.join("perf.boxes");
    let png = card.tmp.join("perf.png");
    std::fs::create_dir_all(card.tmp.join("data")).unwrap();
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_pocket-ui"));
    if let Some(stub) = &card.stub {
        cmd.env("WAYLAND_DISPLAY", &stub.path);
    }
    let out = cmd
        .args(["--snapshot", "perf:2:veryquiet", png.to_str().unwrap()])
        .env("POCKETUI_MOCK", "1")
        .env("POCKETUI_LANG", "en")
        .env("POCKETUI_TEXT_SIZE", "large")
        .env("POCKETUI_SNAPSHOT_SIZE", "1280x960")
        .env("POCKETUI_TEXT_BOXES", &boxes)
        .env("POCKETUI_DATA", card.tmp.join("data"))
        .env("POCKETUI_ES_SYSTEMS", card.tmp.join("es_systems.cfg"))
        .output()
        .unwrap();
    assert!(out.status.success() && png.exists(), "{}", String::from_utf8_lossy(&out.stderr));
    let found = std::fs::read_to_string(boxes).unwrap_or_default();
    assert!(found.trim().is_empty(), "text runs into other text or the hints:\n{found}");
}

/// The visible lines between `from` and `to` (the free slots' numbers between the picture and the note).
fn between<'a>(text: &'a str, from: &str, to: &str) -> Vec<&'a str> {
    text.lines().skip_while(|l| !l.starts_with(from)).skip(1).take_while(|l| !l.starts_with(to)).collect()
}

#[test]
fn save_and_load_show_the_slim_row_and_with_the_setting_the_memory_card() {
    let card = Card::new("save-media");
    // A PlayStation game at Large text: under the picture the slim row of blocks (no words, nothing but the note);
    // Save is on slot 3 and says what it replaces.
    let eight = ["1", "2", "3", "4", "5", "6", "7", "8"];
    let text = card.shot("slot-save:psx", "large");
    assert!(between(&text, "No picture", "Slot 3").is_empty(), "the slim row draws no text: {text}");
    // The save's real time ("today 14:02", "yesterday 23:50"), not "just now"; at Large text the clock may wrap to a line of its own.
    let note = text.replace('\n', " ");
    let when = note.split("Slot 3 · replaces the save from ").nth(1).unwrap_or_default();
    let (day, clock) = when.split_once(' ').unwrap_or_default();
    let clock = clock.split(' ').next().unwrap_or_default();
    assert!(matches!(day, "today" | "yesterday"), "a real time, not \"just now\": {text}");
    assert!(clock.len() == 5 && clock.as_bytes()[2] == b':' && clock.bytes().filter(u8::is_ascii_digit).count() == 4, "{text}");
    assert!(!text.contains("min ago") && !text.contains("just now"), "{text}");
    let boxes = std::fs::read_to_string(card.tmp.join("slot-save-psx.boxes")).unwrap();
    assert!(boxes.is_empty(), "the slim row leaves its room or runs into text: {boxes}");
    // With Memory card in the pause menu: the card beside its eight numbered blocks (slots 1, 3 and 6 show the cover
    // with their number), the same note; a SNES game's Load the cartridge beside its save label.
    let text = card.shot("slot-save:psx:card", "large");
    assert_eq!(between(&text, "No picture", "Slot 3"), eight, "{text}");
    let boxes = std::fs::read_to_string(card.tmp.join("slot-save-psx-card.boxes")).unwrap();
    assert!(boxes.is_empty(), "the memory card leaves its room or runs into text: {boxes}");
    let text = card.shot("slot-load:snes:card", "normal");
    assert_eq!(between(&text, "No picture", "Slot 3"), eight, "{text}");
    // An empty slot on a game without a cover.
    let text = card.shot("slot-empty:gba:nocover", "large");
    assert!(text.contains("No save in slot 4 yet"), "{text}");
}

#[test]
fn the_info_page_says_how_many_slots_hold_a_save_and_says_so_when_none_do() {
    let card = Card::new("card-saves");
    let text = card.shot("info:split:gb:tobu:saves", "large");
    assert!(text.contains("Save slots") && text.contains("3 of 8") && text.contains("2 days ago"), "{text}");
    let text = card.shot("info:split:gb:tobu:saves=none", "normal");
    assert!(text.contains("Save slots") && text.contains("All empty"), "an empty medium says so: {text}");
}

/// The full card (X from a list) says under "Save slots" that a moment waits, and says nothing when none does, in German too.
#[test]
fn the_full_card_says_when_a_moment_waits_under_the_save_slots() {
    let card = Card::new("card-continue");
    let text = card.shot("curator:card:gb:tobu:saves:continue", "normal");
    assert!(text.contains("Save slots") && text.contains("Continue: 2 h ago"), "{text}");
    let text = card.shot("curator:card:gb:tobu:saves", "normal");
    assert!(text.contains("Save slots") && !text.contains("Continue"), "no moment, no line: {text}");
    // A game without slots (RetroArch, a standalone emulator): the same words as a row of "Your game".
    let text = card.shot("curator:card:gb:tobu:noslots:continue", "normal");
    assert!(!text.contains("Save slots") && text.contains("Continue") && text.contains("2 h ago"), "{text}");
}

/// The line about two games of one file name, on the smallest panel, in every language: over a pocket-core game and as RetroArch's
/// notice, the sentence whole and on the panel.
/// 21.11.2026: settings and lists the SD card refused to save were logged and gone at the next start. The shelf
/// now says it (`save_trouble::CardRefusals`); on the smallest screen and in every language the sentence is whole, so a
/// player learns what is lost and what helps.
#[test]
fn the_card_refused_notice_fits_640x480_whole_in_every_language() {
    let card = Card::new("card-refused");
    let (data, png) = (card.tmp.join("data"), card.tmp.join("refused.png"));
    std::fs::create_dir_all(&data).unwrap();
    // The sentence's last word in each language, from the table the painter reads (0.9: the UX review's shorter wording).
    let last_word_of = |lang: &str, english: &str| -> String {
        let said = if lang == "en" {
            english.to_string()
        } else {
            std::fs::read_to_string(format!("{ROOT}/assets/i18n/{lang}.tsv")).unwrap().lines()
                .find_map(|l| l.strip_prefix(&format!("{english}\t")).map(str::to_string)).unwrap_or_else(|| panic!("{lang}: no line for {english}"))
        };
        said.split_whitespace().last().unwrap().trim_matches(|c: char| !c.is_alphanumeric()).to_string()
    };
    for lang in ["en", "de", "fr", "it", "es", "pt"] {
        for (state, english) in [("notice:card-full", pocket_ui::save_trouble::CHANGES_FULL), ("notice:card-unwritable", pocket_ui::save_trouble::CHANGES_UNWRITABLE)] {
            let last_word = last_word_of(lang, english);
            let last_word = last_word.as_str();
            let (words, boxes) = (card.tmp.join("refused.tsv"), card.tmp.join("refused.boxes"));
            let mut cmd = Command::new(env!("CARGO_BIN_EXE_pocket-ui"));
            if let Some(stub) = &card.stub {
                cmd.env("WAYLAND_DISPLAY", &stub.path);
            }
            let out = cmd
                .args(["--snapshot", state, png.to_str().unwrap()])
                .env("POCKETUI_MOCK", "1")
                .env("POCKETUI_LANG", lang)
                .env("POCKETUI_SNAPSHOT_SIZE", "640x480")
                .env("POCKETUI_VISIBLE_TEXT", &words)
                .env("POCKETUI_TEXT_BOXES", &boxes)
                .env("POCKETUI_DATA", &data)
                .env("POCKETUI_ES_SYSTEMS", card.tmp.join("es_systems.cfg"))
                .output()
                .unwrap();
            assert!(out.status.success(), "{state} {lang}: {}", String::from_utf8_lossy(&out.stderr));
            let shown = std::fs::read_to_string(&words).unwrap_or_default();
            assert!(shown.contains(last_word) && !shown.contains('…'), "{state} {lang}: the sentence whole: {shown}");
            assert!(std::fs::read_to_string(&boxes).unwrap_or_default().is_empty(), "{state} {lang}: overlaps");
        }
    }
}

/// The shelf's Saturn lines on a standalone start: YabaSanshiro's saved controls for another controller set aside
/// (`stale_controls`), and no BIOS (`swap_note`, which says what a BIOS brings). Whole on the smallest panel in every
/// language, the closing hint below, nothing over them.
#[test]
fn the_saturn_standalone_notices_fit_640x480_whole_in_every_language() {
    let card = Card::new("controls-reset-notice");
    let (data, png) = (card.tmp.join("data"), card.tmp.join("controls.png"));
    std::fs::create_dir_all(&data).unwrap();
    let controls = [("en", "controller."), ("de", "zurückgesetzt."), ("es", "mando."), ("pt", "controle."), ("fr", "manette."), ("it", "controller."), ("ko", "초기화되었습니다."), ("zh", "手柄。")];
    let bios = [("en", "menu."), ("de", "Pausenmenü."), ("es", "completo."), ("pt", "completo."), ("fr", "complet."), ("it", "completo."), ("ko", "실행됩니다."), ("zh", "暂停菜单。")];
    for (state, lang, last_word) in controls.iter().map(|(l, w)| ("notice:controls-reset", *l, *w)).chain(bios.iter().map(|(l, w)| ("notice:saturn-bios", *l, *w))) {
        let (words, boxes) = (card.tmp.join("controls.tsv"), card.tmp.join("controls.boxes"));
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_pocket-ui"));
        if let Some(stub) = &card.stub {
            cmd.env("WAYLAND_DISPLAY", &stub.path);
        }
        let out = cmd
            .args(["--snapshot", state, png.to_str().unwrap()])
            .env("POCKETUI_MOCK", "1")
            .env("POCKETUI_LANG", lang)
            .env("POCKETUI_SNAPSHOT_SIZE", "640x480")
            .env("POCKETUI_VISIBLE_TEXT", &words)
            .env("POCKETUI_TEXT_BOXES", &boxes)
            .env("POCKETUI_DATA", &data)
            .env("POCKETUI_ES_SYSTEMS", card.tmp.join("es_systems.cfg"))
            .output()
            .unwrap();
        assert!(out.status.success(), "{state} {lang}: {}", String::from_utf8_lossy(&out.stderr));
        let shown = std::fs::read_to_string(&words).unwrap_or_default();
        // Korean and Chinese lines may wrap inside a word: the whole text without its breaks.
        let joined: String = shown.chars().filter(|c| !c.is_whitespace()).collect();
        assert!(joined.contains(last_word) && joined.contains("Saturn") && !shown.contains('…'), "{state} {lang}: the text whole: {shown}");
        assert!(std::fs::read_to_string(&boxes).unwrap_or_default().is_empty(), "{state} {lang}: overlaps");
    }
}

#[test]
fn the_twin_notice_fits_640x480_whole_in_every_language() {
    let card = Card::new("twin-notice");
    let (data, png) = (card.tmp.join("data"), card.tmp.join("twin.png"));
    std::fs::create_dir_all(&data).unwrap();
    for (lang, last_word) in [("en", "apart"), ("de", "trennen"), ("es", "separarlos")] {
        for state in ["game-twin-note", "notice:twin"] {
            let (words, boxes) = (card.tmp.join("twin.tsv"), card.tmp.join("twin.boxes"));
            let mut cmd = Command::new(env!("CARGO_BIN_EXE_pocket-ui"));
            if let Some(stub) = &card.stub {
                cmd.env("WAYLAND_DISPLAY", &stub.path);
            }
            let out = cmd
                .args(["--snapshot", state, png.to_str().unwrap()])
                .env("POCKETUI_MOCK", "1")
                .env("POCKETUI_LANG", lang)
                .env("POCKETUI_SNAPSHOT_SIZE", "640x480")
                .env("POCKETUI_VISIBLE_TEXT", &words)
                .env("POCKETUI_TEXT_BOXES", &boxes)
                .env("POCKETUI_DATA", &data)
                .env("POCKETUI_ES_SYSTEMS", card.tmp.join("es_systems.cfg"))
                .output()
                .unwrap();
            assert!(out.status.success(), "{state} {lang}: {}", String::from_utf8_lossy(&out.stderr));
            if state == "game-twin-note" {
                let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
                let at = stdout.find("pill=").unwrap_or_else(|| panic!("{stdout}")) + "pill=".len();
                let (w, h) = stdout[at..].split_whitespace().next().unwrap().split_once('x').unwrap();
                let (w, h): (i32, i32) = (w.parse().unwrap(), h.parse().unwrap());
                assert!(w <= 640 - 48 && h <= 240, "{lang}: {w}x{h} on a 640x480 panel");
                // Its own small picture, outside what the transcript records; lines wrap and are never cut.
                continue;
            }
            let shown = std::fs::read_to_string(&words).unwrap_or_default();
            assert!(shown.contains(last_word) && !shown.contains('…'), "{state} {lang}: the sentence whole: {shown}");
            assert!(std::fs::read_to_string(&boxes).unwrap_or_default().is_empty(), "{state} {lang}: overlaps");
        }
    }
}

#[test]
fn favourites_first_puts_starred_games_at_the_top_of_their_console_shelf() {
    let card = Card::new("favourites-first");
    std::fs::write(card.tmp.join("gb/Alpha Quest.gb"), "x").unwrap();
    let zelda = card.tmp.join("gb/Zelda Mock.gb");
    std::fs::write(&zelda, "x").unwrap();
    let data = card.tmp.join("data");
    std::fs::create_dir_all(&data).unwrap();
    let mut favs = pocket_ui::favorites::Favorites::load(&data);
    favs.toggle("gb", "Zelda Mock", &zelda).unwrap();
    favs.save_now().unwrap();

    // Default (Off): Alpha Quest comes before Zelda Mock on the Game Boy shelf.
    std::fs::write(data.join("settings.json"), r#"{"onboarded":true}"#).unwrap();
    let off = card.shot("shelf:gb:split:games", "normal");
    let a_off = off.find("Alpha Quest").unwrap_or_else(|| panic!("missing Alpha Quest: {off}"));
    let z_off = off.find("Zelda Mock").unwrap_or_else(|| panic!("missing Zelda Mock: {off}"));
    assert!(a_off < z_off, "default stays A to Z: {off}");

    // Enabled (On): Zelda Mock (starred) sits ahead of Alpha Quest on the Game Boy shelf.
    std::fs::write(data.join("settings.json"), r#"{"onboarded":true,"favourites_first":true}"#).unwrap();
    let on = card.shot("shelf:gb:split:games", "normal");
    let a_on = on.find("Alpha Quest").unwrap_or_else(|| panic!("missing Alpha Quest: {on}"));
    let z_on = on.find("Zelda Mock").unwrap_or_else(|| panic!("missing Zelda Mock: {on}"));
    assert!(z_on < a_on, "favourites_first lifts starred games to the front: {on}");

    // Systems on the shelf exposes the Favourites first toggle row.
    let sys_page = card.shot("setup:look-systems", "normal");
    assert!(sys_page.contains("Favourites first") && sys_page.contains("Each console"), "{sys_page}");
}

#[test]
fn first_game_tips_follow_real_buttons_and_stay_finished() {
    for look in ["shelf", "split"] {
        let card = Card::new("first-game");
        let render = |keys: &str| card.shot(&format!("shelf:gb:{look}:games:0:tips={keys}"), "normal");
        let shelf = render("");
        assert!(shelf.contains("See game details") && shelf.contains("Skip tips"), "{shelf}");
        let status = render("x");
        assert!(status.contains("Set status and stars") && !status.contains("See game details"), "{status}");
        let picker = render("xy");
        assert!(!picker.contains("Skip tips"), "{picker}");
        let options = render("xyb");
        assert!(options.contains("Options and emulator"), "{options}");
        let done = render("xs");
        assert!(done.contains("All set!") && done.contains("Runs on"), "{done}");
        for keys in ["", "x", "xs"] {
            let again = render(keys);
            assert!(!again.contains("Skip tips") && !again.contains("All set!"), "{again}");
        }
    }
    // Opening the unified 3D Box directly from the shelf (R3 / X hold) advances the tip; SELECT opens Details for Status, START opens Options.
    let card = Card::new("first-game-box");
    let render = |keys: &str| card.shot(&format!("shelf:gb:shelf:games:0:tips={keys}"), "normal");
    let boxed = render("r");
    assert!(boxed.contains("Full back") && boxed.contains("Front"), "{boxed}");
    let details_status = render("re");
    assert!(details_status.contains("Set status and stars"), "{details_status}");
    let details_options = render("reyb");
    assert!(details_options.contains("Options and emulator"), "{details_options}");
    let boxed_done = render("rs");
    assert!(boxed_done.contains("All set!") && boxed_done.contains("Runs on"), "{boxed_done}");
}

#[test]
fn first_game_tips_can_be_skipped_from_every_step() {
    for keys in ["b", "xb", "xybb"] {
        let card = Card::new("skip-tips");
        card.shot(&format!("shelf:gb:shelf:games:0:tips={keys}"), "large");
        for key in ["", "x"] {
            let next = card.shot(&format!("shelf:gb:shelf:games:0:tips={key}"), "large");
            assert!(!next.contains("Skip tips"), "{keys}: {next}");
        }
    }
}
