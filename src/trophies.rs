//! Trophies: a cup for every game with RetroAchievements progress, from the tallies pocket-ui already keeps
//! (`achievements::snapshot::Summary`, `<data>/achievements/users/<account>/games/<system>/<rom>.json`, written after playing and by the
//! lookup on Wi-Fi). Offline and softcore only: bronze for the first achievement, silver for half of the set, gold for
//! all of it (the same "all" as the golden "100 %" sticker). Shown on the Cabinet's Trophies shelf and at the end of a
//! console's shelf in the Shelf look (Settings › Look › Cozy extras › Trophies).
//!
//! Pure apart from reading the tallies' folders: one `read_dir` per console folder, not a file per game.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use crate::achievements::snapshot::Summary;

/// How far a game's set is: what its cup is made of. Ordered: a better cup compares greater.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Tier {
    Bronze,
    Silver,
    Gold,
}

impl Tier {
    /// English, as the tables translate it ("Gold · every achievement").
    pub fn english(self) -> &'static str {
        match self {
            Tier::Bronze => "Bronze · first achievement",
            Tier::Silver => "Silver · half of the achievements",
            Tier::Gold => "Gold · every achievement",
        }
    }
}

/// The cup a tally earns: none without a set or without an unlock (never a cup for a game not played with achievements).
pub fn tier(s: &Summary) -> Option<Tier> {
    if s.game_id == 0 || s.total == 0 || s.unlocked == 0 {
        return None;
    }
    let unlocked = s.unlocked.min(s.total);
    Some(if unlocked == s.total {
        Tier::Gold
    } else if unlocked * 2 >= s.total {
        Tier::Silver
    } else {
        Tier::Bronze
    })
}

/// One game's cup.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Cup {
    pub system: String,
    pub rom: PathBuf,
    pub name: String,
    pub tier: Tier,
    /// Unix seconds the tally was last renewed: the newest cups come first.
    pub updated: u64,
}

/// Every kept tally: (tally folder, file stem) → tally. One `read_dir` per folder of the signed-in account's tallies (`snapshot::tally_roots`)
/// (only games played or looked up have a tally there).
pub fn kept(data_dir: &Path) -> HashMap<(String, String), Summary> {
    let mut out = HashMap::new();
    // The signed-in account's tallies only (`snapshot::tally_roots`), never another account's.
    for root in crate::achievements::snapshot::tally_roots(data_dir) {
        kept_in(&root, &mut out);
    }
    out
}

fn kept_in(root: &Path, out: &mut HashMap<(String, String), Summary>) {
    let Ok(folders) = std::fs::read_dir(root) else { return };
    for f in folders.flatten() {
        let Some(system) = f.file_name().to_str().map(str::to_string) else { continue };
        let Ok(dir) = std::fs::read_dir(f.path()) else { continue };
        for e in dir.flatten() {
            let path = e.path();
            if path.extension().and_then(|x| x.to_str()) != Some("json") {
                continue;
            }
            let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else { continue };
            if let Some(s) = std::fs::read(&path).ok().and_then(|b| serde_json::from_slice::<Summary>(&b).ok()) {
                out.insert((system.clone(), stem.to_string()), s);
            }
        }
    }
}

/// The kept tallies' folders as last read, with each folder's modification time: [`kept_again`] reads a folder again only
/// when it changed (a tally is written by renaming a new file into place, which changes its folder's time), so the
/// shelves' look every 20 s is one `stat` per console, not a read of every file (slow SD cards).
#[derive(Default, Debug)]
pub struct Kept {
    folders: HashMap<std::path::PathBuf, (std::time::SystemTime, Vec<(String, Summary)>)>,
    /// When every folder was last read whole: a FAT card's folder times are coarse (two seconds), so a tally renewed
    /// within that time of the read would keep the old one; every [`REREAD`] everything is read again.
    full: Option<std::time::Instant>,
}

/// How often [`Kept::again`] reads every folder whatever their times say.
pub const REREAD: std::time::Duration = std::time::Duration::from_secs(300);

