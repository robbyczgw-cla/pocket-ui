//! The RetroAchievements badge on the selected case while browsing (`ra_badge`, `App::achievements_badge`), as a player
//! meets it on the made-up library (scripts/curator-fake-library.py) with a made-up tally (`POCKETUI_SNAPSHOT_RA`:
//! signed in, every game that tally):
//! - "12/40" on the selected case's front in every look (Shelf, Cabinet, Split, Easy), and nothing else on the page
//!   changes: the name and the meta line keep their places;
//! - every achievement unlocked ("40/40"): the same badge in gold;
//! - signed out, or with nothing unlocked yet: no badge, the page as it was, pixel for pixel;
//! - it fits beside the words without a cut or an overlap at every size, in Large and in every language.
//!
//! Needs python3 (and, on Linux without a compositor, scripts/wayland-stub.py), as tests/ra_case_line.rs.

use std::path::{Path, PathBuf};
use std::process::Command;

include!("common/root.rs");

struct Stub(std::process::Child, PathBuf);

impl Drop for Stub {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn wayland(tmp: &Path) -> Option<Stub> {
    if !cfg!(target_os = "linux") || std::env::var_os("WAYLAND_DISPLAY").is_some_and(|w| !w.is_empty()) {
        return None;
    }
    let path = tmp.join("wl");
    let child = Command::new("python3").args(["-I", &format!("{ROOT}/scripts/wayland-stub.py"), path.to_str().unwrap()]).spawn().expect("python3");
    let stub = Stub(child, path);
    test_clock::wait_for(|| stub.1.exists(), std::time::Duration::from_secs(2), "Wayland stub listening");
    Some(stub)
}

struct Ctx {
    tmp: PathBuf,
    stub: Option<Stub>,
    n: std::sync::atomic::AtomicU32,
    /// Last, so the stub is gone before the folder is.
    _dir: tempfile::TempDir,
}

struct Shot {
    visible: Vec<String>,
    faults: Vec<String>,
    picture: pocket_ui::image::Image,
}

/// The four looks and a state of each with a game selected.
const LOOKS: [(&str, &str); 4] = [("shelf", "shelf:gba:shelf:games:1"), ("cabinet", "shelf:gba:cabinet:games:1"), ("split", "shelf:gba:split:games:1"), ("easy", "shelf:gba:easy")];

impl Ctx {
    /// `look` and `state` (`LOOKS`), `ra` the made-up tally ("unlocked/total"; "" for signed out), `font` "barlow" or a
    /// Retro letter ("departure").
    fn shot(&self, (look, state): (&str, &str), (lang, text_size, font): (&str, &str, &str), size: &str, ra: &str) -> Shot {
        let n = self.n.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1;
        let (data, tmpdir) = (self.tmp.join(format!("data-{n}")), self.tmp.join(format!("tmp-{n}")));
        std::fs::create_dir_all(&data).unwrap();
        std::fs::create_dir_all(&tmpdir).unwrap();
        std::fs::copy(self.tmp.join("lib/data/recents.json"), data.join("recents.json")).unwrap();
        let font = if font == "barlow" { r#""font": "barlow""#.to_string() } else { format!(r#""font": "retro", "retro_letters": "{font}""#) };
        std::fs::write(data.join("settings.json"), format!(r#"{{"onboarded": true, "theme": "{look}", {font}}}"#)).unwrap();
        let (png, visible, boxes) = (self.tmp.join(format!("{n}.png")), self.tmp.join(format!("{n}.txt")), self.tmp.join(format!("{n}.tsv")));
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_pocket-ui"));
        cmd.args(["--snapshot", state, png.to_str().unwrap()])
            .env("POCKETUI_MOCK", "1").env("POCKETUI_MOCK_NOW", FIXTURE_NOW)
            .env("POCKETUI_LANG", lang)
            .env("POCKETUI_TEXT_SIZE", text_size)
            .env("POCKETUI_SNAPSHOT_SIZE", size)
            .env("POCKETUI_SNAPSHOT_FROZEN", "5")
            .env("POCKETUI_VISIBLE_TEXT", &visible)
            .env("POCKETUI_TEXT_BOXES", &boxes)
            .env("POCKETUI_FONTS_DIR", format!("{ROOT}/assets/fonts"))
            .env("POCKETUI_DATA", &data)
            .env("POCKETUI_ES_SYSTEMS", self.tmp.join("lib/es_systems.cfg"))
            .env("TMPDIR", &tmpdir);
        if !ra.is_empty() {
            cmd.env("POCKETUI_SNAPSHOT_RA", ra);
        }
        if let Some(s) = &self.stub {
            cmd.env("WAYLAND_DISPLAY", &s.1);
        }
        let out = cmd.output().expect("run pocket-ui");
        assert!(out.status.success(), "{state}: {}", String::from_utf8_lossy(&out.stderr));
        let read = |p: &Path| std::fs::read_to_string(p).unwrap_or_default();
        let shot = Shot {
            visible: read(&visible).lines().map(str::to_string).collect(),
            faults: read(&boxes).lines().filter(|l| l.starts_with('E') || l.starts_with('O')).map(str::to_string).collect(),
            picture: pocket_ui::image::load_png(&png).expect("the snapshot's picture"),
        };
        let _ = std::fs::remove_dir_all(&data);
        let _ = std::fs::remove_file(&png);
        shot
    }
}

fn context(name: &str) -> Ctx {
    let dir = tempfile::Builder::new().prefix(&format!("pocketui-ra-badge-{name}-")).tempdir().unwrap();
    let tmp = dir.path().to_path_buf();
    let ok = Command::new("python3").env("POCKETUI_MOCK_NOW", FIXTURE_NOW)
        .args(["-I", &format!("{ROOT}/scripts/curator-fake-library.py"), tmp.join("lib").to_str().unwrap(), "dark"])
        .stdout(std::process::Stdio::null())
        .status()
        .expect("python3");
    assert!(ok.success());
    Ctx { stub: wayland(&tmp), tmp, n: Default::default(), _dir: dir }
}

fn has(v: &[String], s: &str) -> bool {
    v.iter().any(|l| l.contains(s))
}

/// The box round every pixel that differs between two pictures of one size: (x, y, w, h), None where none does.
fn changed(a: &pocket_ui::image::Image, b: &pocket_ui::image::Image) -> Option<(u32, u32, u32, u32)> {
    assert_eq!((a.w, a.h), (b.w, b.h));
    let (mut x0, mut y0, mut x1, mut y1) = (u32::MAX, u32::MAX, 0, 0);
    for (i, (p, q)) in a.px.iter().zip(&b.px).enumerate() {
        if (p & 0xff_ffff) != (q & 0xff_ffff) {
            let (x, y) = (i as u32 % a.w, i as u32 / a.w);
            (x0, y0, x1, y1) = (x0.min(x), y0.min(y), x1.max(x), y1.max(y));
        }
    }
    (x0 != u32::MAX).then(|| (x0, y0, x1 - x0 + 1, y1 - y0 + 1))
}

/// Pixels in `(x, y, w, h)` of `img` of a warm, strong gold (red and green well over blue).
fn gold(img: &pocket_ui::image::Image, (x, y, w, h): (u32, u32, u32, u32)) -> usize {
    (y..y + h)
        .flat_map(|py| (x..x + w).map(move |px| (px, py)))
        .filter(|&(px, py)| {
            let p = img.px[(py * img.w + px) as usize];
            let (r, g, b) = ((p >> 16) & 255, (p >> 8) & 255, p & 255);
            r > 170 && g > 120 && r > b + 110 && g > b + 60
        })
        .count()
}

#[test]
fn the_badge_shows_how_far_and_gold_when_mastered_in_every_look() {
    let c = context("looks");
    for look in LOOKS {
        for font in ["barlow", "departure"] {
            let name = format!("{} {font}", look.0);
            let out = c.shot(look, ("en", "normal", font), "1280x720", "");
            let some = c.shot(look, ("en", "normal", font), "1280x720", "12/40");
            let all = c.shot(look, ("en", "normal", font), "1280x720", "40/40");
            assert!(has(&some.visible, "12/40"), "{name}: no badge: {:?}", some.visible);
            assert!(has(&all.visible, "40/40"), "{name}: no badge: {:?}", all.visible);
            assert!(!has(&out.visible, "/40"), "{name}: a badge signed out: {:?}", out.visible);
            for shot in [&some, &all] {
                assert!(shot.faults.is_empty(), "{name}: {:?}", shot.faults);
            }
            // Only the badge is new: a small box in the case's corner; the name, the meta line and the rest stay.
            let some_at = changed(&out.picture, &some.picture).expect("the badge's pixels");
            let all_at = changed(&out.picture, &all.picture).expect("the badge's pixels");
            for (x, y, w, h) in [some_at, all_at] {
                assert!(w <= 1280 / 8 && h <= 720 / 16, "{name}: more than a badge changed: {w}x{h} at {x},{y}");
            }
            // Mastered in gold; 12 of 40 not.
            assert!(gold(&all.picture, all_at) > 40, "{name}: 40/40 is not gold");
            assert_eq!(gold(&some.picture, some_at), 0, "{name}: 12/40 is gold");
        }
    }
}

#[test]
fn no_badge_signed_out_or_without_an_unlock() {
    let c = context("none");
    for look in LOOKS {
        let out = c.shot(look, ("en", "normal", "barlow"), "1280x720", "");
        let none = c.shot(look, ("en", "normal", "barlow"), "1280x720", "0/40");
        let no_set = c.shot(look, ("en", "normal", "barlow"), "1280x720", "0/0");
        for (why, shot) in [("nothing unlocked", &none), ("no set", &no_set)] {
            assert!(!has(&shot.visible, "/40") && !has(&shot.visible, "0/0"), "{} {why}: {:?}", look.0, shot.visible);
            assert_eq!(changed(&out.picture, &shot.picture), None, "{} {why}: the page is not as it is signed out", look.0);
        }
    }
}

#[test]
fn the_badge_fits_at_every_size_in_large_and_every_language() {
    let c = context("fit");
    let sizes = [("640x480", "large"), ("720x720", "large"), ("1024x768", "normal"), ("1280x720", "normal"), ("1920x1080", "normal"), ("1920x1080", "large")];
    let langs = ["en", "de", "es", "it", "pt", "ja", "zh"];
    let next = std::sync::atomic::AtomicUsize::new(0);
    let threads = std::thread::available_parallelism().map_or(4, |n| n.get().min(4));
    std::thread::scope(|s| {
        for _ in 0..threads {
            let (c, next, sizes) = (&c, &next, &sizes);
            s.spawn(move || loop {
                let i = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                let Some(&lang) = langs.get(i) else { break };
                for look in LOOKS {
                    for &(size, text_size) in sizes {
                        let font = if size == "640x480" { "departure" } else { "barlow" };
                        let name = format!("{} {lang} {size} {text_size} {font}", look.0);
                        let shot = c.shot(look, (lang, text_size, font), size, "888/888");
                        assert!(has(&shot.visible, "888/888"), "{name}: no badge: {:?}", shot.visible);
                        assert!(shot.faults.is_empty(), "{name}: cut or overlapping: {:?}", shot.faults);
                    }
                }
            });
        }
    });
}
