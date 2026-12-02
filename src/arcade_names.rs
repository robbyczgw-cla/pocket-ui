//! Arcade sets recognised by their **short name**: an FBNeo or MAME romset is a zip named after the set ("sf2ce.zip",
//! "mslug.zip", "kof98.zip"), not after the game, and its checksum says nothing (the zip holds many chips, packed by
//! whatever tool). The set's name is what names it: libretro-database's FBNeo list gives each set's full title
//! ("Street Fighter II': Champion Edition (World 920513)"), which is the name the libretro thumbnail collections
//! ("FBNeo - Arcade Games", "MAME", "SNK - Neo Geo") file their pictures under (`covers::pick`), and the short name
//! is what ScreenScraper knows an arcade set by (`romnom`, `screenscraper::run_until`).
//!
//! **The list.** `metadat/fbneo-split/FBNeo - Arcade Games.dat` of libretro-database (clrmamepro format, one
//! `game ( name "…" … rom ( name <set>.zip … ) )` per set, about 7,700 sets, 2 MB as text), downloaded once by the thread
//! that recognises the cartridges (`rom_id::run_until`) when the Pocket is online and the library has arcade games,
//! kept as `<data>/identify/FBNeo - Arcade Games.sets.tsv` (set, name) and fetched again after `DAT_MAX_AGE`, like the
//! No-Intro lists. pocket-ui ships none of it (docs/LICENCES.md). The pictures look the title up as it is; the shelf
//! shows it as people say it ([`shelf_title`]: "sf2ce.zip" is "Street Fighter II': Champion Edition"), unless a
//! gamelist or RomM names the game (`library::load_with`). Before the list's first download (offline) the shelf shows
//! the file's name. The file stays as it is, and everything kept about a game goes by its path.
//!
//! **Hopeless asks.** ScreenScraper counts every game it doesn't know against the account's daily allowance of
//! unknown games (`maxrequestskoperday`); when that is used up, nothing more is looked up that day, for any system.
//! [`worth_asking`] keeps out what can't be found by name: a file that isn't a zip or 7z, a name that isn't a set's
//! (spaces, capitals, tags), a BIOS, and, once the list is on the card, a set the list doesn't have.

use std::collections::HashMap;
use std::io;
use std::path::{Path, PathBuf};

use crate::rom_id::{Names, DAT_MAX_AGE};

/// The list's name in libretro-database (and the thumbnail collection of the same name).
pub const DAT: &str = "FBNeo - Arcade Games";

const SOURCE: &str = "https://raw.githubusercontent.com/libretro/libretro-database/master/metadat/fbneo-split";

/// ROCKNIX folders whose games are arcade romsets named by their set (`layouts.rs` maps the other cards' names onto
/// these).
pub fn is_arcade(system: &str) -> bool {
    matches!(system, "arcade" | "fbneo" | "fbn" | "mame" | "cps1" | "cps2" | "cps3" | "neogeo")
}

/// Sets that are a board's BIOS or a shared part, never a game of their own: no box, and ScreenScraper doesn't know
/// them as games.
const BIOS: &[&str] = &[
    "neogeo", "neocdz", "pgm", "skns", "decocass", "isgsm", "nmk004", "ym2608", "cchip", "qsound", "namcoc69", "namcoc70",
    "namcoc75", "bubsys", "midssio", "hiscore", "stvbios", "naomi", "awbios", "cpzn1", "cpzn2", "taitofx1", "konamigx",
];

/// Where libretro-database keeps the list.
pub fn dat_url() -> String {
    format!("{SOURCE}/{}.dat", crate::covers::percent_encode(DAT))
}

/// Downloads the list (2 MB as text). None offline.
pub fn fetch_dat() -> Option<String> {
    crate::covers::fetch_text(&dat_url())
}

