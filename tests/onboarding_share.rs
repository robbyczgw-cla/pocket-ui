//! The first start and the update tour use the screen on every handheld: measured on the rendered picture, the page's
//! content (everything between the top corner's dots and the hint bar) reaches down into the lower half and fills a fair
//! share of the height, with no empty band over a third of it. Proportions audit 05.12.2026: the welcome on the Mini V2
//! was a 15 % strip in the top third, and the RG Rotate's Android first start (720x720) the same; a test that only looked
//! for cut text passed it on every screen.
//!
//! The plain build measures the RG35XX Plus (640x480), the RG CubeXX (720x720), the Mini V2 (1240x1080) and Android's
//! handheld view; `--features brick` the Brick (1024x768) and the Smart Pro (1280x720).
use std::{path::Path, process::Command};
include!("common/root.rs");

struct Scene {
    dir: tempfile::TempDir,
    stub: std::process::Child,
}
impl Drop for Scene {
    fn drop(&mut self) {
        let _ = self.stub.kill();
        let _ = self.stub.wait();
    }
}

fn scene() -> Scene {
    let dir = tempfile::tempdir().unwrap();
    let out = Command::new("python3").env("POCKETUI_MOCK_NOW", FIXTURE_NOW)
        .args(["-I", &format!("{ROOT}/scripts/curator-fake-library.py"), dir.path().to_str().unwrap(), "dark"]).output().unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let socket = dir.path().join("wl");
    let stub = Command::new("python3").args(["-I", &format!("{ROOT}/scripts/wayland-stub.py"), socket.to_str().unwrap()]).spawn().unwrap();
    test_clock::wait_for(|| socket.exists(), std::time::Duration::from_secs(2), "Wayland stub");
    Scene { dir, stub }
}

/// Where the page's content is, as fractions of the usable height (between the top tenth and the hint bar): its first and
/// last row with anything on it, and the largest empty band between them.
#[derive(Debug)]
struct Share {
    first: f32,
    last: f32,
    gap: f32,
}

fn measure(png: &Path) -> Share {
    let decoder = png::Decoder::new(std::fs::File::open(png).unwrap());
    let mut reader = decoder.read_info().unwrap();
    let mut buf = vec![0; reader.output_buffer_size()];
    let info = reader.next_frame(&mut buf).unwrap();
    let (w, h) = (info.width as usize, info.height as usize);
    let ch = info.color_type.samples();
    let px = |x: usize, y: usize| -> [u8; 3] {
        let i = (y * w + x) * ch;
        [buf[i], buf[i + 1], buf[i + 2]]
    };
    let bg = px(1, h / 2);
    let (top, bottom) = (h / 10, h - h * 13 / 100);
    let busy = |y: usize| (0..w).step_by(2).any(|x| px(x, y).iter().zip(bg).map(|(a, b)| a.abs_diff(b) as u32).sum::<u32>() > 40);
    let rows: Vec<bool> = (top..bottom).map(busy).collect();
    let n = rows.len() as f32;
    let first = rows.iter().position(|b| *b).unwrap_or(0);
    let last = rows.iter().rposition(|b| *b).unwrap_or(0);
    let (mut gap, mut run) = (0usize, 0usize);
    for b in &rows[first..=last] {
        run = if *b { 0 } else { run + 1 };
        gap = gap.max(run);
    }
    Share { first: first as f32 / n, last: last as f32 / n, gap: gap as f32 / n }
}

