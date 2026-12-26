//! What a game of our player hands its lower display for Settings › Screen & sound › While playing (`lower_deck`,
//! `PlayerSecond.java`): its manual, box back, the player's own note, its description, its controls and its
//! RetroAchievements list, plus its title and the theme's colours. All read from the card when the game starts; nothing
//! is fetched. Each part is empty when the game has none; Java shows what there is (docs/ANDROID-DUAL-SCREEN.md).

use std::path::Path;

/// The launch's extras (`SecondDisplay.prepareTopLaunch`, read by `PlayerSecond.from`).
/// All large assets (`lowerMaps`, `lowerGuideFiles`) are passed as newline-separated file paths, never raw text
/// or bitmaps, so the Android Intent stays tiny and never hits the 1 MB Binder transaction limit.
pub const EXTRAS: [&str; 12] = [
    "lowerManual",
    "lowerBoxBack",
    "lowerNote",
    "lowerTitle",
    "lowerInfo",
    "lowerControls",
    "lowerAchievements",
    "lowerMap",
    "lowerMaps",
    "lowerGuideFiles",
    "lowerBookmark",
    "lowerGameKey",
];
/// The theme's colours as ints (0xFFRRGGBB).
pub const COLOUR_EXTRAS: [&str; 3] = ["lowerBg", "lowerFg", "lowerAccent"];

/// The words `PlayerSecond.java` shows, by index (handed over translated, `labels`): the tiles of the desk's bar
/// (Manual, Map, Box, Guide, Achievements, Screen off), Back, and the Guide page's headings (Notes, Controls, About
/// the game, Walkthrough, Prev section, Next section).
pub const LABELS: [&str; 13] = [
    "Manual",
    "Map",
    "Box",
    "Guide",
    "Achievements",
    "Screen off",
    "Back",
    "Notes",
    "Controls",
    "About the game",
    "Walkthrough",
    "Prev section",
    "Next section",
];

/// `LABELS` in the interface's language.
pub fn labels() -> Vec<String> {
    LABELS.iter().map(|l| crate::i18n::tr(l)).collect()
}

/// Text cut at this many characters: an Intent's extras are small, the lower screen a page.
const MAX_TEXT: usize = 4000;
/// The longest achievements list handed over (a set rarely has more; each line is short).
const MAX_ACHIEVEMENTS: usize = 400;
/// Hard total UTF-16 byte ceiling for all `Reading` Intent extras combined (128 KiB: 8x under Android's 1 MiB Binder cap).
pub const MAX_INTENT_EXTRAS_BYTES: usize = 128 * 1024;
/// Per-list UTF-16 byte cap for `maps` and `guide_files` newline-separated path lists.
pub const MAX_PATH_LIST_BYTES: usize = 32 * 1024;
/// Hard UTF-16 byte cap for the `bookmark` JSON extra; larger JSON is omitted completely rather than sliced.
pub const MAX_BOOKMARK_BYTES: usize = 8 * 1024;

fn utf16_bytes(s: &str) -> usize {
    s.encode_utf16().count() * 2
}

/// Joins newline-separated paths in priority order without exceeding `max_utf16_bytes`,
/// never cutting a path mid-line.
fn join_paths_within_budget<'a>(paths: impl IntoIterator<Item = &'a str>, max_utf16_bytes: usize) -> String {
    let mut out = String::new();
    let mut used = 0usize;
    for line in paths {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let sep_bytes = if out.is_empty() { 0 } else { 2 }; // '\n' in UTF-16
        let add_bytes = sep_bytes + utf16_bytes(trimmed);
        if used.saturating_add(add_bytes) > max_utf16_bytes {
            break;
        }
        if !out.is_empty() {
            out.push('\n');
        }
        out.push_str(trimmed);
        used += add_bytes;
    }
    out
}

fn trim_utf16_bytes(s: &str, max_utf16_bytes: usize) -> String {
    if utf16_bytes(s) <= max_utf16_bytes {
        return s.to_string();
    }
    let mut out = String::new();
    let mut used = 0usize;
    for ch in s.chars() {
        let cb = ch.len_utf16() * 2;
        if used + cb > max_utf16_bytes {
            break;
        }
        out.push(ch);
        used += cb;
    }
    out
}

