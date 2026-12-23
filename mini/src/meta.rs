//! On-demand game metadata and in-game screenshot lookup for the flippable retail case back (`ui::App::back_of`).
//!
//! Nothing in this module is kept in memory while browsing a shelf: every file is read only when the player turns a
//! case over (`Screen::Back`), and the resulting rendered back picture is dropped as soon as they leave the back.
//!
//! Sources (checked in order):
//! 1. `<data>/screenscraper/facts/<system>/<stem>.json` (written automatically during ScreenScraper runs, localized).
//! 2. `<data>/meta/<system>/<stem>.txt` (compact plain-text snippet exported on ScreenScraper runs or hand-authored).
//! 3. Offline fallback: `<rom_dir>/gamelist.xml` or `<rom_dir>/miyoogamelist.xml` (only the matching `<game>` block is
//!    parsed, bounded to `MAX_XML_BYTES` so large lists never spike RAM on 128 MB handhelds).

use std::path::{Path, PathBuf};

use pocket_ui::screenscraper::{self as sc, Face};
use pocket_ui::screenscraper_facts::{self as sf, Facts};

pub const META_DIR: &str = "meta";
pub const SHOTS_DIR: &str = "shots";
pub const BACKS_DIR: &str = "backs";
pub const SHOT_MAX_W: i32 = 320;
pub const SHOT_MAX_H: i32 = 240;
pub const BACK_MAX_W: i32 = 400;
pub const BACK_MAX_H: i32 = 520;
/// Cap on-demand gamelist XML reads so an oversized file never spikes memory on a 128 MB handheld.
const MAX_XML_BYTES: u64 = 4 * 1024 * 1024;

/// Metadata shown on the back of a retail game case.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Meta {
    pub year: Option<u16>,
    pub genre: String,
    pub developer: String,
    pub publisher: String,
    pub players: String,
    pub synopsis: String,
    /// Optional screenshot path named by an offline gamelist entry.
    pub shot: Option<PathBuf>,
}

impl Meta {
    pub fn is_empty(&self) -> bool {
        self.year.is_none()
            && self.genre.is_empty()
            && self.developer.is_empty()
            && self.publisher.is_empty()
            && self.players.is_empty()
            && self.synopsis.is_empty()
    }

    /// Individual non-empty retail fact parts in display order (`year`, `genre`, `developer`/`publisher`, `players`).
    pub fn fact_parts(&self) -> Vec<String> {
        let mut parts: Vec<String> = Vec::with_capacity(4);
        if let Some(y) = self.year {
            parts.push(y.to_string());
        }
        if !self.genre.is_empty() {
            parts.push(self.genre.clone());
        }
        let maker = if !self.developer.is_empty() { &self.developer } else { &self.publisher };
        if !maker.is_empty() {
            parts.push(maker.clone());
        }
        if !self.players.is_empty() {
            parts.push(format!("{}P", self.players));
        }
        parts
    }

    /// Compact retail facts line for the back header: e.g. `"1995 · RPG · Square"` or `"2001 · Action · 1-2P"`.
    #[cfg(test)]
    pub fn facts_line(&self) -> String {
        self.fact_parts().join(" · ")
    }
}

fn stem_of(rom: &Path) -> &str {
    rom.file_stem().and_then(|s| s.to_str()).unwrap_or("unknown")
}

/// Compact plain-text metadata snippet path: `<data>/meta/<system>/<stem>.txt`.
pub fn meta_path(data_dir: &Path, system: &str, rom: &Path) -> PathBuf {
    data_dir.join(META_DIR).join(system).join(format!("{}.txt", stem_of(rom)))
}

/// Compact scaled back-of-box screenshot path: `<data>/shots/<system>/<stem>.png`.
pub fn shot_path(data_dir: &Path, system: &str, rom: &Path) -> PathBuf {
    data_dir.join(SHOTS_DIR).join(system).join(format!("{}.png", stem_of(rom)))
}