impl Kept {
    /// Every kept tally as [`kept`] gives it, reading only the folders that changed since the last call (and all of
    /// them every [`REREAD`]).
    pub fn again(&mut self, data_dir: &Path) -> HashMap<(String, String), Summary> {
        self.again_at(data_dir, std::time::Instant::now())
    }

    /// [`again`](Self::again) at `now`.
    pub fn again_at(&mut self, data_dir: &Path, now: std::time::Instant) -> HashMap<(String, String), Summary> {
        if self.full.is_none_or(|at| now.saturating_duration_since(at) >= REREAD) {
            self.folders.clear();
            self.full = Some(now);
        }
        let roots = crate::achievements::snapshot::tally_roots(data_dir);
        let mut seen = std::collections::HashSet::new();
        for root in &roots {
            let Ok(folders) = std::fs::read_dir(root) else { continue };
            for f in folders.flatten() {
                let folder = f.path();
                let Ok(time) = f.metadata().and_then(|m| m.modified()) else { continue };
                seen.insert(folder.clone());
                if self.folders.get(&folder).is_some_and(|(t, _)| *t == time) {
                    continue;
                }
                let mut list = Vec::new();
                if let Ok(dir) = std::fs::read_dir(&folder) {
                    for e in dir.flatten() {
                        let path = e.path();
                        if path.extension().and_then(|x| x.to_str()) != Some("json") {
                            continue;
                        }
                        let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else { continue };
                        if let Some(s) = std::fs::read(&path).ok().and_then(|b| serde_json::from_slice::<Summary>(&b).ok()) {
                            list.push((stem.to_string(), s));
                        }
                    }
                }
                self.folders.insert(folder, (time, list));
            }
        }
        // Another account's folders (signed in as someone else since) go.
        self.folders.retain(|f, _| seen.contains(f));
        let mut out = HashMap::new();
        for root in &roots {
            for (folder, (_, list)) in self.folders.iter().filter(|(f, _)| f.parent() == Some(root.as_path())) {
                let Some(system) = folder.file_name().and_then(|n| n.to_str()) else { continue };
                for (stem, s) in list {
                    out.insert((system.to_string(), stem.clone()), s.clone());
                }
            }
        }
        out
    }
}

/// The cups of `games` ((system, rom, name) as the library has them), from the kept tallies `kept` (see [`kept`]; the
/// tally folder is the game's own system, `region_pairs::own_system`). A game listed twice gets one cup.
pub fn cups<'a>(kept: &HashMap<(String, String), Summary>, games: impl Iterator<Item = (&'a str, &'a Path, &'a str)>) -> Vec<Cup> {
    let mut out: Vec<Cup> = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for (system, rom, name) in games {
        if !seen.insert(rom.to_path_buf()) {
            continue;
        }
        let folder = crate::region_pairs::own_system(system, rom);
        let Some(stem) = rom.file_stem().and_then(|s| s.to_str()) else { continue };
        // Its own folder's, and the other Android view's for a folder of another name (`snapshot::other_view_for`): the newer.
        let mine = kept.get(&(folder.to_string(), stem.to_string()));
        let other = crate::achievements::snapshot::other_view_for(folder, rom).and_then(|o| kept.get(&(o.to_string(), stem.to_string())));
        let s = match (mine, other) {
            (Some(m), Some(o)) => if o.updated > m.updated { o } else { m },
            (Some(m), None) => m,
            (None, Some(o)) => o,
            (None, None) => continue,
        };
        if let Some(tier) = tier(s) {
            out.push(Cup { system: system.to_string(), rom: rom.to_path_buf(), name: name.to_string(), tier, updated: s.updated });
        }
    }
    order(out)
}

/// A key of the cups for "did they change": their games, tiers and times.
pub fn key(cups: &[Cup]) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    for c in cups {
        c.rom.hash(&mut h);
        c.tier.hash(&mut h);
        c.updated.hash(&mut h);
    }
    h.finish()
}