/// One game's reading for the lower display. Strings are empty where the game has none.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Reading {
    /// The manual: the folder of its kept page pictures (`001.jpg`, `002.jpg`, … as ScreenScraper's manual is kept,
    /// `screenscraper::manual::kept`), else a local PDF guide (`game_table::discover_guides`).
    pub manual: String,
    /// The box's back picture (`boxbacks/<system>/<stem>.png`).
    pub box_back: String,
    /// The player's own note on the game (`game_table`, Manual & notes).
    pub note: String,
    pub title: String,
    /// The game's description: ScreenScraper's in the interface's language (else English), else Wikipedia's lead kept on
    /// the card.
    pub info: String,
    /// The controls: one line each, handheld button to console button and the pause key (`controls_card::Card::lines`).
    pub controls: String,
    /// The game's achievements, one line each: `[x]` earned or `[ ]`, title, points, description.
    pub achievements: String,
    /// The game's primary map on the card (`screenscraper::manual::map_on_card`, or first discovered map guide).
    pub map: String,
    /// Newline-separated paths of all discovered maps and `_shared/` reference charts (zero Binder bloat).
    pub maps: String,
    /// Newline-separated paths of all discovered `.txt`/`.md` walkthrough files (read asynchronously by file path).
    pub guide_files: String,
    /// Initial Schema v2 bookmark JSON (`TableState`) restored when the lower companion opens.
    pub bookmark: String,
    /// Game identity (`"<system>\n<rom_path>"`) used for debounced JNI bookmark save-back.
    pub game_key: String,
    /// The theme's page background, text and accent (0xRRGGBB, `palette::pal`).
    pub bg: u32,
    pub fg: u32,
    pub accent: u32,
}

impl Reading {
    /// The game has a page of its own to read while playing (a manual, a box back, a note, a map, or a walkthrough):
    /// While playing › Manual & notes starts on it; without, it starts on the console desk (the controls, the
    /// description and the achievements stay a tap away).
    pub fn has_own_pages(&self) -> bool {
        !self.manual.is_empty()
            || !self.box_back.is_empty()
            || !self.note.trim().is_empty()
            || !self.map.is_empty()
            || !self.maps.is_empty()
            || !self.guide_files.is_empty()
    }

    /// Anything at all to read.
    pub fn has_any(&self) -> bool {
        self.has_own_pages() || !self.info.is_empty() || !self.controls.is_empty() || !self.achievements.is_empty()
    }