/// Compact scaled scanned retail box-back path: `<data>/backs/<system>/<stem>.png`.
pub fn back_path(data_dir: &Path, system: &str, rom: &Path) -> PathBuf {
    data_dir.join(BACKS_DIR).join(system).join(format!("{}.png", stem_of(rom)))
}

/// On-demand lookup for a real scanned retail box back (`box-2D-back`), checking mini's scaled
/// `<data>/backs/<sys>/<stem>.png`, big pocket-ui's `<data>/boxbacks/<sys>/<stem>.png`, and
/// `<data>/screenscraper/backs/<sys>/<stem>.png` (also `.jpg`/`.jpeg`). Holds 0 bytes in RAM across calls.
pub fn back_art_for(data_dir: &Path, system: &str, rom: &Path) -> Option<PathBuf> {
    let stem = stem_of(rom);
    let dirs = [
        data_dir.join(BACKS_DIR).join(system),
        data_dir.join(Face::BoxBack.folder()).join(system),
        data_dir.join(sc::DIR).join(BACKS_DIR).join(system),
    ];
    for dir in dirs {
        for ext in ["png", "jpg", "jpeg"] {
            let p = dir.join(format!("{stem}.{ext}"));
            if p.is_file() {
                return Some(p);
            }
        }
    }
    None
}

/// Whether a cached retail box-back scan already exists for `rom`.
pub fn has_cached_back(data_dir: &Path, system: &str, rom: &Path) -> bool {
    back_art_for(data_dir, system, rom).is_some()
}

/// Whether a cached in-game screenshot already exists for `rom` (in `shots/`, `snaps/`, or `titles/`).
pub fn has_cached_shot(data_dir: &Path, system: &str, rom: &Path) -> bool {
    shot_path(data_dir, system, rom).is_file()
        || sc::path(data_dir, Face::Snap, system, rom).is_file()
        || sc::path(data_dir, Face::Title, system, rom).is_file()
}

/// Scales `src_png` down to at most `max_w x max_h` (keeping aspect ratio) and writes an RGB PNG atomically to `dest_png`.
fn save_scaled_image(src_png: &Path, dest_png: &Path, max_w: i32, max_h: i32, decode_max: u32) -> bool {
    let Some(img) = crate::coverload::load_with_max(src_png, decode_max) else {
        return false;
    };
    if img.w == 0 || img.h == 0 {
        return false;
    }
    let scaled = if img.w as i32 > max_w || img.h as i32 > max_h {
        let (fw, fh) = img.fit(max_w, max_h);
        img.resized(fw.max(1), fh.max(1))
    } else {
        img
    };
    if let Some(parent) = dest_png.parent() {
        if std::fs::create_dir_all(parent).is_err() {
            return false;
        }
    }
    let tmp = dest_png.with_extension("tmp");
    let ok = (|| -> Option<()> {
        let file = std::io::BufWriter::new(std::fs::File::create(&tmp).ok()?);
        let mut enc = png::Encoder::new(file, scaled.w, scaled.h);
        enc.set_color(png::ColorType::Rgb);
        enc.set_depth(png::BitDepth::Eight);
        let mut wr = enc.write_header().ok()?;
        let rgb: Vec<u8> = scaled.px.iter().flat_map(|p| [(p >> 16) as u8, (p >> 8) as u8, *p as u8]).collect();
        wr.write_image_data(&rgb).ok()?;
        Some(())
    })()
    .is_some();
    if ok && std::fs::rename(&tmp, dest_png).is_ok() {
        true
    } else {
        let _ = std::fs::remove_file(&tmp);
        false
    }
}

/// Scales `src_png` down to at most `320 x 240` (keeping aspect ratio) and writes an RGB PNG atomically to `dest_png`.
pub fn save_scaled_shot(src_png: &Path, dest_png: &Path) -> bool {
    save_scaled_image(src_png, dest_png, SHOT_MAX_W, SHOT_MAX_H, crate::coverload::MAX_EDGE)
}

