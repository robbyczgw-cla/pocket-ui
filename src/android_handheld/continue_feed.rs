//! Continue on Android's home screen (docs/ANDROID-CONTINUE-WIDGET.md): the widget, the app shortcuts (a long press on the
//! icon) and the Quick Settings tile show the games Continue would start, newest first, each in its own case as the shelf
//! draws it. The handheld view writes them when it goes behind another app (`App::continue_feed_write`): the list to
//! `continue/feed.json`, each game's case front and its shortcut icon as PNGs beside it. The Java side (`ContinueFeed.java`,
//! `ContinueWidget.java`) only reads them. A tap hands the game's path back to the view (`HandheldActivity.takeContinue`),
//! which starts it the way Continue on the shelf does, once `pick` found it on the list the view would offer now.
//!
//! Plain functions over the App's lists and the case painter (`media::front`), so the Linux tests check them.
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::recents::Recent;

/// The folder in the handheld view's data folder (`files/handheld/continue/`) and the list in it.
pub const DIR: &str = "continue";
pub const FILE: &str = "feed.json";
/// How many games the widget and the app shortcuts show (most launchers show four shortcuts).
pub const MAX: usize = 4;
/// The list's layout; the Java side shows the empty state for any other.
pub const VERSION: u32 = 1;
/// The case front's height in pixels: sharp on a 2x2 widget at xxhdpi, far under what a widget may be sent.
pub const CASE_H: i32 = 280;
/// The shortcut icon: an adaptive icon's full square, the whole case (corners too) inside a circle of `ICON_CIRCLE` px:
/// a round mask shows a circle of 128 px of the 192 (72 of 108 dp) and the safe zone is less, so the case keeps 10 px
/// clear of it in any shape of case (review 03.12.: fitted to a 104 px square, a square case's corners were cut).
pub const ICON: i32 = 192;
pub const ICON_CIRCLE: f32 = 96.0;
/// Painted again on every device when the way the pictures are made changes (`pic_name`).
pub const PIC_REV: u32 = 2;
pub const ICON_GROUND: u32 = 0xff1c_1816;