/// Grouped by console, the console with the newest cup first; within a console the best cup first, then the newest.
pub fn order(mut cups: Vec<Cup>) -> Vec<Cup> {
    let mut newest: HashMap<String, u64> = HashMap::new();
    for c in &cups {
        let n = newest.entry(c.system.clone()).or_default();
        *n = (*n).max(c.updated);
    }
    cups.sort_by(|a, b| {
        newest[&b.system]
            .cmp(&newest[&a.system])
            .then_with(|| a.system.cmp(&b.system))
            .then_with(|| b.tier.cmp(&a.tier))
            .then_with(|| b.updated.cmp(&a.updated))
            .then_with(|| a.name.cmp(&b.name))
    });
    cups
}

/// The consoles of `cups` in their order with how many cups each has: the plaques' names and counts.
pub fn groups(cups: &[Cup]) -> Vec<(String, usize)> {
    let mut out: Vec<(String, usize)> = Vec::new();
    for c in cups {
        match out.last_mut() {
            Some((s, n)) if *s == c.system => *n += 1,
            _ => out.push((c.system.clone(), 1)),
        }
    }
    out
}

/// The cups the player has been shown: each game's tier then (`<data>/achievements/trophies-seen`, a line per game:
/// tier number, a tab, the ROM's path).
pub type Seen = HashMap<PathBuf, Tier>;

/// The newest cup that is new to the player: a game without a cup before, or with a better one now. A tally renewed
/// without a better cup (played again, looked up on Wi-Fi) is no new cup.
pub fn newest_new<'a>(cups: &'a [Cup], seen: &Seen) -> Option<&'a Cup> {
    cups.iter().filter(|c| seen.get(&c.rom).is_none_or(|t| *t < c.tier)).max_by_key(|c| (c.updated, c.tier))
}

/// `seen` as kept on disk.
pub fn seen_text(seen: &Seen) -> String {
    let mut lines: Vec<String> = seen.iter().map(|(rom, t)| format!("{}\t{}", *t as u8, rom.display())).collect();
    lines.sort();
    lines.join("\n")
}

/// The kept text read back; a line that doesn't read is left out.
pub fn seen_parse(text: &str) -> Seen {
    text.lines()
        .filter_map(|l| {
            let (t, rom) = l.split_once('\t')?;
            let tier = match t {
                "0" => Tier::Bronze,
                "1" => Tier::Silver,
                "2" => Tier::Gold,
                _ => return None,
            };
            Some((PathBuf::from(rom), tier))
        })
        .collect()
}

/// The wood plaque's dark plate in `trophy_plaque.png` (x, y, w, h in its pixels): painted in the console's colours.
const PLATE: (u32, u32, u32, u32) = (7, 17, 13, 13);

/// A console's body and accent colours for its plaque's plate: plain colours, no logos. Unknown consoles get dark wood
/// and brass.
pub fn livery(system: &str) -> (u32, u32) {
    match system {
        "snes" | "sfc" => (0xaaa8b2, 0x6c5caa),
        "nes" | "fc" | "famicom" => (0xc8c4bc, 0xb02a2a),
        "n64" => (0x343438, 0x287c3c),
        "gba" => (0x483aa0, 0xbebed2),
        "gb" => (0xc4c4b8, 0x78285a),
        "gbc" => (0x7a3a9a, 0xe0c040),
        "megadrive" | "genesis" => (0x18181a, 0xbe2828),
        "psx" => (0xb6b4b0, 0x5a5a60),
        "ps2" | "psp" => (0x1c1c22, 0x3a5ab4),
        "nds" => (0xc8c8cc, 0x404048),
        "gc" | "gamecube" => (0x4a3a8a, 0x9a9aa6),
        "dreamcast" | "saturn" => (0xd4d2cc, 0xd06020),
        _ => (0x3c3228, 0xc8a050),
    }
}