    /// The extras as (name, value), in `EXTRAS` order.
    pub fn strings(&self) -> [(&'static str, &str); 12] {
        let v = [
            &self.manual,
            &self.box_back,
            &self.note,
            &self.title,
            &self.info,
            &self.controls,
            &self.achievements,
            &self.map,
            &self.maps,
            &self.guide_files,
            &self.bookmark,
            &self.game_key,
        ];
        std::array::from_fn(|i| (EXTRAS[i], v[i].as_str()))
    }

    /// The colours as Android ints: opaque ARGB.
    pub fn colours(&self) -> [i32; 3] {
        [self.bg, self.fg, self.accent].map(|c| (0xff00_0000 | (c & 0x00ff_ffff)) as i32)
    }

    /// Total UTF-16 byte size of all string extras carried in the launch Intent.
    pub fn intent_utf16_bytes(&self) -> usize {
        self.strings().iter().map(|(_, v)| utf16_bytes(v)).sum()
    }

    /// Enforces [`MAX_INTENT_EXTRAS_BYTES`] across all extras so a game with huge map/guide/achievement
    /// lists or oversized bookmark JSON can never exceed Android's 1 MiB Binder transaction limit.
    /// Path lists are trimmed strictly on whole-line boundaries and oversized bookmark JSON is omitted
    /// completely so no file path or JSON object is ever corrupted mid-string.
    pub fn enforce_intent_budget(&mut self) {
        self.maps = join_paths_within_budget(self.maps.lines(), MAX_PATH_LIST_BYTES);
        self.guide_files = join_paths_within_budget(self.guide_files.lines(), MAX_PATH_LIST_BYTES);
        if utf16_bytes(&self.bookmark) > MAX_BOOKMARK_BYTES {
            self.bookmark.clear();
        }

        // Trim lowest-priority / largest fields cleanly if the combined payload still exceeds the hard ceiling.
        let mut total = self.intent_utf16_bytes();
        for list_field in [&mut self.guide_files, &mut self.maps] {
            if total <= MAX_INTENT_EXTRAS_BYTES {
                return;
            }
            let cur = utf16_bytes(list_field);
            let excess = total - MAX_INTENT_EXTRAS_BYTES;
            let keep = cur.saturating_sub(excess);
            *list_field = join_paths_within_budget(list_field.lines(), keep);
            let now_bytes = utf16_bytes(list_field);
            total = total.saturating_sub(cur.saturating_sub(now_bytes));
        }
        for text_field in [&mut self.achievements, &mut self.info, &mut self.controls, &mut self.note] {
            if total <= MAX_INTENT_EXTRAS_BYTES {
                return;
            }
            let cur = utf16_bytes(text_field);
            let excess = total - MAX_INTENT_EXTRAS_BYTES;
            let keep = cur.saturating_sub(excess);
            *text_field = trim_utf16_bytes(text_field, keep);
            let now_bytes = utf16_bytes(text_field);
            total = total.saturating_sub(cur.saturating_sub(now_bytes));
        }
        // Omit bookmark JSON completely if total still exceeds the ceiling (never truncate JSON mid-object).
        if total > MAX_INTENT_EXTRAS_BYTES && !self.bookmark.is_empty() {
            total = total.saturating_sub(utf16_bytes(&self.bookmark));
            self.bookmark.clear();
        }
        // Final safety pass across remaining fields so the total ceiling is unconditionally guaranteed.
        if total > MAX_INTENT_EXTRAS_BYTES && !self.title.is_empty() {
            let cur = utf16_bytes(&self.title);
            let keep = cur.saturating_sub(total - MAX_INTENT_EXTRAS_BYTES);
            self.title = trim_utf16_bytes(&self.title, keep);
            total = total.saturating_sub(cur.saturating_sub(utf16_bytes(&self.title)));
        }
        for path_field in [&mut self.box_back, &mut self.manual, &mut self.map, &mut self.game_key] {
            if total <= MAX_INTENT_EXTRAS_BYTES {
                return;
            }
            if !path_field.is_empty() {
                total = total.saturating_sub(utf16_bytes(path_field));
                path_field.clear();
            }
        }
    }
}

/// The parts of `Reading` read from the card for the game `rom` of `system`: manual, box back, note, description, map.
/// `lang` the interface's language code ("de"), `wiki` the game's Wikipedia article when known (its lead is read only
/// when it was kept before). Title, controls, achievements and colours are the caller's (`App::lower_reading`).
pub fn read(data_dir: &Path, system: &str, rom: &Path, lang: &str, wiki: Option<&str>) -> Reading {
    let manual = manual(data_dir, system, rom, lang);
    let box_back = crate::screenscraper::existing(data_dir, crate::screenscraper::Face::BoxBack, system, rom)
        .or_else(|| {
            let jpg = crate::screenscraper::path(data_dir, crate::screenscraper::Face::BoxBack, system, rom).with_extension("jpg");
            crate::background_io::exists(&jpg).then_some(jpg)
        })
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_default();
    let state = crate::game_table::load_state(data_dir, system, rom);
    let note = state.note.trim().to_string();
    let info = crate::screenscraper_facts::load(data_dir, system, rom)
        .and_then(|f| f.text_in(lang).map(str::to_string))
        .or_else(|| wiki.and_then(|t| crate::wiki_text::cached(data_dir, t)))
        .map(|t| cut(t.trim()))
        .unwrap_or_default();
    let map_list: Vec<String> = crate::game_table::discover_maps(data_dir, system, rom)
        .into_iter()
        .filter(|g| !g.too_large)
        .map(|g| g.path.to_string_lossy().into_owned())
        .collect();
    let map = crate::screenscraper::manual::map_on_card(data_dir, system, rom)
        .map(|p| p.to_string_lossy().into_owned())
        .or_else(|| map_list.first().cloned())
        .unwrap_or_default();
    let maps = join_paths_within_budget(map_list.iter().map(String::as_str), MAX_PATH_LIST_BYTES);
    let guide_list: Vec<String> = crate::game_table::discover_guides(data_dir, system, rom)
        .into_iter()
        .filter(|g| g.kind.is_text() && !g.too_large)
        .map(|g| g.path.to_string_lossy().into_owned())
        .collect();
    let guide_files = join_paths_within_budget(guide_list.iter().map(String::as_str), MAX_PATH_LIST_BYTES);
    let has_bookmark_content = !manual.is_empty()
        || !box_back.is_empty()
        || !note.is_empty()
        || !map.is_empty()
        || !maps.is_empty()
        || !guide_files.is_empty();
    let bookmark = if has_bookmark_content && state != crate::game_table::TableState::default() {
        crate::guide_bookmark::encode_bookmark_json(&state)
    } else {
        String::new()
    };
    let game_key = if has_bookmark_content {
        format!("{system}\n{}", rom.to_string_lossy())
    } else {
        String::new()
    };
    let mut reading = Reading {
        manual,
        box_back,
        note: cut(&note),
        info,
        map,
        maps,
        guide_files,
        bookmark,
        game_key,
        ..Reading::default()
    };
    reading.enforce_intent_budget();
    reading
}

/// One game as the view starts it, for [`gather`].
pub struct Game<'a> {
    pub system: &'a str,
    pub rom: &'a Path,
    pub title: &'a str,
    /// Its Wikipedia article (`gamedb`), when known.
    pub wiki: Option<&'a str>,
    /// Its settings as saved (`options::GameSettings::values`): the player's remaps (`ctl.*`).
    pub controls: &'a std::collections::BTreeMap<String, String>,
    /// Its achievements as kept for the account (`achievements::snapshot::GameSet`).
    pub achievements: Option<&'a crate::achievements::snapshot::GameSet>,
}