/// The set a file is ("sf2ce" for `sf2ce.zip`): a zip or 7z whose name is a set's (lowercase letters, digits and `_`,
/// at most 20 of them). None for anything else ("Street Fighter II (World).zip" is a name, not a set).
pub fn set_of(rom: &Path) -> Option<String> {
    let ext = rom.extension()?.to_str()?.to_ascii_lowercase();
    if !matches!(ext.as_str(), "zip" | "7z") {
        return None;
    }
    let stem = rom.file_stem()?.to_str()?;
    let ok = (1..=20).contains(&stem.len()) && stem.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_');
    ok.then(|| stem.to_string())
}

/// The list's sets and their names (clrmamepro format): `sf2ce` → "Street Fighter II': Champion Edition (World 920513)".
/// A BIOS is left out.
pub fn parse_dat(text: &str) -> HashMap<String, String> {
    let mut out = HashMap::new();
    let mut game: Option<String> = None;
    for line in text.lines() {
        let line = line.trim_start();
        if line.starts_with("game (") || line.starts_with("game(") {
            game = None;
        } else if let Some(rest) = line.strip_prefix("name \"") {
            if game.is_none() {
                game = rest.split('"').next().map(str::to_string);
            }
        } else if let Some(rest) = line.strip_prefix("rom ( name ").or_else(|| line.strip_prefix("rom (name ")) {
            let Some(name) = &game else { continue };
            let Some(set) = rest.split_whitespace().next().and_then(|f| set_of(Path::new(f))) else { continue };
            // "PGM (Polygame Master) System BIOS"; not "Street Fighter III: New Generation (… BIOS set 1)", a game.
            if BIOS.contains(&set.as_str()) || name.ends_with("BIOS") {
                continue;
            }
            out.entry(set).or_insert_with(|| name.clone());
        }
    }
    out
}

fn dir(data_dir: &Path) -> PathBuf {
    data_dir.join("identify")
}

fn table_path(data_dir: &Path) -> PathBuf {
    dir(data_dir).join(format!("{DAT}.sets.tsv"))
}

/// The set → name table kept on the card, if any.
pub fn load_table(data_dir: &Path) -> Option<HashMap<String, String>> {
    let text = crate::background_io::read_to_string(table_path(data_dir)).ok()?;
    Some(text.lines().filter_map(|l| l.split_once('\t')).map(|(s, n)| (s.to_string(), n.to_string())).collect())
}

fn store_table(data_dir: &Path, table: &HashMap<String, String>) -> io::Result<()> {
    let mut lines: Vec<String> = table.iter().map(|(s, n)| format!("{s}\t{n}\n")).collect();
    lines.sort();
    std::fs::create_dir_all(dir(data_dir))?;
    crate::fsutil::write_atomic_bulk(&table_path(data_dir), lines.concat().as_bytes())
}

/// Whether the list should be fetched (none yet, or older than `DAT_MAX_AGE`).
fn table_due(data_dir: &Path) -> bool {
    crate::background_io::metadata(table_path(data_dir))
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.elapsed().ok())
        .is_none_or(|age| age > DAT_MAX_AGE)
}

/// The names the list on the card gives the arcade games of `games` (system id, ROM path). Reads the list only, no game
/// file: quick enough for the cover download.
pub fn known(data_dir: &Path, games: &[(String, PathBuf)]) -> Names {
    let mut out = Names::new();
    if !games.iter().any(|(sys, _)| is_arcade(sys)) {
        return out;
    }
    let Some(table) = load_table(data_dir) else { return out };
    for (_, rom) in games.iter().filter(|(sys, _)| is_arcade(sys)) {
        if let Some(name) = set_of(rom).and_then(|s| table.get(&s)) {
            out.insert(rom.clone(), name.clone());
        }
    }
    out
}

/// The title an arcade set shows on the shelf, the spines, the card, the search and Continue: the list's title as
/// people say it (`disc_serial::shelf_name`: "Street Fighter II': Champion Edition (World 920513)" is "Street Fighter
/// II': Champion Edition"), and of a title with two names ("The King of Fighters '98 - The Slugfest / King of Fighters
/// '98 - Dream Match Never Ends") the first. None when nothing is left (the caller keeps the file's name).
pub fn shelf_title(list_title: &str) -> Option<String> {
    let first = list_title.split(" / ").next().unwrap_or(list_title);
    let shown = crate::disc_serial::shelf_name(first);
    (!shown.trim().is_empty()).then_some(shown)
}