/// A console's plaque (`assets/media/props/trophy_plaque.png`, a museum award plaque converted by PixelLab) with its
/// plate in the console's colours, `f` screen pixels a pixel (nearest: pixel art stays pixel art).
pub fn plaque(system: &str, f: f32) -> crate::cabinet_art::Pic {
    static SPRITE: std::sync::OnceLock<Option<crate::system_art::Sprite>> = std::sync::OnceLock::new();
    let Some(sp) = SPRITE.get_or_init(|| crate::system_art::decode(include_bytes!("../assets/media/props/trophy_plaque.png"))) else {
        return crate::cabinet_art::Pic::new(1, 1, 0);
    };
    let (body, accent) = livery(system);
    let (px0, py0, pw, ph) = PLATE;
    let mut px = sp.px.clone();
    for y in py0..py0 + ph {
        for x in px0..px0 + pw {
            let i = (y * sp.w + x) as usize;
            if px[i] >> 24 == 0 {
                continue;
            }
            let c = if y == py0 { accent } else { shade(body, 1.0 - 0.2 * (y - py0) as f32 / ph as f32) };
            px[i] = 0xff00_0000 | c;
        }
    }
    let (w, h) = (((sp.w as f32) * f).round().max(1.0) as i32, ((sp.h as f32) * f).round().max(1.0) as i32);
    let mut out = vec![0u32; (w * h) as usize];
    for y in 0..h {
        let sy = ((y as f32 / f) as u32).min(sp.h - 1);
        for x in 0..w {
            let sx = ((x as f32 / f) as u32).min(sp.w - 1);
            out[(y * w + x) as usize] = px[(sy * sp.w + sx) as usize];
        }
    }
    crate::cabinet_art::Pic::of(w, h, out)
}

fn shade(rgb: u32, k: f32) -> u32 {
    let ch = |s: u32| (((rgb >> s) & 0xff) as f32 * k).round().clamp(0.0, 255.0) as u32;
    ch(16) << 16 | ch(8) << 8 | ch(0)
}

// ---- a new cup's arrival ------------------------------------------------------------------------------------------

use crate::cabinet_art::{self as art, Pic};
use crate::gfx::Canvas;

/// How long a new cup's arrival lasts, in seconds.
pub const ARRIVAL: f32 = 2.0;

/// The cup `cup` arriving, `t` seconds in, its slot's left edge at `x` on the floor `floor`, `f` screen pixels a cup
/// pixel: it falls the last six pixels and settles with one small bounce (never fades in), the warm light comes up
/// behind it in rings, a light sweep runs over its metal, three stars glint on its brightest spots as the sweep passes
/// them, five embers drift up. Everything on the cup's own pixel grid.
#[allow(clippy::too_many_arguments)]
pub fn paint_arrival(c: &mut Canvas, cup: &Pic, x: i32, floor: i32, f: f32, t: f32, clip: (i32, i32), spots: &[(i32, i32)]) {
    let ease = |v: f32| {
        let v = v.clamp(0.0, 1.0);
        v * v * (3.0 - 2.0 * v)
    };
    let env = |a: f32, b: f32, cc: f32, d: f32| {
        if t < a || t > d {
            0.0
        } else if t < b {
            ease((t - a) / (b - a))
        } else if t < cc {
            1.0
        } else {
            1.0 - ease((t - cc) / (d - cc))
        }
    };
    let drop = if t < 0.22 {
        6.0 * (1.0 - (t / 0.22).powi(2))
    } else if t < 0.36 {
        (((t - 0.22) / 0.14) * std::f32::consts::PI).sin()
    } else {
        0.0
    };
    let (cx, cy) = (x + cup.w / 2, floor - cup.h / 2);
    // The warm light behind it on the back wall (stepped rings, `art::glow`).
    art::glow(c, cx, cy + cup.h / 8, cup.w * 9 / 10, cup.h * 7 / 10, 0xffc070, 0.32 * env(0.2, 0.45, 1.1, 1.9));
    // The sweep: a slanted band over the metal, brighter the brighter the pixel already is.
    let pos = (t - 0.40) / 0.45;
    let y = floor - cup.h - (drop * f).round() as i32;
    if (0.0..=1.0).contains(&pos) {
        art::blit(c, &sweep(cup, pos, f), x, y, 256, clip);
    } else {
        art::blit(c, cup, x, y, 256, clip);
    }
    // Stars on the three brightest spots (`glints`), each when the sweep reaches it.
    for (k, &(hx, hy)) in spots.iter().enumerate() {
        let reach = 0.40 + 0.45 * ((hx as f32 + (cup.h - hy) as f32 * 0.55) / (cup.w as f32 + cup.h as f32 * 0.55)).clamp(0.0, 1.0);
        let p = (t - reach - k as f32 * 0.04) / 0.36;
        if (0.0..=1.0).contains(&p) {
            star(c, x + hx as i32, y + hy, (p * std::f32::consts::PI).sin(), f, clip);
        }
    }
    // Embers.
    let px = (2.0 * f).round().max(2.0) as i32;
    for m in 0..5u32 {
        let r = |k: u32| ((m.wrapping_mul(2654435761).wrapping_add(k.wrapping_mul(40503))) >> 8 & 0xffff) as f32 / 65535.0;
        let (t0, life) = (0.5 + 0.4 * r(1), 0.9 + 0.3 * r(2));
        let u = (t - t0) / life;
        if (0.0..=1.0).contains(&u) && (t * 12.0) as u32 % 5 != m % 5 {
            let ex = cx + ((r(3) - 0.5) * 36.0 * f) as i32 + ((u * 5.0 + m as f32).sin() * 2.0 * f) as i32;
            let ey = floor - (cup.h as f32 * 0.3) as i32 - (u * (18.0 + 12.0 * r(4)) * f) as i32;
            if ey > clip.0 && ey + px < clip.1 {
                let a = (255.0 * (2.5 * (u * std::f32::consts::PI).sin()).min(1.0)) as u32;
                c.rect(ex, ey, px, px, crate::gfx::mix(c.get(ex, ey), 0xffd68c, a));
            }
        }
    }
}