/// What a tap does, said honestly (a spec 3.3): "Continue" only where the player has a moment to go back to.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Action {
    /// Our player with a moment: the game goes on where it was left.
    Continue,
    /// Our player without one, or another emulator app: the game starts (another app may resume it itself, we can't tell).
    Play,
    /// An Android game: its app opens.
    Open,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Entry {
    pub system: String,
    /// The console's short name, as the spines say it ("SNES").
    pub system_name: String,
    /// The game's name as the shelf shows it.
    pub name: String,
    pub path: PathBuf,
    pub action: Action,
    /// File names in `DIR`: the case front (widget) and the shortcut icon. Empty when it couldn't be made.
    pub case: String,
    pub icon: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Feed {
    pub version: u32,
    /// Kids Mode is on: only the games a grown-up picked are in `games`.
    pub kids: bool,
    pub games: Vec<Entry>,
}

/// What the home screen may offer: the recent games the shelf shows (`visible`), the game that runs now first (`front`, not
/// in the list yet while it plays), in Kids Mode only the picked games, at most `MAX`, each game once.
pub fn games<'a>(recents: &'a [Recent], front: Option<&'a Recent>, visible: impl Fn(&Recent) -> bool, kids: Option<&[PathBuf]>) -> Vec<&'a Recent> {
    let allowed = |r: &Recent| visible(r) && kids.is_none_or(|picked| picked.contains(&r.path));
    let mut out: Vec<&Recent> = Vec::new();
    for r in front.into_iter().chain(recents) {
        if out.len() == MAX {
            break;
        }
        if !out.iter().any(|o| o.path == r.path) && allowed(r) {
            out.push(r);
        }
    }
    out
}

/// The PNGs' name for a game in a look: a new cover, a renamed game or another language's title is a new name, so the
/// widget never shows a half-written file and an unchanged case is not painted again.
pub fn pic_name(kind: &str, r: &Recent, cover: Option<&Path>, system_name: &str) -> String {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    (PIC_REV, &r.system, &r.name, &r.path, system_name, crate::media::shelf_scale().to_bits()).hash(&mut h);
    if let Some(c) = cover {
        c.hash(&mut h);
        let stamp = std::fs::metadata(c).and_then(|m| m.modified()).ok();
        stamp.hash(&mut h);
    }
    format!("{kind}-{:016x}.png", h.finish())
}

/// A game's case front as the shelf paints it (`media::front`): its box art in the case of its console, or the home-made
/// case with its name written on when it has none. `CASE_H` pixels high.
pub fn case_pic(text: &mut crate::text::Text, system: &str, system_name: &str, title: &str, cover: Option<&crate::image::Image>, stripe: u32) -> crate::cabinet_art::Pic {
    use crate::media;
    let m = media::Medium::of(system);
    let k = CASE_H as f32 / media::front_size(m, 1.0).1.max(1) as f32;
    let (_, _, lw, lh) = media::label_rect(m, k);
    let label = cover.map(|img| crate::cabinet_art::cover_fit_case(img, lw, lh, m));
    let look = match cover {
        Some(img) => media::case_look(system, stripe, m, media::cover_colors(&img.px)),
        None => media::homemade(media::case_look(system, stripe, m, None), m),
    };
    let console = crate::system_art::get(system);
    media::front(text, m, k, look, &media::printed_title(title, false), label.as_ref(), console, system_name)
}

/// The shortcut icon: the case on the shelf's dark, its corners inside the circle a round mask keeps, scaled down with a box
/// filter (each pixel the mean of the case's pixels it covers: thin case edges and small writing stay, review 03.12.).
pub fn icon_pic(case: &crate::cabinet_art::Pic) -> crate::cabinet_art::Pic {
    let mut out = crate::cabinet_art::Pic::new(ICON, ICON, ICON_GROUND);
    let k = ICON_CIRCLE / ((case.w * case.w + case.h * case.h) as f32).sqrt();
    let (w, h) = (((case.w as f32 * k).round() as i32).max(1), ((case.h as f32 * k).round() as i32).max(1));
    let (x0, y0) = ((ICON - w) / 2, (ICON - h) / 2);
    for y in 0..h {
        let (sy0, sy1) = (y * case.h / h, ((y + 1) * case.h / h).max(y * case.h / h + 1));
        for x in 0..w {
            let (sx0, sx1) = (x * case.w / w, ((x + 1) * case.w / w).max(x * case.w / w + 1));
            // Straight ARGB: colours weighted by their alpha, so a transparent corner adds no dark fringe.
            let (mut a, mut r, mut g, mut b, mut n) = (0u32, 0u32, 0u32, 0u32, 0u32);
            for sy in sy0..sy1 {
                for sx in sx0..sx1 {
                    let p = case.px[(sy * case.w + sx) as usize];
                    let pa = p >> 24;
                    a += pa;
                    r += (p >> 16 & 0xff) * pa;
                    g += (p >> 8 & 0xff) * pa;
                    b += (p & 0xff) * pa;
                    n += 1;
                }
            }
            let s = if a == 0 { 0 } else { (a / n) << 24 | (r / a) << 16 | (g / a) << 8 | b / a };
            let d = &mut out.px[((y0 + y) * ICON + x0 + x) as usize];
            *d = over(*d, s);
        }
    }
    out
}

/// `src` (straight ARGB) over the opaque `dst`.
fn over(dst: u32, src: u32) -> u32 {
    let a = src >> 24;
    let mix = |s: u32| ((src >> s & 0xff) * a + (dst >> s & 0xff) * (255 - a)) / 255;
    0xff00_0000 | mix(16) << 16 | mix(8) << 8 | mix(0)
}

/// A picture as PNG with its transparency (the case's round corners show the widget behind them).
pub fn png(p: &crate::cabinet_art::Pic) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    let mut enc = png::Encoder::new(&mut out, p.w as u32, p.h as u32);
    enc.set_color(png::ColorType::Rgba);
    enc.set_depth(png::BitDepth::Eight);
    let rgba: Vec<u8> = p.px.iter().flat_map(|&c| [(c >> 16) as u8, (c >> 8) as u8, c as u8, (c >> 24) as u8]).collect();
    enc.write_header().and_then(|mut w| w.write_image_data(&rgba)).ok()?;
    Some(out)
}