#[test]
fn first_start_and_update_tour_pages_fill_every_screen() {
    let scene = scene();
    let root = scene.dir.path();
    #[cfg(not(feature = "brick"))]
    let screens: &[(&str, &str, bool)] = &[("rg35xx-plus", "640x480", false), ("rgcubexx", "720x720", false), ("miniv2", "1240x1080", false), ("miniv2", "1240x1080", true)];
    #[cfg(feature = "brick")]
    let screens: &[(&str, &str, bool)] = &[("brick", "1024x768", false), ("smartpro", "1280x720", false)];
    let tour = "tour-new:seasons,trophies,text_size,your_year,tv_era,search_cue,armgba,computer_media";
    let pages = [
        ("welcome", "setup:first".to_string()),
        ("your games", "setup:first-games".to_string()),
        ("how cozy", "setup:first-cozy-extra=text_size".to_string()),
        ("your 4 buttons", "setup:first-buttons".to_string()),
        ("done", "setup:first-done".to_string()),
        ("tour: choice", tour.to_string()),
        ("tour: two choices", format!("{tour}:a")),
        ("tour: also new", format!("{tour}:aa")),
        // Six lines (the page's most, `update_tour::MAX_ALSO`) and nothing to choose: every title on the page, the lines'
        // details give way first.
        ("tour: six new", "tour-new:your_year,tv_era,search_cue,armgba,computer_media".to_string()),
    ];
    let mut bad = Vec::new();
    let mut report = Vec::new();
    for (device, screen, android) in screens {
        for (page, state) in &pages {
            for (lang, size) in [("en", "normal"), ("de", "normal"), ("en", "large"), ("de", "large")] {
                let png = root.join(format!("{device}-{android}-{}-{lang}-{size}.png", page.replace([' ', ':'], "-")));
                let (boxes, seen) = (png.with_extension("box"), png.with_extension("txt"));
                let mut cmd = Command::new(env!("CARGO_BIN_EXE_pocket-ui"));
                cmd.args(["--snapshot", state]).arg(&png)
                    .env("WAYLAND_DISPLAY", root.join("wl")).env_remove("SWAYSOCK")
                    .env("POCKETUI_MOCK", "1").env("POCKETUI_MOCK_NOW", FIXTURE_NOW)
                    .env("POCKETUI_ES_SYSTEMS", root.join("es_systems.cfg")).env("POCKETUI_DATA", root.join("data"))
                    .env("POCKETUI_SNAPSHOT_FROZEN", "1").env("POCKETUI_SNAPSHOT_SIZE", screen).env("POCKETUI_DEVICE", device)
                    .env("POCKETUI_LANG", lang).env("POCKETUI_TEXT_SIZE", size)
                    .env("POCKETUI_TEXT_BOXES", &boxes).env("POCKETUI_VISIBLE_TEXT", &seen);
                if *android {
                    cmd.env("POCKETUI_ANDROID_PROFILE", "1");
                }
                let out = cmd.output().unwrap();
                assert!(out.status.success(), "{device} {page}: {}", String::from_utf8_lossy(&out.stderr));
                let s = measure(&png);
                let what = format!("{device} {screen}{} {lang} {size} {page}: content {:.0}..{:.0} %, empty band {:.0} %",
                    if *android { " Android" } else { "" }, s.first * 100.0, s.last * 100.0, s.gap * 100.0);
                // Never empty, down into the lower half, at least two fifths of the height, no band over a third.
                if s.last < 0.55 || s.last - s.first < 0.4 || s.gap > 0.34 {
                    bad.push(what.clone());
                }
                // Every word whole and clear of the others and the edges (the text boxes' faults: overlap, edge, torn,
                // off the picture), and on the tour and "How cozy" no line shortened with "…".
                let faults = std::fs::read_to_string(&boxes).unwrap_or_default();
                bad.extend(faults.lines().filter(|l| l.starts_with(['O', 'E', 'T', 'V'])).map(|l| format!("{what}: {l}")));
                let shown = std::fs::read_to_string(&seen).unwrap_or_default();
                if (page.starts_with("tour") || *page == "how cozy" || *page == "your 4 buttons") && shown.contains('…') {
                    bad.push(format!("{what}: a line cut with …: {}", shown.lines().filter(|l| l.contains('…')).collect::<Vec<_>>().join(" | ")));
                }
                if *page == "your games" {
                    let add_more = pocket_ui::i18n::tr_in(pocket_ui::i18n::Lang::from_locale(lang), "Add more…");
                    let cut: Vec<&str> = shown.lines().filter(|l| l.contains('…') && *l != add_more).collect();
                    if !cut.is_empty() {
                        bad.push(format!("{what}: a console or line cut with …: {}", cut.join(" | ")));
                    }
                    if shown.lines().any(|line| line == "Super Nintendo") && !shown.lines().any(|line| line == "Game Boy Advance") {
                        bad.push(format!("{what}: \"Game Boy Advance\" missing or clipped"));
                    }
                }
                if *page == "tour: two choices" && !shown.lines().any(|line| line == "< >") {
                    bad.push(format!("{what}: < > Change hint dropped"));
                }
                // Text size's picture: a game's name under Normal and under Large, whole (RG556 QA 06.12.2026: Large's was
                // left out where it didn't fit).
                if *page == "tour: two choices" {
                    let games = shown.lines().filter(|line| ["Super Metroid", "Metroid", "Tetris"].contains(line)).count();
                    if games < 2 {
                        bad.push(format!("{what}: Text size's game line under both sizes, found {games}"));
                    }
                }
                if *page == "tour: six new" {
                    let l = pocket_ui::i18n::Lang::from_locale(lang);
                    for id in ["your_year", "tv_era", "search_cue", "armgba", "computer_media"] {
                        let title = pocket_ui::features::FEATURES.iter().find(|f| f.id == id).unwrap().title;
                        let want = pocket_ui::i18n::tr_in(l, title);
                        if !shown.lines().any(|line| line.contains(want.as_str())) {
                            bad.push(format!("{what}: \"{want}\" left out"));
                        }
                    }
                }
                report.push(what);
            }
        }
    }
    if std::env::var_os("POCKETUI_SHARE_REPORT").is_some() {
        println!("{}", report.join("\n"));
    }
    assert!(bad.is_empty(), "pages that leave the screen empty:\n{}", bad.join("\n"));
}

