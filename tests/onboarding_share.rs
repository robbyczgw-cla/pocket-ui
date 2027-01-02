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
                if (page.starts_with("tour") || *page == "how cozy") && shown.contains('…') {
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

/// A page of an update tour: its name, its `--snapshot` state, and the ids its "Also new" lists.
type TourPage = (&'static str, String, Option<Vec<&'static str>>);

/// Whether the app offers feature `id` on `device` as the snapshots here run it. A Brick is NextUI's card without the GPU's
/// picture path (nothing answers for `pocket-fb` here), so it has no Web companion card and no Screen frames.
fn offered(id: &str, device: &str, android: bool) -> bool {
    #[cfg(feature = "brick")]
    if !android {
        let d = pocket_ui::device::from_override(device);
        return pocket_ui::features::available_with(&d, false, true).any(|(_, f)| f.id == id);
    }
    let _ = device;
    pocket_ui::features::available_in(true, false, android).any(|(_, f)| f.id == id)
}

/// Every page `cases` names (by Android's profile) on each screen of this build, in both type styles, English and German,
/// Normal and Large: it fills the screen, nothing overlaps or is cut, and "Also new" shows every line in Normal text. What is wrong.
fn tour_page_faults(release: &str, cases: impl Fn(bool) -> Vec<TourPage>) -> Vec<String> {
    let scene = scene();
    let root = scene.dir.path();
    #[cfg(not(feature = "brick"))]
    let screens: &[(&str, &str, bool)] = &[
        ("rg35xx-plus", "640x480", false),
        ("rgcubexx", "720x720", false),
        ("miniv2", "1240x1080", false),
        ("miniv2", "1240x1080", true),
    ];
    #[cfg(feature = "brick")]
    let screens: &[(&str, &str, bool)] = &[("brick", "1024x768", false), ("smartpro", "1280x720", false)];
    let mut bad = Vec::new();
    for (device, screen, android) in screens {
        for (page, state, also_ids) in &cases(*android) {
            for font in ["barlow", "retro"] {
                for (lang, size) in [("en", "normal"), ("de", "normal"), ("en", "large"), ("de", "large")] {
                    let png = root.join(format!("{release}-{device}-{android}-{page}-{font}-{lang}-{size}.png"));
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
                    // 1.1.0 has a Pocket Media card: shown as on a system it is released on.
                    if release == "1.1" {
                        cmd.env("POCKETUI_POCKET_MEDIA_TEST", "1");
                    }
                    let out = cmd.output().unwrap();
                    let what = format!("{release} {device} {screen}{} {page} {font} {lang} {size}", if *android { " Android" } else { "" });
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
                    if let Some(ids) = also_ids {
                        let (ids, left_out): (Vec<&str>, Vec<&str>) = ids.iter().partition(|id| offered(id, device, *android));
                        let all = squeezed(&shown);
                        let l = pocket_ui::i18n::Lang::from_locale(lang);
                        let (mut with_line, mut without_line) = (Vec::new(), Vec::new());
                        let title_of = |id: &str| pocket_ui::i18n::tr_in(l, pocket_ui::features::FEATURES.iter().find(|f| f.id == id).unwrap().title);
                        for id in left_out {
                            if all.contains(&squeezed(&title_of(id))) {
                                bad.push(format!("{what}: {} is listed, but this device has no such page", title_of(id)));
                            }
                        }
                        for id in &ids {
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
    bad
}

/// 0.12.0 update tour: showpieces (`headphone_pause`, `while_playing`), `Pair` (`headphone_pause`), and platform-tailored
/// "Also new" lists (Linux, single-screen Android, dual-screen Android) fill every screen cleanly with zero text overlaps,
/// zero cut lines, and every entry showing its full line in Normal text.
#[test]
fn update_tour_0_12_0_pages_fill_every_screen_and_keep_every_line() {
    #[cfg(not(feature = "brick"))]
    let linux_also: &[&str] = &["spin_the_box_012", "game_details_pages_012", "pick_several_012", "bluetooth", "card_import", "night_volume_012"];
    // Non-standalone Brick leaves radio rows out (`device::hides_here("bluetooth") == true`).
    #[cfg(feature = "brick")]
    let linux_also: &[&str] = &["spin_the_box_012", "game_details_pages_012", "pick_several_012", "card_import", "night_volume_012"];
    let android_single_also = ["web_android_012", "android_media_012", "spin_the_box_012", "game_details_pages_012", "pick_several_012", "night_volume_012"];
    let android_dual_also = ["lower_box_and_keys_012", "web_android_012", "android_media_012", "spin_the_box_012", "game_details_pages_012", "pick_several_012"];
    let bad = tour_page_faults("0.12", |android| {
        if android {
            let single = format!("tour-new:headphone_pause,{}", android_single_also.join(","));
            let dual = format!("tour-new:while_playing,headphone_pause,{}", android_dual_also.join(","));
            vec![
                ("headphone", single.clone(), None),
                ("also-single", format!("{single}:a"), Some(android_single_also.to_vec())),
                ("while-playing", dual.clone(), None),
                ("pair-headphone", format!("{dual}:a"), None),
                ("also-dual", format!("{dual}:aa"), Some(android_dual_also.to_vec())),
            ]
        } else {
            let linux = format!("tour-new:headphone_pause,{}", linux_also.join(","));
            vec![
                ("headphone", linux.clone(), None),
                ("also-linux", format!("{linux}:a"), Some(linux_also.to_vec())),
            ]
        }
    });
    assert!(bad.is_empty(), "0.12.0 update tour issues:\n{}", bad.join("\n"));
}

/// 1.0.0 update tour: Your look large at each look (the App's own Home in it), Pocket TV as the row, and each platform's
/// "Also new" fill every screen without an overlap or a cut line.
#[test]
fn update_tour_1_0_0_pages_fill_every_screen_and_keep_every_line() {
    let bad = tour_page_faults("1.0", |android| {
        let own: &[&'static str] = if android { &["dock_mode_100"] } else { &["migrate_100", "ambient_leds_100"] };
        own.iter().flat_map(|own| {
            // The state names all of them, as the tour's own list does: the App leaves out what the device has no page for.
            let also: Vec<&'static str> = vec!["box_backs_100", "cabinet_art_100", "custom_themes_100", "mystery_box_100", "pixel_looks_100", own];
            let all = format!("tour-new:look_100,pocket_tv_100,{}", also.join(","));
            vec![
                ("look-first", format!("{all}:llll"), None),
                ("look-last", format!("{all}:rrrr"), None),
                ("pocket-tv", format!("{all}:a"), None),
                ("pocket-tv-always", format!("{all}:arr"), None),
                if *own == "ambient_leds_100" { ("also-leds", format!("{all}:aa"), Some(also)) } else { ("also", format!("{all}:aa"), Some(also)) },
            ]
        }).collect()
    });
    assert!(bad.is_empty(), "1.0.0 update tour issues:\n{}", bad.join("\n"));
}

/// 1.1.0 update tour: every news card the device has, reached with A, fills every screen without an overlap or a cut line.
#[test]
fn update_tour_1_1_0_cards_fill_every_screen_and_keep_every_line() {
    let all = format!("tour-new:{}", pocket_ui::update_tour::CARDS.join(","));
    let bad = tour_page_faults("1.1", |_| {
        ["card-1", "card-2", "card-3", "card-4", "card-5", "card-6"]
            .into_iter()
            .enumerate()
            .map(|(k, page)| (page, format!("{all}:{}", "a".repeat(k)), None))
            .collect()
    });
    assert!(bad.is_empty(), "1.1.0 update tour issues:\n{}", bad.join("\n"));
}

/// Geometry and pixel guard for the 0.12.0 adaptive update-tour previews (`while_playing` and `headphone_pause`)
/// across 640x480, 720x720, 1024x768, 1280x720 and 1920x1080 in Normal & Large, Barlow & Retro, Dark & Light:
/// - On 1920x1080 the preview fills >= 70% of the preview room area (never a tiny postage stamp).
/// - On 1280x720 the preview fills >= 55% of the preview room width.
/// - Zero "Preview: Console desk" / "Preview: On" overlap badge, zero text collisions, zero ellipsis truncation.
/// - Selecting Off / Console desk / Manual & notes visibly updates the preview pixels.
#[test]
fn update_tour_0_12_0_previews_fill_wide_screens_without_badge_overlap() {
    let scene = scene();
    let root = scene.dir.path();
    let parse_mark = |stdout: &str, name: &str| -> Option<[i32; 4]> {
        stdout.lines().find_map(|l| {
            let mut f = l.split_whitespace();
            (f.next() == Some("share") && f.next() == Some(name)).then(|| {
                let v: Vec<i32> = f.take(4).filter_map(|kv| kv.split_once('=')?.1.parse().ok()).collect();
                [v[0], v[1], v[2], v[3]]
            })
        })
    };
    let read_rgb = |path: &Path| -> Vec<u8> {
        let mut reader = png::Decoder::new(std::fs::File::open(path).unwrap()).read_info().unwrap();
        let mut buf = vec![0; reader.output_buffer_size()];
        reader.next_frame(&mut buf).unwrap();
        buf
    };

    let mut bad = Vec::new();
    let dual_base = "tour-new:while_playing,headphone_pause,spin_the_box_012";
    let hp_base = "tour-new:headphone_pause,spin_the_box_012";

    let shot = |tag: &str, state: &str, size: &str, font: &str, text_size: &str, light: bool, bad: &mut Vec<String>| -> (String, std::path::PathBuf) {
        let data = root.join(if light { "data-light" } else { "data-dark" });
        std::fs::create_dir_all(&data).unwrap();
        std::fs::write(data.join("settings.json"), if light { r#"{"appearance":"light"}"# } else { r#"{"appearance":"dark"}"# }).unwrap();
        let png = root.join(format!("guard-{tag}.png"));
        let (boxes, seen) = (png.with_extension("box"), png.with_extension("txt"));
        let _ = std::fs::remove_file(&boxes);
        let _ = std::fs::remove_file(&seen);
        let out = Command::new(env!("CARGO_BIN_EXE_pocket-ui"))
            .args(["--snapshot", state]).arg(&png)
            .env("WAYLAND_DISPLAY", root.join("wl")).env_remove("SWAYSOCK")
            .env("POCKETUI_MOCK", "1").env("POCKETUI_MOCK_NOW", FIXTURE_NOW)
            .env("POCKETUI_ES_SYSTEMS", root.join("es_systems.cfg")).env("POCKETUI_DATA", &data)
            .env("POCKETUI_SNAPSHOT_FROZEN", "1").env("POCKETUI_SNAPSHOT_SIZE", size)
            .env("POCKETUI_ANDROID_PROFILE", "1")
            .env("POCKETUI_LANG", "en").env("POCKETUI_TEXT_SIZE", text_size)
            .env("POCKETUI_FONT", font).env("POCKETUI_RETRO", if font == "retro" { "cocoa" } else { "off" })
            .env("POCKETUI_SHARES", "1")
            .env("POCKETUI_TEXT_BOXES", &boxes).env("POCKETUI_VISIBLE_TEXT", &seen)
            .output()
            .unwrap();
        assert!(out.status.success() && png.exists(), "{tag}: {}", String::from_utf8_lossy(&out.stderr));
        let faults = std::fs::read_to_string(&boxes).unwrap_or_default();
        bad.extend(faults.lines().filter(|l| l.starts_with(['O', 'E', 'T', 'V'])).map(|l| format!("{tag}: {l}")));
        let shown = std::fs::read_to_string(&seen).unwrap_or_default();
        if shown.contains("Preview:") {
            bad.push(format!("{tag}: unexpected static Preview badge in visible text"));
        }
        if shown.contains('…') {
            bad.push(format!("{tag}: truncated line with …: {}", shown.lines().filter(|l| l.contains('…')).collect::<Vec<_>>().join(" | ")));
        }
        (String::from_utf8_lossy(&out.stdout).into_owned(), png)
    };

    for size in ["640x480", "720x720", "1024x768", "1280x720", "1920x1080"] {
        for font in ["barlow", "retro"] {
            for text_size in ["normal", "large"] {
                for (name, state, light) in [
                    ("wp-desk", format!("{dual_base}:r"), false),
                    ("wp-manual", format!("{dual_base}:rr"), true),
                    ("hp-on", hp_base.to_string(), false),
                    ("hp-off-light", format!("{hp_base}:l"), true),
                ] {
                    let tag = format!("{name}-{size}-{font}-{text_size}-{}", if light { "light" } else { "dark" });
                    let (stdout, _) = shot(&tag, &state, size, font, text_size, light, &mut bad);
                    let pv = parse_mark(&stdout, "tour-preview");
                    let room = parse_mark(&stdout, "tour-preview-room");
                    match (pv, room) {
                        (Some([_, _, pw, ph]), Some([_, _, rw, rh])) => {
                            let area_pct = (pw as u64 * ph as u64 * 100) / (rw.max(1) as u64 * rh.max(1) as u64);
                            let w_pct = (pw as u64 * 100) / rw.max(1) as u64;
                            if size == "1920x1080" && (area_pct < 70 || w_pct < 70) {
                                bad.push(format!("{tag}: 1080p preview too small: {pw}x{ph} in {rw}x{rh} (area {area_pct}%, width {w_pct}%)"));
                            }
                            if size == "1280x720" && w_pct < 60 {
                                bad.push(format!("{tag}: 720p preview too small: {pw}x{ph} in {rw}x{rh} (width {w_pct}%)"));
                            }
                        }
                        _ => bad.push(format!("{tag}: missing tour-preview / tour-preview-room marks")),
                    }
                }
            }
        }
    }

    assert!(bad.is_empty(), "0.12.0 adaptive preview issues:\n{}", bad.join("\n"));

    // Verify all 3 While playing values and Headphone pause On/Off render visibly distinct previews on 1920x1080.
    let (_, p_off) = shot("diff-wp-off", dual_base, "1920x1080", "retro", "normal", false, &mut bad);
    let (_, p_desk) = shot("diff-wp-desk", &format!("{dual_base}:r"), "1920x1080", "retro", "normal", false, &mut bad);
    let (_, p_manual) = shot("diff-wp-manual", &format!("{dual_base}:rr"), "1920x1080", "retro", "normal", false, &mut bad);
    let (_, p_hp_on) = shot("diff-hp-on", hp_base, "1920x1080", "barlow", "normal", false, &mut bad);
    let (_, p_hp_off) = shot("diff-hp-off", &format!("{hp_base}:l"), "1920x1080", "barlow", "normal", false, &mut bad);
    let (b_off, b_desk, b_manual) = (read_rgb(&p_off), read_rgb(&p_desk), read_rgb(&p_manual));
    let (b_hp_on, b_hp_off) = (read_rgb(&p_hp_on), read_rgb(&p_hp_off));
    let diff = |a: &[u8], b: &[u8]| a.chunks_exact(3).zip(b.chunks_exact(3)).filter(|(x, y)| x != y).count();
    let d_od = diff(&b_off, &b_desk);
    let d_dm = diff(&b_desk, &b_manual);
    let d_om = diff(&b_off, &b_manual);
    let d_hp = diff(&b_hp_on, &b_hp_off);
    assert!(d_od > 25_000, "1080p While playing Off vs Console desk must visibly differ (got {d_od}, len {} vs {})", b_off.len(), b_desk.len());
    assert!(d_dm > 25_000, "1080p While playing Console desk vs Manual & notes must visibly differ (got {d_dm})");
    assert!(d_om > 25_000, "1080p While playing Off vs Manual & notes must visibly differ (got {d_om})");
    assert!(d_hp > 25_000, "1080p Headphone pause On vs Off must visibly differ (got {d_hp})");

    assert!(bad.is_empty(), "0.12.0 adaptive preview issues:\n{}", bad.join("\n"));
}