/// A game to put on the home screen, as the App knows it (`App::continue_feed_write`): all that painting its case needs, so
/// that runs on a thread (`publish`).
#[derive(Clone, Debug)]
pub struct Wanted {
    pub game: Recent,
    pub system_name: String,
    pub cover: Option<PathBuf>,
    pub action: Action,
    /// The system's colour (`bezel::system_colour`), for a case without box art.
    pub stripe: u32,
}

/// The file the Java side leaves when Android asked it to wait before setting the shortcuts (rate limit): the next list is
/// handed over again even when it didn't change.
pub const SHORTCUTS_PENDING: &str = "shortcuts-pending";

/// Paints what isn't painted yet (a case is painted once: `pic_name`) and writes the list (`write`). `text` is made only
/// when a case has to be painted. Returns whether the Java side must draw again, and how many cases were painted.
pub fn make(dir: &Path, kids: bool, wanted: &[Wanted], text: &mut Option<crate::text::Text>) -> std::io::Result<(bool, usize)> {
    let mut pics = Vec::new();
    let mut games = Vec::new();
    for w in wanted {
        let r = &w.game;
        let (case, icon) = (pic_name("case", r, w.cover.as_deref(), &w.system_name), pic_name("icon", r, w.cover.as_deref(), &w.system_name));
        let (case, icon) = if dir.join(&case).exists() && dir.join(&icon).exists() {
            (case, icon)
        } else {
            let art = w.cover.as_deref().and_then(crate::image::load_image);
            let text = text.get_or_insert_with(crate::text::Text::new);
            let pic = case_pic(text, &r.system, &w.system_name, &r.name, art.as_ref(), w.stripe);
            match (png(&pic), png(&icon_pic(&pic))) {
                (Some(c), Some(i)) => {
                    pics.push((case.clone(), c));
                    pics.push((icon.clone(), i));
                    (case, icon)
                }
                _ => (String::new(), String::new()),
            }
        };
        games.push(Entry { system: r.system.clone(), system_name: w.system_name.clone(), name: r.name.clone(), path: r.path.clone(), action: w.action, case, icon });
    }
    let feed = Feed { version: VERSION, kids, games };
    let changed = write(dir, &feed, &pics)?;
    Ok((changed || dir.join(SHORTCUTS_PENDING).exists(), pics.len() / 2))
}

static PUBLISH_TURN: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static PUBLISHING: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// `make` on a thread, one at a time and the newest last: a list asked for while an older one is still being made is the
/// one that ends on disk (review 03.12.: an older thread finishing after Kids Mode's list put a grown-up's game back). `done`
/// runs after a list that changed (the Java side draws then).
pub fn publish(dir: PathBuf, kids: bool, wanted: Vec<Wanted>, done: impl FnOnce(usize, usize) + Send + 'static) {
    use std::sync::atomic::Ordering;
    let turn = PUBLISH_TURN.fetch_add(1, Ordering::SeqCst) + 1;
    std::thread::spawn(move || {
        let _one = PUBLISHING.lock().unwrap_or_else(|p| p.into_inner());
        if PUBLISH_TURN.load(Ordering::SeqCst) != turn {
            return;
        }
        let mut text = None;
        match make(&dir, kids, &wanted, &mut text) {
            Ok((true, painted)) => done(wanted.len(), painted),
            Ok((false, _)) => {}
            Err(e) => eprintln!("continue: list not written: {e}"),
        }
    });
}