/// The whole reading of `game` for its lower display: [`read`]'s parts, its title, its controls as the player has them
/// (the controls card's lines, the pause key HOME), its achievements and the theme's colours (`pal`).
pub fn gather(data_dir: &Path, game: &Game<'_>, lang: &str, pal: crate::palette::Palette) -> Reading {
    let mut r = read(data_dir, game.system, game.rom, lang, game.wiki);
    r.title = game.title.to_string();
    let mapping = crate::controls::Mapping::from_values(game.system, game.controls);
    // The console's own name, never its folder id ("gb"); an id with no name leaves the line out (`controls_text`).
    let system_name = crate::system_names::long(game.system).map(crate::i18n::tr_system).unwrap_or_default();
    let card = crate::controls_card::build_in(
        &crate::controls_card::Input {
            system: game.system,
            system_name: &system_name,
            game: game.title,
            mapping: &mapping,
            core_names: &[],
            shortcuts: None,
            extra_shortcuts: &[],
            notices: &[],
            layout: None,
            menu_key: "HOME",
            touch: false,
        },
        true,
    );
    r.controls = controls_text(&card.lines());
    r.achievements = game.achievements.map(achievements_text).unwrap_or_default();
    (r.bg, r.fg, r.accent) = (pal.void, pal.chalk, pal.select);
    r.enforce_intent_budget();
    r
}