/// The cup with a slanted light band at `pos` (0..1 across it): each pixel brightened by how bright it already is, so
/// the metal catches the light and the dark wood and outline barely; the band moves in whole cup pixels.
fn sweep(cup: &Pic, pos: f32, f: f32) -> Pic {
    let mut out = cup.clone();
    let (w, h) = (cup.w as f32 / f, cup.h as f32 / f);
    let width = 4.5;
    let span = w + h * 0.55 + 2.0 * width;
    let at = -width + pos * span;
    for y in 0..cup.h {
        let ty = (y as f32 / f).floor();
        for x in 0..cup.w {
            let i = (y * cup.w + x) as usize;
            let p = cup.px[i];
            if p >> 24 == 0 {
                continue;
            }
            let tx = (x as f32 / f).floor();
            let d = (tx + (h - ty) * 0.55 - at).abs();
            if d >= width {
                continue;
            }
            let band = (1.0 - d / width).powf(1.5);
            let lum = (((p >> 16) & 0xff) + ((p >> 8) & 0xff) + (p & 0xff)) as f32 / 765.0;
            let k = (band * ((lum - 0.18) * 1.6).clamp(0.0, 1.0) * 255.0) as u32;
            out.px[i] = 0xff00_0000 | (crate::gfx::mix(p & 0xff_ffff, 0xfffcec, k) & 0xff_ffff);
        }
    }
    out
}

/// The cup's three brightest spots, spread out, the higher ones first (screen pixels in the picture).
pub fn glints(cup: &Pic, f: f32) -> Vec<(i32, i32)> {
    let mut spots: Vec<(f32, i32, i32)> = Vec::new();
    for y in 0..cup.h {
        for x in 0..cup.w {
            let p = cup.px[(y * cup.w + x) as usize];
            if p >> 24 == 0 {
                continue;
            }
            let lum = (((p >> 16) & 0xff) + ((p >> 8) & 0xff) + (p & 0xff)) as f32 / 3.0;
            spots.push((lum + 40.0 * (1.0 - y as f32 / cup.h as f32), x, y));
        }
    }
    spots.sort_by(|a, b| b.0.total_cmp(&a.0));
    let min = (12.0 * f) as i32;
    let mut out: Vec<(i32, i32)> = Vec::new();
    for (_, x, y) in spots {
        if out.iter().all(|(ox, oy)| (ox - x).pow(2) + (oy - y).pow(2) >= min * min) {
            out.push((x, y));
            if out.len() == 3 {
                break;
            }
        }
    }
    out
}

