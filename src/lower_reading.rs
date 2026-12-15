//! What a game of our player hands its lower display for Settings › Screen & sound › While playing (`lower_deck`,
//! `PlayerSecond.java`): its manual, box back, the player's own note, its description, its controls and its
//! RetroAchievements list, plus its title and the theme's colours. All read from the card when the game starts; nothing
//! is fetched. Each part is empty when the game has none; Java shows what there is (docs/ANDROID-DUAL-SCREEN.md).

use std::path::Path;

/// The launch's extras (`SecondDisplay.prepareTopLaunch`, read by `PlayerSecond.from`).
pub const EXTRAS: [&str; 8] = ["lowerManual", "lowerBoxBack", "lowerNote", "lowerTitle", "lowerInfo", "lowerControls", "lowerAchievements", "lowerMap"];
/// The theme's colours as ints (0xFFRRGGBB).
pub const COLOUR_EXTRAS: [&str; 3] = ["lowerBg", "lowerFg", "lowerAccent"];

/// The words `PlayerSecond.java` shows, by index (handed over translated, `labels`): the tiles of the desk's bar
/// (Manual, Map, Box, Guide, Achievements, Screen off), Back, and the Guide page's headings (Notes, Controls, About
/// the game).
pub const LABELS: [&str; 10] = ["Manual", "Map", "Box", "Guide", "Achievements", "Screen off", "Back", "Notes", "Controls", "About the game"];

/// `LABELS` in the interface's language.
pub fn labels() -> Vec<String> {
    LABELS.iter().map(|l| crate::i18n::tr(l)).collect()
}

/// Text cut at this many characters: an Intent's extras are small, the lower screen a page.
const MAX_TEXT: usize = 4000;
/// The longest achievements list handed over (a set rarely has more; each line is short).
const MAX_ACHIEVEMENTS: usize = 400;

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
    /// The game's map on the card (`screenscraper::manual::map_on_card`: ScreenScraper's `maps`, or the player's own
    /// picture in `<data>/maps/<system>/`).
    pub map: String,
    /// The theme's page background, text and accent (0xRRGGBB, `palette::pal`).
    pub bg: u32,
    pub fg: u32,
    pub accent: u32,
}

impl Reading {
    /// The game has a page of its own to read while playing (a manual, a box back, a note, a map): While playing › Manual &
    /// notes starts on it; without, it starts on the console desk (the controls, the description and the achievements
    /// stay a tap away).
    pub fn has_own_pages(&self) -> bool {
        !self.manual.is_empty() || !self.box_back.is_empty() || !self.note.trim().is_empty() || !self.map.is_empty()
    }

    /// Anything at all to read.
    pub fn has_any(&self) -> bool {
        self.has_own_pages() || !self.info.is_empty() || !self.controls.is_empty() || !self.achievements.is_empty()
    }

    /// The extras as (name, value), in `EXTRAS` order.
    pub fn strings(&self) -> [(&'static str, &str); 8] {
        let v = [&self.manual, &self.box_back, &self.note, &self.title, &self.info, &self.controls, &self.achievements, &self.map];
        std::array::from_fn(|i| (EXTRAS[i], v[i].as_str()))
    }

    /// The colours as Android ints: opaque ARGB.
    pub fn colours(&self) -> [i32; 3] {
        [self.bg, self.fg, self.accent].map(|c| (0xff00_0000 | (c & 0x00ff_ffff)) as i32)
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
    let note = crate::game_table::load_state(data_dir, system, rom).note.trim().to_string();
    let info = crate::screenscraper_facts::load(data_dir, system, rom)
        .and_then(|f| f.text_in(lang).map(str::to_string))
        .or_else(|| wiki.and_then(|t| crate::wiki_text::cached(data_dir, t)))
        .map(|t| cut(t.trim()))
        .unwrap_or_default();
    let map = crate::screenscraper::manual::map_on_card(data_dir, system, rom).map(|p| p.to_string_lossy().into_owned()).unwrap_or_default();
    Reading { manual, box_back, note: cut(&note), info, map, ..Reading::default() }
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
        let m = |kind: &str, region: &str| Media { kind: kind.into(), region: region.into(), format: "jpg".into() };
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
}