/// Scales a retail box-back scan down to at most `400 x 520` (keeping aspect ratio) and writes an RGB PNG atomically.
pub fn save_scaled_back(src_png: &Path, dest_png: &Path) -> bool {
    save_scaled_image(src_png, dest_png, BACK_MAX_W, BACK_MAX_H, 1024)
}

/// Writes `<data>/meta/<system>/<stem>.txt` from ScreenScraper's cached `facts` JSON (0 extra network requests).
pub fn export_from_facts(data_dir: &Path, system: &str, rom: &Path, lang: &str) -> bool {
    let Some(facts) = sf::load(data_dir, system, rom) else {
        return false;
    };
    let meta = meta_from_facts(&facts, stem_of(rom), lang);
    if meta.is_empty() {
        return false;
    }
    save_txt(&meta_path(data_dir, system, rom), &meta)
}

fn meta_from_facts(facts: &Facts, stem: &str, lang: &str) -> Meta {
    Meta {
        year: facts.year_for(stem),
        genre: facts.genre_in(lang).unwrap_or_default().to_string(),
        developer: facts.developer.clone(),
        publisher: facts.publisher.clone(),
        players: facts.players.clone(),
        synopsis: facts.text_in(lang).unwrap_or_default().to_string(),
        shot: None,
    }
}