/// Without any white space: a line wrapped over two painted lines reads as one (CJK lines join without a space, Latin
/// ones with one).
fn squeezed(s: &str) -> String {
    s.chars().filter(|c| !c.is_whitespace()).collect()
}

/// "Also new" with the six 0.9 entries: every name with its line under it, or every name without one, never some with
/// and some without; in Normal text every line is there, on every screen of the build, in Barlow and in the Retro style
/// (the Brick's 1024x768 among them). A line may wrap over two painted lines.
#[test]
fn also_new_shows_every_line_or_none() {
    let scene = scene();
    let root = scene.dir.path();
    #[cfg(not(feature = "brick"))]
    let screens: &[(&str, &str, bool)] = &[("rg35xx-plus", "640x480", false), ("rgcubexx", "720x720", false), ("miniv2", "1240x1080", false), ("miniv2", "1240x1080", true)];
    #[cfg(feature = "brick")]
    let screens: &[(&str, &str, bool)] = &[("brick", "1024x768", false), ("smartpro", "1280x720", false)];
    let ids = ["your_year", "tv_era", "search_cue", "armgba", "computer_media"];
    let state = format!("tour-new:{}", ids.join(","));
    let mut bad = Vec::new();
    for (device, screen, android) in screens {
        for font in ["barlow", "retro"] {
            for (lang, size) in [("en", "normal"), ("de", "normal"), ("en", "large"), ("de", "large")] {
                let png = root.join(format!("also-{device}-{android}-{font}-{lang}-{size}.png"));
                let seen = png.with_extension("txt");
                let mut cmd = Command::new(env!("CARGO_BIN_EXE_pocket-ui"));
                cmd.args(["--snapshot", &state]).arg(&png)
                    .env("WAYLAND_DISPLAY", root.join("wl")).env_remove("SWAYSOCK")
                    .env("POCKETUI_MOCK", "1").env("POCKETUI_MOCK_NOW", FIXTURE_NOW)
                    .env("POCKETUI_ES_SYSTEMS", root.join("es_systems.cfg")).env("POCKETUI_DATA", root.join("data"))
                    .env("POCKETUI_SNAPSHOT_FROZEN", "1").env("POCKETUI_SNAPSHOT_SIZE", screen).env("POCKETUI_DEVICE", device)
                    .env("POCKETUI_LANG", lang).env("POCKETUI_TEXT_SIZE", size)
                    .env("POCKETUI_FONT", font).env("POCKETUI_RETRO", if font == "retro" { "cocoa" } else { "off" })
                    .env("POCKETUI_VISIBLE_TEXT", &seen);
                if *android {
                    cmd.env("POCKETUI_ANDROID_PROFILE", "1");
                }
                let out = cmd.output().unwrap();
                let what = format!("{device} {screen}{} {font} {lang} {size}", if *android { " Android" } else { "" });
                assert!(out.status.success(), "{what}: {}", String::from_utf8_lossy(&out.stderr));
                let all = squeezed(&std::fs::read_to_string(&seen).unwrap_or_default());
                let l = pocket_ui::i18n::Lang::from_locale(lang);
                let (mut with_line, mut without_line) = (Vec::new(), Vec::new());
                for id in ids {
                    let f = pocket_ui::features::FEATURES.iter().find(|f| f.id == id).unwrap();
                    let title = pocket_ui::i18n::tr_in(l, f.title);
                    let line = pocket_ui::i18n::tr_in(l, pocket_ui::features::line_in(f, *android));
                    if all.contains(&squeezed(&format!("{title}{line}"))) {
                        with_line.push(title);
                    } else {
                        without_line.push(title);
                    }
                }
                if !without_line.is_empty() && (size == "normal" || !with_line.is_empty()) {
                    bad.push(format!("{what}: without their line: {} (with one: {})", without_line.join(" | "), with_line.join(" | ")));
                }
            }
        }
    }
    assert!(bad.is_empty(), "\"Also new\" lines:\n{}", bad.join("\n"));
}