/// Writes the list, after the pictures it names, and removes the pictures no list names any more. Written only when it
/// changed (`true`): an unchanged list doesn't wake the widget.
pub fn write(dir: &Path, feed: &Feed, pics: &[(String, Vec<u8>)]) -> std::io::Result<bool> {
    std::fs::create_dir_all(dir)?;
    for (name, bytes) in pics {
        crate::fsutil::write_atomic(&dir.join(name), bytes)?;
    }
    let path = dir.join(FILE);
    let bytes = serde_json::to_vec_pretty(feed).map_err(std::io::Error::other)?;
    let changed = std::fs::read(&path).ok().as_deref() != Some(bytes.as_slice());
    if changed {
        crate::fsutil::write_atomic(&path, &bytes)?;
    }
    let named: Vec<&str> = feed.games.iter().flat_map(|g| [g.case.as_str(), g.icon.as_str()]).collect();
    for e in std::fs::read_dir(dir)?.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        if name.ends_with(".png") && !named.contains(&name.as_str()) {
            let _ = std::fs::remove_file(e.path());
        }
    }
    Ok(changed)
}

/// What a tap on the home screen asked for, as the view decides it.
#[derive(Debug)]
pub enum Pick<'a> {
    /// Start it as Continue on the shelf does.
    Start(&'a Recent),
    /// The shelf instead, and why (logged; `shelf_note` says it to the player when the list named the game).
    Shelf(&'static str),
}

/// The game a tap asked for (`asked`: its path), checked against what the view would offer now (`offered`, from `games`):
/// only a game on that list starts. Another app can open the view with any path (the Activity is exported, as the
/// launcher's is), and a game hidden, deleted or not picked for Kids Mode since the widget was drawn must not start
/// either. Kids Mode's time being up starts nothing (`kids_resume` does the same; the mode's page says it).
pub fn pick<'a>(asked: &Path, offered: &[&'a Recent], kids_time_up: bool) -> Pick<'a> {
    if kids_time_up {
        return Pick::Shelf("kids mode: the time is up");
    }
    match offered.iter().find(|r| r.path == asked) {
        Some(r) => Pick::Start(r),
        None => Pick::Shelf("not on the shelf's Continue list now"),
    }
}

/// The shelf's notice when a game the home screen showed (`feed`, the list as last written) can't start now: it was
/// moved, its card is out, or it was hidden. None for a path the list never named (another app's): nothing to say.
pub fn shelf_note(feed: &Feed, asked: &Path) -> Option<String> {
    feed.games.iter().find(|g| g.path == asked).map(|g| format!("{} isn't on your shelf right now.", g.name))
}