fn single_line(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn save_txt(path: &Path, meta: &Meta) -> bool {
    if let Some(parent) = path.parent() {
        if std::fs::create_dir_all(parent).is_err() {
            return false;
        }
    }
    let mut out = String::new();
    if let Some(y) = meta.year {
        out.push_str(&format!("year={y}\n"));
    }
    if !meta.genre.is_empty() {
        out.push_str(&format!("genre={}\n", single_line(&meta.genre)));
    }
    if !meta.developer.is_empty() {
        out.push_str(&format!("developer={}\n", single_line(&meta.developer)));
    }
    if !meta.publisher.is_empty() {
        out.push_str(&format!("publisher={}\n", single_line(&meta.publisher)));
    }
    if !meta.players.is_empty() {
        out.push_str(&format!("players={}\n", single_line(&meta.players)));
    }
    if !meta.synopsis.is_empty() {
        out.push_str(&format!("synopsis={}\n", single_line(&meta.synopsis)));
    }
    let tmp = path.with_extension("tmp");
    if std::fs::write(&tmp, out.as_bytes()).is_ok() && std::fs::rename(&tmp, path).is_ok() {
        true
    } else {
        let _ = std::fs::remove_file(&tmp);
        false
    }
}

fn load_txt(path: &Path) -> Option<Meta> {
    let text = std::fs::read_to_string(path).ok()?;
    let mut meta = Meta::default();
    for line in text.lines() {
        let Some((k, v)) = line.split_once('=') else { continue };
        let v = v.trim();
        if v.is_empty() {
            continue;
        }
        match k.trim() {
            "year" => meta.year = v.parse::<u16>().ok().filter(|y| (1970..=2100).contains(y)),
            "genre" => meta.genre = v.to_string(),
            "developer" => meta.developer = v.to_string(),
            "publisher" => meta.publisher = v.to_string(),
            "players" => meta.players = v.to_string(),
            "synopsis" | "desc" => meta.synopsis = v.to_string(),
            _ => {}
        }
    }
    (!meta.is_empty()).then_some(meta)
}

fn fill_missing(dst: &mut Meta, src: Meta) {
    if dst.year.is_none() {
        dst.year = src.year;
    }
    if dst.genre.is_empty() {
        dst.genre = src.genre;
    }
    if dst.developer.is_empty() {
        dst.developer = src.developer;
    }
    if dst.publisher.is_empty() {
        dst.publisher = src.publisher;
    }
    if dst.players.is_empty() {
        dst.players = src.players;
    }
    if dst.synopsis.is_empty() {
        dst.synopsis = src.synopsis;
    }
    if dst.shot.is_none() {
        dst.shot = src.shot;
    }
}

/// Scans `<rom_dir>/gamelist.xml` or `<rom_dir>/miyoogamelist.xml` on-demand for the single `<game>` matching `rom`.
fn load_gamelist(rom: &Path) -> Option<Meta> {
    let rom_dir = rom.parent()?;
    let target_name = rom.file_name()?.to_str()?;
    for file in ["gamelist.xml", "miyoogamelist.xml"] {
        let xml_path = rom_dir.join(file);
        let Ok(md) = std::fs::metadata(&xml_path) else { continue };
        if md.len() == 0 || md.len() > MAX_XML_BYTES {
            continue;
        }
        let Ok(bytes) = std::fs::read(&xml_path) else { continue };
        let text = pocket_ui::gamelist::decode(&bytes);
        drop(bytes);
        if let Some(entry) = find_game_in_xml(&text, rom_dir, target_name) {
            let shot = entry.shots.into_iter().find(|p| p.is_file());
            let meta = Meta {
                year: (entry.year != 0).then_some(entry.year),
                genre: entry.genre,
                developer: entry.developer,
                publisher: entry.publisher,
                players: entry.players,
                synopsis: single_line(&entry.desc),
                shot,
            };
            if !meta.is_empty() || meta.shot.is_some() {
                return Some(meta);
            }
        }
    }
    None
}

fn find_game_in_xml(text: &str, rom_dir: &Path, target_name: &str) -> Option<pocket_ui::gamelist::Entry> {
    let mut rest = text;
    let mut ci_match: Option<pocket_ui::gamelist::Entry> = None;
    while let Some(at) = rest.find("<game") {
        let after = &rest[at + "<game".len()..];
        let Some(first) = after.chars().next() else { break };
        if !(first.is_whitespace() || first == '>') {
            rest = after;
            continue;
        }
        let Some(open_end) = after.find('>') else { break };
        if after[..open_end].ends_with('/') {
            rest = &after[open_end + 1..];
            continue;
        }
        let body = &after[open_end + 1..];
        let Some(close) = body.find("</game>") else { break };
        let block_end = at + "<game".len() + open_end + 1 + close + "</game>".len();
        let block = &rest[at..block_end];
        rest = &body[close + "</game>".len()..];
        if block_matches_file(block, target_name, false) {
            if let Some(e) = pocket_ui::gamelist::parse(block, rom_dir).into_iter().next() {
                return Some(e);
            }
        } else if ci_match.is_none() && block_matches_file(block, target_name, true) {
            ci_match = pocket_ui::gamelist::parse(block, rom_dir).into_iter().next();
        }
    }
    ci_match
}

fn block_matches_file(block: &str, target_name: &str, ignore_case: bool) -> bool {
    let Some(s) = block.find("<path>") else { return false };
    let after = &block[s + "<path>".len()..];
    let Some(e) = after.find("</path>") else { return false };
    let raw = pocket_ui::html_form::unescape(after[..e].trim());
    let file = raw.rsplit(['/', '\\']).next().unwrap_or(&raw);
    if ignore_case { file.eq_ignore_ascii_case(target_name) } else { file == target_name }
}

/// Loads metadata on-demand for `rom` in language `lang` (e.g. `"en"`, `"de"`), holding 0 bytes in RAM across calls.
pub fn load(data_dir: &Path, system: &str, rom: &Path, lang: &str) -> Meta {
    let mut meta = Meta::default();
    if let Some(facts) = sf::load(data_dir, system, rom) {
        fill_missing(&mut meta, meta_from_facts(&facts, stem_of(rom), lang));
    }
    if let Some(txt) = load_txt(&meta_path(data_dir, system, rom)) {
        fill_missing(&mut meta, txt);
    }
    if meta.synopsis.is_empty() || meta.year.is_none() || meta.genre.is_empty() {
        if let Some(gl) = load_gamelist(rom) {
            fill_missing(&mut meta, gl);
        }
    }
    meta
}

/// Picks the best on-disk screenshot for the back of `rom`'s case, avoiding duplicating the front `cover`.
pub fn shot_for(
    data_dir: &Path,
    system: &str,
    rom: &Path,
    cover: Option<&Path>,
    gamelist_shot: Option<&Path>,
    state_shot: Option<&Path>,
) -> Option<PathBuf> {
    let candidates = [
        Some(shot_path(data_dir, system, rom)),
        Some(sc::path(data_dir, Face::Snap, system, rom)),
        Some(sc::path(data_dir, Face::Title, system, rom)),
        gamelist_shot.map(Path::to_path_buf),
        state_shot.map(Path::to_path_buf),
    ];
    candidates.into_iter().flatten().find(|p| p.is_file() && cover != Some(p.as_path()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("mini-meta-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn write_png(path: &Path, w: u32, h: u32) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let f = std::io::BufWriter::new(std::fs::File::create(path).unwrap());
        let mut e = png::Encoder::new(f, w, h);
        e.set_color(png::ColorType::Rgb);
        e.set_depth(png::BitDepth::Eight);
        e.write_header().unwrap().write_image_data(&vec![90u8; (w * h * 3) as usize]).unwrap();
    }

    #[test]
    fn loads_localized_screenscraper_facts_and_exports_compact_meta_txt() {
        let d = dir("facts");
        let data = d.join("data");
        let rom = d.join("Roms/SNES/Chrono Trigger (USA).sfc");
        std::fs::create_dir_all(rom.parent().unwrap()).unwrap();
        std::fs::write(&rom, b"x").unwrap();

        let facts = Facts {
            synopsis: vec![
                ("en".into(), "A young hero travels across time to save the world.".into()),
                ("de".into(), "Ein junger Held reist durch die Zeit, um die Welt zu retten.".into()),
            ],
            genre: vec![("en".into(), "RPG".into()), ("de".into(), "Rollenspiel".into())],
            players: "1".into(),
            developer: "Square".into(),
            publisher: "Square".into(),
            released: vec![("us".into(), 1995), ("jp".into(), 1995)],
            rating: Some(19),
        };
        sf::save(&data, "snes", &rom, &facts);

        let de = load(&data, "snes", &rom, "de");
        assert_eq!(de.year, Some(1995));
        assert_eq!(de.genre, "Rollenspiel");
        assert_eq!(de.developer, "Square");
        assert!(de.synopsis.contains("reist durch die Zeit"));
        assert_eq!(de.facts_line(), "1995 · Rollenspiel · Square · 1P");

        assert!(export_from_facts(&data, "snes", &rom, "en"));
        assert!(meta_path(&data, "snes", &rom).is_file());
        // Removing facts JSON falls back seamlessly to the compact meta txt snippet.
        sf::forget(&data, "snes", &rom);
        let fallback = load(&data, "snes", &rom, "de");
        assert_eq!(fallback.year, Some(1995));
        assert_eq!(fallback.genre, "RPG");
        assert!(fallback.synopsis.contains("travels across time"));
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn offline_gamelist_and_miyoogamelist_xml_fallback_works_on_demand() {
        let d = dir("gamelist");
        let data = d.join("data");
        let rom_dir = d.join("Roms/GBA");
        std::fs::create_dir_all(&rom_dir).unwrap();
        let rom = rom_dir.join("Golden Sun (USA).gba");
        std::fs::write(&rom, b"x").unwrap();
        let shot = rom_dir.join("snaps/Golden Sun.png");
        write_png(&shot, 240, 160);
        std::fs::write(
            rom_dir.join("miyoogamelist.xml"),
            r#"<?xml version="1.0"?>
<gameList>
  <game>
    <path>./Other.gba</path>
    <name>Other</name>
    <desc>Wrong game</desc>
  </game>
  <game>
    <path>./Golden Sun (USA).gba</path>
    <name>Golden Sun</name>
    <desc>Harness Psynergy and stop the lighting of the Elemental Lighthouses.</desc>
    <developer>Camelot</developer>
    <genre>RPG</genre>
    <releasedate>20011111T000000</releasedate>
    <players>1</players>
    <image>./snaps/Golden Sun.png</image>
  </game>
</gameList>"#,
        )
        .unwrap();

        let m = load(&data, "gba", &rom, "en");
        assert_eq!(m.year, Some(2001));
        assert_eq!(m.genre, "RPG");
        assert_eq!(m.developer, "Camelot");
        assert!(m.synopsis.contains("Elemental Lighthouses"));
        let picked = shot_for(&data, "gba", &rom, None, m.shot.as_deref(), None);
        assert_eq!(picked, Some(shot));
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn save_scaled_shot_bounds_large_screenshots_to_320x240() {
        let d = dir("scale");
        let src = d.join("big.png");
        let dst = d.join("shots/snes/Game.png");
        write_png(&src, 640, 480);
        assert!(save_scaled_shot(&src, &dst));
        assert_eq!(pocket_ui::image::png_size(&dst), Some((320, 240)));
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn save_scaled_back_bounds_scans_to_400x520_preserving_aspect() {
        let d = dir("scale-back");
        // Portrait scan (800 x 1200 -> 346 x 520).
        let src_tall = d.join("tall.png");
        let dst_tall = d.join("backs/nes/Game.png");
        write_png(&src_tall, 800, 1200);
        assert!(save_scaled_back(&src_tall, &dst_tall));
        let (tw, th) = pocket_ui::image::png_size(&dst_tall).unwrap();
        assert!(tw <= BACK_MAX_W as u32 && th <= BACK_MAX_H as u32, "got {tw}x{th}");
        assert_eq!((tw, th), (346, 520));

        // Wide SNES scan (900 x 600 -> 400 x 266).
        let src_wide = d.join("wide.png");
        let dst_wide = d.join("backs/snes/Chrono.png");
        write_png(&src_wide, 900, 600);
        assert!(save_scaled_back(&src_wide, &dst_wide));
        let (ww, wh) = pocket_ui::image::png_size(&dst_wide).unwrap();
        assert!(ww <= BACK_MAX_W as u32 && wh <= BACK_MAX_H as u32, "got {ww}x{wh}");
        assert_eq!((ww, wh), (400, 266));

        // Already small scan stays untouched (never upscaled on disk).
        let src_small = d.join("small.png");
        let dst_small = d.join("backs/gba/Small.png");
        write_png(&src_small, 300, 300);
        assert!(save_scaled_back(&src_small, &dst_small));
        assert_eq!(pocket_ui::image::png_size(&dst_small), Some((300, 300)));
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn back_art_for_resolves_backs_boxbacks_and_screenscraper_backs_in_order() {
        let d = dir("back-art-for");
        let data = d.join("data");
        let rom = d.join("Roms/SNES/Chrono Trigger (USA).sfc");
        assert!(back_art_for(&data, "snes", &rom).is_none());

        let sc_backs = data.join("screenscraper/backs/snes/Chrono Trigger (USA).png");
        write_png(&sc_backs, 200, 140);
        assert_eq!(back_art_for(&data, "snes", &rom), Some(sc_backs.clone()));
        assert!(has_cached_back(&data, "snes", &rom));

        let boxbacks = sc::path(&data, Face::BoxBack, "snes", &rom);
        write_png(&boxbacks, 200, 140);
        assert_eq!(back_art_for(&data, "snes", &rom), Some(boxbacks));

        let own = back_path(&data, "snes", &rom);
        write_png(&own, 200, 140);
        assert_eq!(back_art_for(&data, "snes", &rom), Some(own));
        std::fs::remove_dir_all(&d).unwrap();
    }
}