/// 0.10.0 update tour: Showpiece (`tv_played` and `lower_screen`), `Pair`, and all six 0.10.0 "Also new" lines fill
/// every screen cleanly with zero text overlaps, zero cut lines, and every entry showing its line in Normal text.
#[test]
fn update_tour_0_10_0_pages_fill_every_screen_and_keep_every_line() {
    let scene = scene();
    let root = scene.dir.path();
    #[cfg(not(feature = "brick"))]
    let screens: &[(&str, &str, bool)] = &[("rg35xx-plus", "640x480", false), ("rgcubexx", "720x720", false), ("miniv2", "1240x1080", false), ("miniv2", "1240x1080", true)];
    #[cfg(feature = "brick")]
    let screens: &[(&str, &str, bool)] = &[("brick", "1024x768", false), ("smartpro", "1280x720", false)];
    let linux_ids = ["game_table", "rom_hacks", "romm_shelf", "console_colours_010", "import_saves", "frames_polish_010"];
    let android_ids = ["rom_hacks", "romm_shelf", "console_colours_010", "frames_polish_010"];
    let mut bad = Vec::new();
    for (device, screen, android) in screens {
        let also_ids: &[&str] = if *android { &android_ids } else { &linux_ids };
        let tour = format!("tour-new:tv_played,{}", also_ids.join(","));
        let pages: Vec<(&str, String)> = if *android {
            vec![("showpiece", tour.clone()), ("also", format!("{tour}:a"))]
        } else {
            vec![("showpiece", tour.clone()), ("lower", "tour-new:lower_screen,tv_played".to_string()), ("pair", "tour-new:lower_screen,tv_played:a".to_string()), ("also", format!("{tour}:a"))]
        };
        for (page, state) in &pages {
            for font in ["barlow", "retro"] {
                for (lang, size) in [("en", "normal"), ("de", "normal"), ("en", "large"), ("de", "large")] {
                    let png = root.join(format!("010-{device}-{android}-{page}-{font}-{lang}-{size}.png"));
                    let (boxes, seen) = (png.with_extension("box"), png.with_extension("txt"));
                    let mut cmd = Command::new(env!("CARGO_BIN_EXE_pocket-ui"));
                    cmd.args(["--snapshot", state]).arg(&png)
                        .env("WAYLAND_DISPLAY", root.join("wl")).env_remove("SWAYSOCK")
                        .env("POCKETUI_MOCK", "1").env("POCKETUI_MOCK_NOW", FIXTURE_NOW)
                        .env("POCKETUI_ES_SYSTEMS", root.join("es_systems.cfg")).env("POCKETUI_DATA", root.join("data"))
                        .env("POCKETUI_SNAPSHOT_FROZEN", "1").env("POCKETUI_SNAPSHOT_SIZE", screen).env("POCKETUI_DEVICE", device)
                        .env("POCKETUI_LANG", lang).env("POCKETUI_TEXT_SIZE", size)
                        .env("POCKETUI_FONT", font).env("POCKETUI_RETRO", if font == "retro" { "cocoa" } else { "off" })
                        .env("POCKETUI_TEXT_BOXES", &boxes).env("POCKETUI_VISIBLE_TEXT", &seen);
                    if *android {
                        cmd.env("POCKETUI_ANDROID_PROFILE", "1");
                    }
                    let out = cmd.output().unwrap();
                    let what = format!("0.10 {device} {screen}{} {page} {font} {lang} {size}", if *android { " Android" } else { "" });
                    assert!(out.status.success(), "{what}: {}", String::from_utf8_lossy(&out.stderr));
                    let s = measure(&png);
                    if s.last < 0.55 || s.last - s.first < 0.4 || s.gap > 0.34 {
                        bad.push(format!("{what}: content {:.0}..{:.0} %, empty band {:.0} %", s.first * 100.0, s.last * 100.0, s.gap * 100.0));
                    }
                    let faults = std::fs::read_to_string(&boxes).unwrap_or_default();
                    bad.extend(faults.lines().filter(|l| l.starts_with(['O', 'E', 'T', 'V'])).map(|l| format!("{what}: {l}")));
                    let shown = std::fs::read_to_string(&seen).unwrap_or_default();
                    if shown.contains('…') {
                        bad.push(format!("{what}: a line cut with …: {}", shown.lines().filter(|l| l.contains('…')).collect::<Vec<_>>().join(" | ")));
                    }
                    if *page == "also" {
                        let all = squeezed(&shown);
                        let l = pocket_ui::i18n::Lang::from_locale(lang);
                        let (mut with_line, mut without_line) = (Vec::new(), Vec::new());
                        for id in also_ids {
                            let f = pocket_ui::features::FEATURES.iter().find(|f| f.id == *id).unwrap();
                            let title = pocket_ui::i18n::tr_in(l, f.title);
                            let mut line = pocket_ui::i18n::tr_in(l, pocket_ui::features::line_in(f, *android));
                            if matches!(*device, "rg35xx-plus" | "rgcubexx" | "brick" | "smartpro") {
                                line = line.replace("HOME", "MENU");
                            }
                            if all.contains(&squeezed(&format!("{title}{line}"))) {
                                with_line.push(title);
                            } else {
                                without_line.push(title);
                            }
                        }
                        if !without_line.is_empty() && (size == "normal" || !with_line.is_empty()) {
                            bad.push(format!("{what}: without their line: {} (with one: {})", without_line.join(" | "), with_line.join(" | ")));
                        }
                    }
                }
            }
        }
    }
    assert!(bad.is_empty(), "0.10.0 update tour issues:\n{}", bad.join("\n"));
}