/// The list as last written; an unreadable one is empty.
pub fn read(dir: &Path) -> Feed {
    std::fs::read(dir.join(FILE)).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn recent(system: &str, name: &str, path: &str, at: u64) -> Recent {
        Recent { system: system.into(), name: name.into(), path: PathBuf::from(path), last_played: at, play_secs: 60, frozen: None }
    }

    fn list() -> Vec<Recent> {
        vec![
            recent("snes", "Super Metroid", "/r/snes/sm.sfc", 50),
            recent("gba", "Advance Wars", "/r/gba/aw.gba", 40),
            recent("gb", "Tetris", "/r/gb/tetris.gb", 30),
            recent("psp", "Patapon", "/r/psp/patapon.iso", 20),
            recent("nes", "Zelda", "/r/nes/zelda.nes", 10),
        ]
    }

    fn paths(games: &[&Recent]) -> Vec<String> {
        games.iter().map(|r| r.path.display().to_string()).collect()
    }

    fn entry(r: &Recent, case: &str) -> Entry {
        Entry { system: r.system.clone(), system_name: r.system.to_uppercase(), name: r.name.clone(), path: r.path.clone(), action: Action::Play, case: case.into(), icon: String::new() }
    }

    #[test]
    fn newest_four_the_shelf_shows() {
        let l = list();
        let g = games(&l, None, |r| r.system != "gba", None);
        assert_eq!(paths(&g), ["/r/snes/sm.sfc", "/r/gb/tetris.gb", "/r/psp/patapon.iso", "/r/nes/zelda.nes"], "a hidden game is no shortcut");
    }

    #[test]
    fn the_game_that_runs_comes_first_and_once() {
        let l = list();
        let playing = recent("psp", "Patapon", "/r/psp/patapon.iso", 0);
        let g = games(&l, Some(&playing), |_| true, None);
        assert_eq!(paths(&g), ["/r/psp/patapon.iso", "/r/snes/sm.sfc", "/r/gba/aw.gba", "/r/gb/tetris.gb"]);
        let new = recent("n64", "Mario 64", "/r/n64/m.z64", 0);
        assert_eq!(games(&l, Some(&new), |_| true, None).len(), MAX);
    }

    #[test]
    fn kids_mode_shows_only_picked_games() {
        let l = list();
        let picked = vec![PathBuf::from("/r/gb/tetris.gb"), PathBuf::from("/r/nes/zelda.nes")];
        let g = games(&l, None, |_| true, Some(&picked));
        assert_eq!(paths(&g), ["/r/gb/tetris.gb", "/r/nes/zelda.nes"]);
        let playing = recent("snes", "Super Metroid", "/r/snes/sm.sfc", 0);
        assert_eq!(paths(&games(&l, Some(&playing), |_| true, Some(&picked))), ["/r/gb/tetris.gb", "/r/nes/zelda.nes"], "a grown-up's game that runs is no kids' shortcut");
        let none: Vec<PathBuf> = Vec::new();
        assert!(games(&l, None, |_| true, Some(&none)).is_empty(), "nothing picked: the empty state, never a grown-up's game");
    }

    #[test]
    fn a_tap_starts_only_a_game_on_the_list() {
        let l = list();
        let g = games(&l, None, |r| r.system != "gba", None);
        assert!(matches!(pick(Path::new("/r/gb/tetris.gb"), &g, false), Pick::Start(r) if r.path == l[2].path));
        assert!(matches!(pick(Path::new("/r/gba/aw.gba"), &g, false), Pick::Shelf(_)), "hidden since the widget was drawn");
        assert!(matches!(pick(Path::new("/sdcard/Download/evil.sfc"), &g, false), Pick::Shelf(_)), "any path from another app");
        assert!(matches!(pick(Path::new("/r/gb/tetris.gb"), &g, true), Pick::Shelf(_)), "kids mode's time is up");
    }

    #[test]
    fn a_game_that_is_gone_is_said_on_the_shelf() {
        let l = list();
        let feed = Feed { version: VERSION, kids: false, games: vec![entry(&l[1], "")] };
        assert_eq!(shelf_note(&feed, Path::new("/r/gba/aw.gba")).as_deref(), Some("Advance Wars isn't on your shelf right now."));
        assert_eq!(shelf_note(&feed, Path::new("/sdcard/Download/evil.sfc")), None, "another app's path: nothing to say");
    }

    #[test]
    fn list_and_pictures_are_written_and_old_pictures_go() {
        let dir = tempfile::tempdir().unwrap();
        let l = list();
        let one = Feed { version: VERSION, kids: false, games: vec![entry(&l[0], "case-a.png")] };
        assert!(write(dir.path(), &one, &[("case-a.png".into(), vec![1, 2, 3])]).unwrap());
        assert!(!write(dir.path(), &one, &[]).unwrap(), "unchanged: the widget isn't woken");
        assert_eq!(read(dir.path()), one);
        assert!(dir.path().join("case-a.png").exists());
        let empty = Feed { version: VERSION, kids: true, games: vec![] };
        assert!(write(dir.path(), &empty, &[]).unwrap());
        assert!(!dir.path().join("case-a.png").exists(), "a case no list names is removed");
        let text = std::fs::read_to_string(dir.path().join(FILE)).unwrap();
        assert!(text.contains("\"games\": []"), "no games is written too, so the widget shows its empty state: {text}");
        assert_eq!(read(&dir.path().join("nowhere")), Feed::default(), "no list yet: empty");
    }

    #[test]
    fn pictures_get_a_new_name_when_the_case_changes() {
        let l = list();
        let a = pic_name("case", &l[0], None, "SNES");
        assert_eq!(a, pic_name("case", &l[0], None, "SNES"));
        assert_ne!(a, pic_name("case", &l[0], Some(Path::new("/c/sm.png")), "SNES"), "box art came");
        let mut renamed = l[0].clone();
        renamed.name = "Super Metroid (USA)".into();
        assert_ne!(a, pic_name("case", &renamed, None, "SNES"));
        assert!(a.starts_with("case-") && a.ends_with(".png"));
    }

    #[test]
    fn make_paints_once_and_hands_over_again_while_shortcuts_wait() {
        let dir = tempfile::tempdir().unwrap();
        let l = list();
        let wanted: Vec<Wanted> = l[..2].iter().map(|r| Wanted { game: r.clone(), system_name: r.system.to_uppercase(), cover: None, action: Action::Play, stripe: 0x336699 }).collect();
        let mut text = None;
        assert_eq!(make(dir.path(), false, &wanted, &mut text).unwrap(), (true, 2));
        let made = read(dir.path());
        assert_eq!(made.games.len(), 2);
        assert!(made.games.iter().all(|g| dir.path().join(&g.case).exists() && dir.path().join(&g.icon).exists()));
        let mut none = None;
        assert_eq!(make(dir.path(), false, &wanted, &mut none).unwrap(), (false, 0), "painted once, unchanged list: nothing to draw");
        assert!(none.is_none(), "no case painted: no text made");
        std::fs::write(dir.path().join(SHORTCUTS_PENDING), b"").unwrap();
        assert_eq!(make(dir.path(), false, &wanted, &mut none).unwrap(), (true, 0), "Android made the shortcuts wait: handed over again");
    }

    /// The pictures are the shelf's cases: a case with box art and the home-made one without, the right height, opaque
    /// where the case is; the icon keeps the case inside the safe zone on the dark ground.
    #[test]
    fn cases_and_icons_are_painted_like_the_shelf() {
        let mut text = crate::text::Text::new();
        let mut cover = crate::image::Image { w: 120, h: 160, px: vec![0x2050c0; 120 * 160] };
        cover.px[0] = 0xffffff;
        for (system, art) in [("snes", true), ("psx", true), ("ps2", false), ("gba", false)] {
            let pic = case_pic(&mut text, system, "SYS", "Super Metroid", art.then_some(&cover), 0x7a6cb0);
            assert!((CASE_H - 2..=CASE_H + 2).contains(&pic.h), "{system}: {}x{}", pic.w, pic.h);
            assert!(pic.w > 50 && pic.w <= 2 * CASE_H, "{system}: {}x{}", pic.w, pic.h);
            let centre = pic.px[(pic.h / 2 * pic.w + pic.w / 2) as usize];
            assert_eq!(centre >> 24, 0xff, "{system}: the case is solid in the middle");
            let icon = icon_pic(&pic);
            assert_eq!((icon.w, icon.h), (ICON, ICON));
            assert_eq!(icon.px[0], ICON_GROUND, "{system}: the corner is the ground, the mask cuts nothing of the case");
            // Everything of the case is inside the circle a round mask keeps (radius 64 px), 10 px to spare.
            for y in 0..ICON {
                for x in 0..ICON {
                    let (dx, dy) = (x as f32 + 0.5 - 96.0, y as f32 + 0.5 - 96.0);
                    if (dx * dx + dy * dy).sqrt() > 54.0 {
                        assert_eq!(icon.px[(y * ICON + x) as usize], ICON_GROUND, "{system}: case outside the round mask's circle at {x},{y}");
                    }
                }
            }
            assert_eq!(icon.px[(ICON / 2 * ICON + ICON / 2) as usize] >> 24, 0xff);
            let bytes = png(&pic).unwrap();
            assert_eq!(&bytes[1..4], b"PNG");
            // To look at them: POCKETUI_CONTINUE_DUMP=<folder> writes the cases and icons there.
            if let Some(dir) = std::env::var_os("POCKETUI_CONTINUE_DUMP") {
                let dir = PathBuf::from(dir);
                std::fs::write(dir.join(format!("case-{system}.png")), &bytes).unwrap();
                std::fs::write(dir.join(format!("icon-{system}.png")), png(&icon).unwrap()).unwrap();
            }
        }
    }
}