/// The manual's kept pages' folder, else a local PDF guide that is not too large; "" without.
fn manual(data_dir: &Path, system: &str, rom: &Path, lang: &str) -> String {
    let pages = crate::game_table::cached_manual_pages(data_dir, system, rom, lang);
    let folder = pages.as_ref().and_then(|p| {
        p.iter().find_map(|k| match k {
            crate::screenscraper::manual::Kept::Jpeg(path, _, _) => path.parent().map(Path::to_path_buf),
            crate::screenscraper::manual::Kept::Other => None,
        })
    });
    if let Some(dir) = folder {
        return dir.to_string_lossy().into_owned();
    }
    crate::game_table::discover_guides(data_dir, system, rom)
        .into_iter()
        .find(|g| g.kind == crate::game_table::GuideKind::Pdf && !g.too_large)
        .map(|g| g.path.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// The achievements list as lines: `[x] Title (10): Description`, earned first in the set's order kept.
pub fn achievements_text(set: &crate::achievements::snapshot::GameSet) -> String {
    if !set.has_set() {
        return String::new();
    }
    let line = |t: &crate::achievements::snapshot::Trophy| {
        let mark = if t.is_unlocked() { "[x]" } else { "[ ]" };
        let title = one_line(&t.title);
        let about = one_line(&t.description);
        if about.is_empty() { format!("{mark} {title} ({})", t.points) } else { format!("{mark} {title} ({}): {about}", t.points) }
    };
    set.achievements.iter().take(MAX_ACHIEVEMENTS).map(line).collect::<Vec<_>>().join("\n")
}

/// The controls card's lines as one text (`controls_card::Card::lines`, translated as the card is).
pub fn controls_text(lines: &[String]) -> String {
    lines.iter().map(|l| one_line(l)).filter(|l| !l.is_empty()).collect::<Vec<_>>().join("\n")
}

fn one_line(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// At most `MAX_TEXT` characters, cut at a character.
fn cut(s: &str) -> String {
    match s.char_indices().nth(MAX_TEXT) {
        Some((at, _)) => s[..at].to_string(),
        None => s.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp() -> tempfile::TempDir {
        tempfile::tempdir().unwrap()
    }

    /// A game with nothing on the card hands over nothing: no stale path, no made-up text, and Manual & notes starts on
    /// the console desk.
    #[test]
    fn a_game_without_reading_hands_over_empty_parts() {
        let d = tmp();
        let r = read(d.path(), "snes", Path::new("/roms/snes/Plain.sfc"), "en", None);
        assert_eq!(r, Reading::default());
        assert!(!r.has_own_pages() && !r.has_any());
    }

    /// The manual's kept pages, the box back, the note and the description are found where the card keeps them and
    /// handed over as they are.
    #[test]
    fn the_manual_box_back_note_and_description_on_the_card_are_found() {
        let d = tmp();
        let data = d.path();
        let rom = Path::new("/roms/snes/Quest (USA).sfc");
        // ScreenScraper's manual: its page pictures and their list in the game's region folder.
        let dir = crate::screenscraper::manual::dir_of(data, "snes", rom, "us");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("001.jpg"), b"jpg").unwrap();
        std::fs::write(dir.join("pages.txt"), "jpg 600 800\n").unwrap();
        let back = crate::screenscraper::path(data, crate::screenscraper::Face::BoxBack, "snes", rom);
        std::fs::create_dir_all(back.parent().unwrap()).unwrap();
        std::fs::write(&back, b"png").unwrap();
        crate::game_table::update_state(data, "snes", rom, |s| s.note = "  Key behind the waterfall.  ".into()).unwrap();
        let facts = crate::screenscraper_facts::Facts {
            synopsis: vec![("en".into(), "A hero's quest.".into()), ("de".into(), "Eine Heldenreise.".into())],
            ..Default::default()
        };
        crate::screenscraper_facts::save(data, "snes", rom, &facts);
        let r = read(data, "snes", rom, "de", None);
        assert_eq!(Path::new(&r.manual), dir.as_path());
        assert_eq!(Path::new(&r.box_back), back.as_path());
        assert_eq!(r.note, "Key behind the waterfall.");
        assert_eq!(r.info, "Eine Heldenreise.", "the interface's language first");
        assert_eq!(read(data, "snes", rom, "en", None).info, "A hero's quest.");
        assert!(r.has_own_pages());
    }

    /// Without ScreenScraper's pages a local PDF guide is the manual; a kept Wikipedia lead is the description.
    #[test]
    fn a_local_pdf_and_a_kept_wikipedia_lead_stand_in() {
        let d = tmp();
        let data = d.path();
        let rom = Path::new("/roms/gba/Hero.gba");
        let guides = crate::game_table::guides_dir(data, "gba");
        std::fs::create_dir_all(&guides).unwrap();
        let pdf = guides.join("Hero.pdf");
        std::fs::write(&pdf, b"%PDF-1.4").unwrap();
        let wiki = crate::wiki_text::cache_path(data, "Hero (video game)");
        std::fs::create_dir_all(wiki.parent().unwrap()).unwrap();
        std::fs::write(&wiki, "Hero is a game.").unwrap();
        let r = read(data, "gba", rom, "en", Some("Hero (video game)"));
        assert_eq!(Path::new(&r.manual), pdf.as_path());
        assert_eq!(r.info, "Hero is a game.");
        assert!(r.has_own_pages());
    }

    #[test]
    fn achievements_list_marks_earned_ones_with_points_and_description() {
        use crate::achievements::snapshot::{GameSet, Trophy};
        let t = |title: &str, points, unlocked, description: &str| Trophy { title: title.into(), points, unlocked, description: description.into(), ..Default::default() };
        let set = GameSet {
            game_id: 7,
            achievements: vec![t("First Step", 5, true, "Leave the house."), t("Hidden\nPath", 10, false, "")],
            ..Default::default()
        };
        assert_eq!(achievements_text(&set), "[x] First Step (5): Leave the house.\n[ ] Hidden Path (10)");
        assert_eq!(achievements_text(&GameSet::default()), "", "no set, no list");
    }

    #[test]
    fn extras_and_colours_go_out_in_their_order() {
        let r = Reading { manual: "m".into(), title: "T".into(), controls: "A: B".into(), bg: 0x102030, fg: 0xffffff, accent: 0x12345678, ..Default::default() };
        let names: Vec<&str> = r.strings().iter().map(|(n, _)| *n).collect();
        assert_eq!(names, EXTRAS);
        assert_eq!(r.strings()[0].1, "m");
        assert_eq!(r.colours(), [0xff10_2030u32 as i32, -1, 0xff34_5678u32 as i32]);
        assert_eq!(cut(&"é".repeat(MAX_TEXT + 5)).chars().count(), MAX_TEXT);
        assert_eq!(controls_text(&["SNES".into(), "Right button:  A".into(), " ".into()]), "SNES\nRight button: A");
    }

    /// A map is the one on the card: ScreenScraper's PNG or the player's own picture in any of the kept formats.
    #[test]
    fn a_map_on_the_card_is_handed_over_in_any_kept_format() {
        let d = tmp();
        let data = d.path();
        let rom = Path::new("/roms/snes/Quest.sfc");
        assert!(read(data, "snes", rom, "en", None).map.is_empty());
        let png = crate::screenscraper::path(data, crate::screenscraper::Face::Map, "snes", rom);
        assert!(png.ends_with("maps/snes/Quest.png"), "{}", png.display());
        std::fs::create_dir_all(png.parent().unwrap()).unwrap();
        let own = png.with_extension("webp");
        std::fs::write(&own, b"webp").unwrap();
        let r = read(data, "snes", rom, "en", None);
        assert_eq!(Path::new(&r.map), own.as_path());
        assert!(r.has_own_pages());
        std::fs::write(&png, b"png").unwrap();
        assert_eq!(Path::new(&read(data, "snes", rom, "en", None).map), png.as_path(), "ScreenScraper's PNG first");
    }

    /// Of a game's pictures the map is picked in the player's language's region first, then the ROM's, else any; a game
    /// without one has none to fetch.
    #[test]
    fn the_map_to_fetch_follows_the_language_then_the_rom() {
        use crate::screenscraper::manual::pick_map;
        use crate::screenscraper::Media;
        let m = |kind: &str, region: &str| Media { kind: kind.into(), region: region.into(), support: None, format: "jpg".into() };
        let medias = vec![m("box-2D", "us"), m("maps", "jp"), m("maps", "us"), m("maps", "de")];
        assert_eq!(pick_map(&medias, "de", &[], "Quest").unwrap().region, "de");
        assert_eq!(pick_map(&medias, "en", &[], "Quest (USA)").unwrap().region, "us");
        assert_eq!(pick_map(&medias[..2], "fr", &[], "Quest").unwrap().region, "jp", "any map before none");
        assert_eq!(pick_map(&medias[..1], "en", &[], "Quest"), None);
    }

    /// The hand-over at a game's start: what the card keeps reaches the lower display with the controls as the player
    /// has them, the kept achievements and the theme's colours; a game with nothing kept hands over empty parts (never
    /// another game's), and its controls are always there.
    #[test]
    fn a_game_hands_its_whole_reading_to_the_lower_display() {
        use crate::achievements::snapshot::{GameSet, Trophy};
        let d = tmp();
        let data = d.path();
        let rom = Path::new("/roms/snes/Quest (USA).sfc");
        let back = crate::screenscraper::path(data, crate::screenscraper::Face::BoxBack, "snes", rom);
        std::fs::create_dir_all(back.parent().unwrap()).unwrap();
        std::fs::write(&back, b"png").unwrap();
        crate::game_table::update_state(data, "snes", rom, |s| s.note = "Sword in the cave.".into()).unwrap();
        let set = GameSet { game_id: 3, achievements: vec![Trophy { title: "Start".into(), points: 1, ..Default::default() }], ..Default::default() };
        let mut remaps = std::collections::BTreeMap::new();
        remaps.insert("ctl.a".to_string(), "b".to_string());
        let pal = crate::palette::DARK;
        let game = Game { system: "snes", rom, title: "Quest", wiki: None, controls: &remaps, achievements: Some(&set) };
        let r = gather(data, &game, "en", pal);
        assert_eq!(Path::new(&r.box_back), back.as_path());
        assert_eq!(r.note, "Sword in the cave.");
        assert_eq!(r.title, "Quest");
        assert_eq!(r.achievements, "[ ] Start (1)");
        assert!(r.controls.lines().count() >= 3 && r.controls.contains("HOME"), "the controls and the pause key: {}", r.controls);
        let plain_controls = gather(data, &Game { controls: &Default::default(), ..game }, "en", pal).controls;
        assert_ne!(r.controls, plain_controls, "the player's own remap shows");
        assert_eq!((r.bg, r.fg, r.accent), (pal.void, pal.chalk, pal.select));
        let other = Path::new("/roms/snes/Other.sfc");
        let plain = gather(data, &Game { rom: other, title: "Other", wiki: None, controls: &Default::default(), achievements: None, system: "snes" }, "en", pal);
        assert!(plain.manual.is_empty() && plain.box_back.is_empty() && plain.note.is_empty() && plain.map.is_empty() && plain.achievements.is_empty());
        assert!(!plain.has_own_pages() && plain.has_any(), "Manual & notes starts on the desk, the controls a tap away");
        assert_eq!(labels().len(), LABELS.len());
    }

    /// Guide › Controls names the console as people call it, never by its folder id: "gb" read as a line of its own
    /// on the lower display. A folder id with no name leaves the line out instead.
    #[test]
    fn the_controls_never_show_a_bare_system_id() {
        let d = tmp();
        let rom = Path::new("/roms/x/Quest.bin");
        let none = std::collections::BTreeMap::new();
        let named = [("gb", "Game Boy"), ("gbc", "Game Boy Color"), ("gba", "Game Boy Advance"), ("snes", "Super Nintendo"), ("nds", "Nintendo DS"), ("psx", "PlayStation"), ("n64", "Nintendo 64")];
        for (system, name) in named.into_iter().chain([("madeupfolder", "")]) {
            let game = Game { system, rom, title: "Quest", wiki: None, controls: &none, achievements: None };
            let controls = gather(d.path(), &game, "en", crate::palette::DARK).controls;
            let lines: Vec<&str> = controls.lines().collect();
            assert!(!lines.iter().any(|l| l.eq_ignore_ascii_case(system)), "{system}: a bare id among the controls: {controls}");
            if name.is_empty() {
                assert!(lines.first().is_some_and(|l| l.contains(':') || l.ends_with('.')), "{system}: the controls start at once: {controls}");
            } else {
                assert_eq!(lines.first().copied(), Some(name), "{system}: the console's name first: {controls}");
            }
            assert!(lines.len() >= 2 && lines.iter().skip(1).all(|l| l.contains(':') || l.ends_with('.')), "{system}: {controls}");
        }
    }

    /// Even with thousands of valid direct stem-matched map files, `discover_maps` and `Reading` enforce a hard
    /// total UTF-16 budget well below Android's 1 MiB Binder transaction limit without ever splitting a path mid-line.
    #[test]
    fn reading_intent_extras_enforce_hard_binder_budget_with_thousands_of_maps() {
        let d = tmp();
        let data = d.path();
        let rom = Path::new("/roms/snes/Quest.sfc");
        let gdir = data.join("guides").join("snes");
        std::fs::create_dir_all(&gdir).unwrap();
        // Create 120 direct stem-matched map PNGs with long names (well above MAX_GAME_GUIDES).
        for i in 0..120 {
            let name = format!("Quest.{i:04}_{}.png", "map_region".repeat(12));
            std::fs::write(gdir.join(name), b"\x89PNG\r\n\x1a\n").unwrap();
        }
        let discovered = crate::game_table::discover_maps(data, "snes", rom);
        assert!(
            discovered.len() <= crate::game_table::MAX_GAME_GUIDES + crate::game_table::MAX_SHARED_GUIDES,
            "direct stem-matched maps must be capped: got {}",
            discovered.len()
        );

        let r = read(data, "snes", rom, "en", None);
        assert!(r.intent_utf16_bytes() <= MAX_INTENT_EXTRAS_BYTES, "read() exceeded budget: {}", r.intent_utf16_bytes());
        assert!(!r.map.is_empty(), "primary map preserved");
        assert!(r.maps.lines().all(|l| l.ends_with(".png")), "no map path may be truncated mid-line");

        // Synthetic 3,500-entry >1.4 MiB UTF-16 payload (mirrors the Binder transaction overflow scenario).
        let huge_maps = (0..3500)
            .map(|i| format!("/storage/emulated/0/ROMs/Guides/snes/Quest_long_region_path_{i:04}_{}.png", "x".repeat(140)))
            .collect::<Vec<_>>()
            .join("\n");
        let huge_guides = (0..3500)
            .map(|i| format!("/storage/emulated/0/ROMs/Guides/snes/Quest_long_walkthrough_{i:04}_{}.md", "y".repeat(140)))
            .collect::<Vec<_>>()
            .join("\n");
        let mut synthetic = Reading {
            map: "/storage/emulated/0/ROMs/Guides/snes/Quest.png".into(),
            maps: huge_maps,
            guide_files: huge_guides,
            achievements: "A".repeat(40_000),
            ..Reading::default()
        };
        assert!(synthetic.intent_utf16_bytes() > 1_048_576, "test fixture must exceed 1 MiB Binder limit before clamp");
        synthetic.enforce_intent_budget();
        assert!(
            synthetic.intent_utf16_bytes() <= MAX_INTENT_EXTRAS_BYTES,
            "enforced budget must stay <= {MAX_INTENT_EXTRAS_BYTES}, got {}",
            synthetic.intent_utf16_bytes()
        );
        assert!(synthetic.maps.lines().all(|l| l.ends_with(".png")), "every kept map path must be intact");
        assert!(synthetic.guide_files.lines().all(|l| l.ends_with(".md")), "every kept guide path must be intact");
        assert!(synthetic.maps.lines().next().unwrap().contains("0000"), "highest-priority map kept first");
    }

    /// A saved bookmark with a 530,000-char `active_map` (over 1 MiB UTF-16 JSON) must be normalized on load
    /// and any oversized bookmark JSON handed to `enforce_intent_budget` must be omitted completely rather than
    /// exceeding `MAX_INTENT_EXTRAS_BYTES` or slicing JSON mid-object.
    #[test]
    fn oversized_bookmark_active_map_is_capped_and_never_blows_binder_budget() {
        let d = tmp();
        let data = d.path();
        let rom = Path::new("/roms/snes/Quest.sfc");
        let map_png = crate::screenscraper::path(data, crate::screenscraper::Face::Map, "snes", rom);
        std::fs::create_dir_all(map_png.parent().unwrap()).unwrap();
        std::fs::write(&map_png, b"\x89PNG\r\n\x1a\n").unwrap();

        // 1. Write a raw persisted state file containing a 530,000-char ASCII `active_map` (>1 MiB UTF-16).
        let state_file = crate::guide_bookmark::state_path(data, "snes", rom);
        std::fs::create_dir_all(state_file.parent().unwrap()).unwrap();
        let huge_name = "m".repeat(530_000);
        let raw_json = format!(
            "{{\"version\":2,\"active_map\":\"{huge_name}\",\"active_guide\":\"{huge_name}\",\"manual_page\":3}}"
        );
        std::fs::write(&state_file, &raw_json).unwrap();

        let loaded = crate::guide_bookmark::load_state(data, "snes", rom);
        assert!(
            loaded.active_map.is_none(),
            "oversized active_map must be dropped on load, got len {:?}",
            loaded.active_map.as_ref().map(|s| s.len())
        );
        assert!(
            loaded.active_guide.is_none(),
            "oversized active_guide must be dropped on load, got len {:?}",
            loaded.active_guide.as_ref().map(|s| s.len())
        );
        assert_eq!(loaded.manual_page, 3, "valid numeric bookmark fields remain intact");

        let r = read(data, "snes", rom, "en", None);
        assert!(
            r.intent_utf16_bytes() <= MAX_INTENT_EXTRAS_BYTES,
            "read() with oversized stored active_map must stay within budget, got {}",
            r.intent_utf16_bytes()
        );

        // 2. Direct enforce_intent_budget() with a >1 MiB UTF-16 bookmark JSON omits it completely (never slices JSON).
        let mut synthetic = Reading {
            map: "/storage/emulated/0/ROMs/Guides/snes/Quest.png".into(),
            bookmark: format!("{{\"version\":2,\"active_map\":\"{huge_name}\"}}"),
            ..Reading::default()
        };
        assert!(synthetic.intent_utf16_bytes() > 1_048_576, "fixture must exceed 1 MiB UTF-16");
        synthetic.enforce_intent_budget();
        assert!(
            synthetic.intent_utf16_bytes() <= MAX_INTENT_EXTRAS_BYTES,
            "enforced budget must stay <= {MAX_INTENT_EXTRAS_BYTES}, got {}",
            synthetic.intent_utf16_bytes()
        );
        assert!(
            synthetic.bookmark.is_empty(),
            "oversized bookmark JSON must be omitted completely, never truncated"
        );
    }
}