/// [`shelf_title`] for every set `known` names (path → the list's title), and the list's whole title for sets of one
/// folder that would show the same name ("sf2ce" and its US clone "sf2ceua" are both "Street Fighter II': Champion
/// Edition"): "… (World 920513)" and "… (USA 920313)" tell them apart, as other arcade frontends show them.
pub fn shelf_titles(known: &Names) -> Names {
    let shown: Vec<(&PathBuf, &String, String)> =
        known.iter().filter_map(|(rom, title)| Some((rom, title, shelf_title(title)?))).collect();
    let mut count: HashMap<(Option<&Path>, String), usize> = HashMap::new();
    for (rom, _, s) in &shown {
        *count.entry((rom.parent(), s.to_lowercase())).or_default() += 1;
    }
    shown
        .into_iter()
        .map(|(rom, title, s)| {
            let twin = count[&(rom.parent(), s.to_lowercase())] > 1;
            (rom.clone(), if twin { title.clone() } else { s })
        })
        .collect()
}

/// Whether ScreenScraper may be asked for this arcade file by its set name: a set's name, not a BIOS, and in a folder
/// named after FBNeo (`fbneo`, `fbn`) listed when the list (`table`, None before its first download) is on the card. Other
/// folders may hold MAME sets the FBNeo list doesn't have ("blitz"), so the list doesn't rule them out.
pub fn worth_asking(system: &str, rom: &Path, table: Option<&HashMap<String, String>>) -> bool {
    let Some(set) = set_of(rom) else { return false };
    let fbneo_only = matches!(system, "fbneo" | "fbn");
    !BIOS.contains(&set.as_str()) && (!fbneo_only || table.is_none_or(|t| t.contains_key(&set)))
}

/// What [`run_until`] did.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Fetched {
    /// The list was wanted and couldn't be had (offline): the arcade games keep their file names until then.
    pub list_missing: bool,
    /// The list was downloaded and kept this time: the shelf names its sets anew (`App::identify_event`).
    pub stored: bool,
    /// A game started: the list is not kept yet, so the next run fetches it again and takes its games off the
    /// `.missing` lists then (a cancelled read would have left them there for good).
    pub stopped: bool,
}

/// Gets the list when the library has arcade games and the card lacks it or it is old (`fetch(DAT)`: its text, None
/// offline). A list fetched for the first time takes the games it names off the `.missing` lists, so their pictures
/// are looked up again under the set's name.
pub fn run_until(data_dir: &Path, games: &[(String, PathBuf)], fetch: &dyn Fn(&str) -> Option<String>, stop: impl Fn() -> bool) -> Fetched {
    let arcade: Vec<&(String, PathBuf)> = games.iter().filter(|(sys, _)| is_arcade(sys)).collect();
    if arcade.is_empty() || stop() {
        return Fetched::default();
    }
    let had = load_table(data_dir);
    if !table_due(data_dir) {
        return Fetched::default();
    }
    let Some(new) = fetch(DAT).map(|t| parse_dat(&t)).filter(|t| !t.is_empty()) else {
        return Fetched { list_missing: had.is_none(), stopped: stop(), ..Fetched::default() };
    };
    if stop() {
        return Fetched { stopped: true, ..Fetched::default() };
    }
    if had.is_none() {
        for (sys, rom) in arcade {
            if set_of(rom).is_some_and(|s| new.contains_key(&s)) {
                crate::rom_id::unlist_everywhere(data_dir, sys, rom);
            }
        }
        // Kept only after its games are off the `.missing` lists: a stop meanwhile does it all again next time.
        if stop() {
            return Fetched { stopped: true, ..Fetched::default() };
        }
    }
    // The same list again only renews its age: the shelf's names stay.
    let changed = had.as_ref() != Some(&new);
    let kept = store_table(data_dir, &new).is_ok();
    Fetched { stored: kept && changed, ..Fetched::default() }
}

#[cfg(test)]
#[path = "arcade_names_tests.rs"]
pub(crate) mod tests;