/// A four-point star in whole cup pixels: a dot, a cross, then longer arms with faint tips, as `k` (0..1) grows.
fn star(c: &mut Canvas, x: i32, y: i32, k: f32, f: f32, clip: (i32, i32)) {
    let p = f.round().max(1.0) as i32;
    let arm = (k * 4.0).round() as i32;
    let mut dot = |dx: i32, dy: i32, col: u32| {
        let (sx, sy) = (x + dx * p - p / 2, y + dy * p - p / 2);
        if sy >= clip.0 && sy + p <= clip.1 {
            c.rect(sx, sy, p, p, col);
        }
    };
    dot(0, 0, 0xfffff4);
    for d in 1..=arm {
        let col = if d == arm && arm > 2 { 0xd0a064 } else { 0xffecaa };
        dot(d, 0, col);
        dot(-d, 0, col);
        dot(0, d, col);
        dot(0, -d, col);
    }
    if arm >= 3 {
        for (dx, dy) in [(1, 1), (-1, 1), (1, -1), (-1, -1)] {
            dot(dx, dy, 0xffecaa);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::TestDir;

    fn tally(unlocked: u32, total: u32, updated: u64) -> Summary {
        Summary { game_id: 7, total, unlocked, updated, ..Default::default() }
    }

    #[test]
    fn the_cup_grows_with_the_set() {
        assert_eq!(tier(&tally(1, 60, 0)), Some(Tier::Bronze));
        assert_eq!(tier(&tally(29, 60, 0)), Some(Tier::Bronze));
        assert_eq!(tier(&tally(30, 60, 0)), Some(Tier::Silver), "half the set is silver");
        assert_eq!(tier(&tally(59, 60, 0)), Some(Tier::Silver));
        assert_eq!(tier(&tally(60, 60, 0)), Some(Tier::Gold));
        assert_eq!(tier(&tally(70, 60, 0)), Some(Tier::Gold), "a set made smaller: still all of it");
        assert_eq!(tier(&tally(1, 1, 0)), Some(Tier::Gold));
        assert_eq!(tier(&tally(1, 3, 0)), Some(Tier::Bronze));
        assert_eq!(tier(&tally(2, 3, 0)), Some(Tier::Silver));
    }

    #[test]
    fn no_cup_without_an_unlock_or_a_set() {
        assert_eq!(tier(&tally(0, 60, 0)), None);
        assert_eq!(tier(&tally(0, 0, 0)), None);
        assert_eq!(tier(&Summary { game_id: 0, total: 60, unlocked: 60, ..Default::default() }), None);
        assert_eq!(tier(&Summary::default()), None);
    }

    /// The cups come from the kept tallies on disk, one per game, grouped by console with the newest console first and
    /// the best cup first inside it; games without a tally or without an unlock have none.
    #[test]
    fn cups_from_the_kept_tallies_grouped_by_console() {
        let d = TestDir::new("trophies");
        let data: &Path = &d;
        let games: Vec<(String, PathBuf, String)> = vec![
            ("snes".into(), "/r/snes/Super Metroid.sfc".into(), "Super Metroid".into()),
            ("snes".into(), "/r/snes/Chrono Trigger.sfc".into(), "Chrono Trigger".into()),
            ("snes".into(), "/r/snes/F-Zero.sfc".into(), "F-Zero".into()),
            ("gba".into(), "/r/gba/Golden Sun.gba".into(), "Golden Sun".into()),
            ("gba".into(), "/r/gba/Minish Cap.gba".into(), "Minish Cap".into()),
            ("n64".into(), "/r/n64/Not Played.z64".into(), "Not Played".into()),
        ];
        let save = |i: usize, s: Summary| s.save(data, &games[i].0, &games[i].1);
        save(0, tally(10, 10, 100));
        save(1, tally(3, 40, 300));
        save(2, tally(0, 20, 900));
        save(3, tally(30, 50, 200));
        save(4, tally(2, 50, 250));
        let kept = kept(data);
        let list = games.iter().chain(games.iter().take(1)).map(|g| (g.0.as_str(), g.1.as_path(), g.2.as_str()));
        let cups = cups(&kept, list);
        let names: Vec<_> = cups.iter().map(|c| (c.name.as_str(), c.tier)).collect();
        assert_eq!(
            names,
            vec![("Super Metroid", Tier::Gold), ("Chrono Trigger", Tier::Bronze), ("Golden Sun", Tier::Silver), ("Minish Cap", Tier::Bronze)],
            "SNES has the newest cup (300), so it comes first; gold before bronze; F-Zero (nothing unlocked) and the unplayed \
             game have none; a game listed twice has one cup"
        );
        assert_eq!(groups(&cups), vec![("snes".to_string(), 2), ("gba".to_string(), 2)]);
        // New to the player: nothing seen yet, the newest; all seen, none; a cup grown since, that one.
        assert_eq!(newest_new(&cups, &Seen::new()).map(|c| c.name.as_str()), Some("Chrono Trigger"));
        let mut seen: Seen = cups.iter().map(|c| (c.rom.clone(), c.tier)).collect();
        assert_eq!(newest_new(&cups, &seen), None, "a renewed tally with the same cup is no new cup");
        seen.insert(PathBuf::from("/r/gba/Golden Sun.gba"), Tier::Bronze);
        assert_eq!(newest_new(&cups, &seen).map(|c| c.name.as_str()), Some("Golden Sun"), "bronze grew to silver");
        assert_eq!(seen_parse(&seen_text(&seen)), seen, "kept and read back the same");
    }

    /// The plaque's plate takes the console's colours (two consoles' plaques differ there, nowhere else), and it scales.
    #[test]
    fn a_plaque_in_its_consoles_colours() {
        let (a, b) = (plaque("snes", 1.0), plaque("megadrive", 1.0));
        assert_eq!((a.w, a.h), (25, 38));
        let differ: Vec<usize> = (0..a.px.len()).filter(|&i| a.px[i] != b.px[i]).collect();
        let (x0, y0, w, h) = PLATE;
        assert!(!differ.is_empty());
        assert!(differ.iter().all(|&i| {
            let (x, y) = ((i % 25) as u32, (i / 25) as u32);
            (x0..x0 + w).contains(&x) && (y0..y0 + h).contains(&y)
        }));
        let big = plaque("snes", 2.5);
        assert_eq!((big.w, big.h), (63, 95));
    }

    /// Read again, the kept tallies are the same as read fresh; a tally renewed in its folder shows (the folder's time
    /// changed), a removed folder's tallies go.
    #[test]
    fn kept_again_reads_only_what_changed_and_misses_nothing() {
        let d = TestDir::new("trophies-kept");
        let data: &Path = &d;
        let rom = PathBuf::from("/r/snes/Super Metroid.sfc");
        tally(3, 10, 1).save(data, "snes", &rom);
        let mut k = Kept::default();
        assert_eq!(k.again(data), kept(data));
        // Renewed: written as pocket-ui writes it (a new file renamed into place).
        std::thread::sleep(std::time::Duration::from_millis(20));
        tally(10, 10, 2).save(data, "snes", &rom);
        let again = k.again(data);
        assert_eq!(again, kept(data));
        assert_eq!(again.values().next().map(|s| s.unlocked), Some(10));
        std::fs::remove_dir_all(Summary::path(data, "snes", &rom).parent().unwrap()).unwrap();
        assert!(k.again(data).is_empty());
        // A tally renewed without its folder's time moving (a FAT card's two seconds): seen at the next whole read.
        let now = std::time::Instant::now();
        tally(3, 10, 3).save(data, "snes", &rom);
        let _ = k.again_at(data, now);
        let dir = Summary::path(data, "snes", &rom).parent().unwrap().to_path_buf();
        let time = std::fs::metadata(&dir).unwrap().modified().unwrap();
        tally(10, 10, 4).save(data, "snes", &rom);
        std::fs::File::open(&dir).unwrap().set_modified(time).unwrap();
        assert_eq!(k.again_at(data, now).values().next().map(|s| s.unlocked), Some(3), "the folder's time didn't move");
        assert_eq!(k.again_at(data, now + REREAD).values().next().map(|s| s.unlocked), Some(10), "the whole read finds it");
    }

    #[test]
    fn no_tallies_no_cups() {
        let d = TestDir::new("trophies-none");
        let kept = kept(&d);
        assert!(kept.is_empty());
        let rom = PathBuf::from("/r/snes/a.sfc");
        assert!(cups(&kept, [("snes", rom.as_path(), "a")].into_iter()).is_empty());
    }
}
