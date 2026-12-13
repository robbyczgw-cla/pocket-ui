//! Arcade sets recognised by their **short name**: an FBNeo or MAME romset is a zip named after the set ("sf2ce.zip",
//! "mslug.zip", "kof98.zip"), not after the game, and its checksum says nothing (the zip holds many chips, packed by
//! whatever tool). The set's name is what names it: libretro-database's FBNeo list gives each set's full title
//! ("Street Fighter II': Champion Edition (World 920513)"), which is the name the libretro thumbnail collections
//! ("FBNeo - Arcade Games", "MAME", "SNK - Neo Geo") file their pictures under (`covers::pick`), and the short name
//! is what ScreenScraper knows an arcade set by (`romnom`, `screenscraper::run_until`). Flycast's Atomiswave and NAOMI
//! boards and Supermodel's Model 3 are romsets too ([`BOARDS`]): Atomiswave's titles come from libretro's own
//! Atomiswave list, the others are asked for by set name only.
//!
//! **The list.** `metadat/fbneo-split/FBNeo - Arcade Games.dat` of libretro-database (clrmamepro format, one
//! `game ( name "…" … rom ( name <set>.zip … ) )` per set, about 7,700 sets, 2 MB as text), downloaded once by the thread
//! that recognises the cartridges (`rom_id::run_until`) when the Pocket is online and the library has arcade games,
//! kept as `<data>/identify/FBNeo - Arcade Games.sets.tsv` (set, name) and fetched again after `DAT_MAX_AGE`, like the
//! No-Intro lists. pocket-ui ships none of it (NOTICE.md). The pictures look the title up as it is; the shelf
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

const SOURCE: &str = "https://raw.githubusercontent.com/libretro/libretro-database/master";

/// An arcade board family whose games are romsets named by their set, and the list that gives each set its title.
#[derive(Debug, PartialEq, Eq)]
pub struct Board {
    /// ROCKNIX folders of the board's games (`layouts.rs` maps the other cards' names onto these).
    pub systems: &'static [&'static str],
    /// Its list in libretro-database, by name (also its table's name on the card); None: there is none, the set's name
    /// is all ScreenScraper is asked by and the thumbnail collection is searched by the file's name.
    pub dat: Option<&'static str>,
    /// Where in libretro-database the list is.
    folder: &'static str,
}

/// Every board family. FBNeo's list (`set_fp1` lines, the set in the `rom` line) names the FBNeo and MAME folders;
/// libretro's own Atomiswave list (`id "set"` lines) the Atomiswave sets. NAOMI, NAOMI 2 and Model 3 have no list of
/// their sets there: ScreenScraper knows them by set name.
pub const BOARDS: &[Board] = &[
    Board { systems: &["arcade", "fbneo", "fbn", "mame", "cps1", "cps2", "cps3", "neogeo"], dat: Some(DAT), folder: "metadat/fbneo-split" },
    Board { systems: &["atomiswave"], dat: Some("Atomiswave"), folder: "dat" },
    Board { systems: &["naomi", "naomi2", "model3"], dat: None, folder: "" },
];

/// The board family of a folder id.
pub fn board(system: &str) -> Option<&'static Board> {
    BOARDS.iter().find(|b| b.systems.contains(&system))
}

/// Folders whose games are arcade romsets named by their set (every [`BOARDS`] family).
pub fn is_arcade(system: &str) -> bool {
    board(system).is_some()
}

/// Sets that are a board's BIOS or a shared part, never a game of their own: no box, and ScreenScraper doesn't know
/// them as games. Flycast's boards: `awbios`, `naomi`, `naomi2` and the NAOMI boards' own BIOS sets.
const BIOS: &[&str] = &[
    "neogeo", "neocdz", "pgm", "skns", "decocass", "isgsm", "nmk004", "ym2608", "cchip", "qsound", "namcoc69", "namcoc70",
    "namcoc75", "bubsys", "midssio", "hiscore", "stvbios", "naomi", "naomi2", "awbios", "hod2bios", "f355bios",
    "airlbios", "naomigd", "cpzn1", "cpzn2", "taitofx1", "konamigx",
];

/// Whether `dat` is one of the boards' lists (`rom_id::fetch_dat` fetches it from here).
pub fn is_list(dat: &str) -> bool {
    BOARDS.iter().any(|b| b.dat == Some(dat))
}

/// Where libretro-database keeps a board's list.
pub fn list_url(dat: &str) -> Option<String> {
    let b = BOARDS.iter().find(|b| b.dat == Some(dat))?;
    Some(format!("{SOURCE}/{}/{}.dat", b.folder, crate::covers::percent_encode(dat)))
}

/// Where libretro-database keeps the FBNeo list.
pub fn dat_url() -> String {
    list_url(DAT).unwrap_or_default()
}

/// Downloads a board's list (FBNeo's is 2 MB as text). None offline.
pub fn fetch_list(dat: &str) -> Option<String> {
    crate::covers::fetch_text(&list_url(dat)?)
}

/// Downloads the FBNeo list. None offline.
pub fn fetch_dat() -> Option<String> {
    fetch_list(DAT)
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
/// FBNeo's list names the set in its `rom` line (`sf2ce.zip`), libretro's Atomiswave list in an `id "dolphin"` line
/// (its `rom` lines are the board's chips). A BIOS is left out.
pub fn parse_dat(text: &str) -> HashMap<String, String> {
    let mut out = HashMap::new();
    let mut game: Option<String> = None;
    let mut id: Option<String> = None;
    let keep = |set: String, name: &str, out: &mut HashMap<String, String>| {
        // "PGM (Polygame Master) System BIOS"; not "Street Fighter III: New Generation (… BIOS set 1)", a game.
        if !BIOS.contains(&set.as_str()) && !name.ends_with("BIOS") {
            out.entry(set).or_insert_with(|| name.to_string());
        }
    };
    for line in text.lines() {
        let line = line.trim_start();
        if line.starts_with("game (") || line.starts_with("game(") {
            (game, id) = (None, None);
        } else if let Some(rest) = line.strip_prefix("id \"") {
            id = rest.split('"').next().and_then(|set| set_of(Path::new(&format!("{set}.zip"))));
            if let Some(name) = &game {
                if let Some(set) = id.take() {
                    keep(set, name, &mut out);
                }
            }
        } else if let Some(rest) = line.strip_prefix("name \"") {
            if game.is_none() {
                game = rest.split('"').next().map(str::to_string);
                if let (Some(set), Some(name)) = (id.take(), &game) {
                    keep(set, name, &mut out);
                }
            }
        } else if let Some(rest) = line.strip_prefix("rom ( name ").or_else(|| line.strip_prefix("rom (name ")) {
            let Some(name) = &game else { continue };
            let Some(set) = rest.split_whitespace().next().and_then(|f| set_of(Path::new(f))) else { continue };
            keep(set, name, &mut out);
        }
    }
    out
}

fn dir(data_dir: &Path) -> PathBuf {
    data_dir.join("identify")
}

fn table_path(data_dir: &Path, dat: &str) -> PathBuf {
    dir(data_dir).join(format!("{dat}.sets.tsv"))
}

/// The FBNeo set → name table kept on the card, if any.
pub fn load_table(data_dir: &Path) -> Option<HashMap<String, String>> {
    load_list(data_dir, DAT)
}

/// A board list's set → name table kept on the card, if any.
pub fn load_list(data_dir: &Path, dat: &str) -> Option<HashMap<String, String>> {
    let text = crate::background_io::read_to_string(table_path(data_dir, dat)).ok()?;
    Some(text.lines().filter_map(|l| l.split_once('\t')).map(|(s, n)| (s.to_string(), n.to_string())).collect())
}

fn store_table(data_dir: &Path, dat: &str, table: &HashMap<String, String>) -> io::Result<()> {
    let mut lines: Vec<String> = table.iter().map(|(s, n)| format!("{s}\t{n}\n")).collect();
    lines.sort();
    std::fs::create_dir_all(dir(data_dir))?;
    crate::fsutil::write_atomic_bulk(&table_path(data_dir, dat), lines.concat().as_bytes())
}

/// Whether the list should be fetched (none yet, or older than `DAT_MAX_AGE`).
fn table_due(data_dir: &Path, dat: &str) -> bool {
    crate::background_io::metadata(table_path(data_dir, dat))
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.elapsed().ok())
        .is_none_or(|age| age > DAT_MAX_AGE)
}

/// The names the lists on the card give the arcade games of `games` (system id, ROM path), each set by its own board's
/// list. Reads the lists only, no game file: quick enough for the cover download.
pub fn known(data_dir: &Path, games: &[(String, PathBuf)]) -> Names {
    let mut out = Names::new();
    for b in BOARDS {
        let Some(dat) = b.dat else { continue };
        let mine: Vec<&PathBuf> = games.iter().filter(|(sys, _)| b.systems.contains(&sys.as_str())).map(|(_, rom)| rom).collect();
        if mine.is_empty() {
            continue;
        }
        let Some(table) = load_list(data_dir, dat) else { continue };
        for rom in mine {
            if let Some(name) = set_of(rom).and_then(|s| table.get(&s)) {
                out.insert(rom.clone(), name.clone());
            }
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

/// Gets each board's list when the library has its games and the card lacks the list or it is old (`fetch(dat)`: its
/// text, None offline). A list fetched for the first time takes the games it names off the `.missing` lists, so their
/// pictures are looked up again under the set's name.
pub fn run_until(data_dir: &Path, games: &[(String, PathBuf)], fetch: &dyn Fn(&str) -> Option<String>, stop: impl Fn() -> bool) -> Fetched {
    let mut out = Fetched::default();
    for b in BOARDS {
        let Some(dat) = b.dat else { continue };
        let mine: Vec<&(String, PathBuf)> = games.iter().filter(|(sys, _)| b.systems.contains(&sys.as_str())).collect();
        if mine.is_empty() {
            continue;
        }
        let got = run_list(data_dir, dat, &mine, fetch, &stop);
        out.list_missing |= got.list_missing;
        out.stored |= got.stored;
        if got.stopped {
            return Fetched { stopped: true, ..out };
        }
    }
    out
}

fn run_list(data_dir: &Path, dat: &str, arcade: &[&(String, PathBuf)], fetch: &dyn Fn(&str) -> Option<String>, stop: &dyn Fn() -> bool) -> Fetched {
    if stop() {
        return Fetched::default();
    }
    let had = load_list(data_dir, dat);
    if !table_due(data_dir, dat) {
        return Fetched::default();
    }
    let Some(new) = fetch(dat).map(|t| parse_dat(&t)).filter(|t| !t.is_empty()) else {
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
    let kept = store_table(data_dir, dat, &new).is_ok();
    Fetched { stored: kept && changed, ..Fetched::default() }
}

#[cfg(test)]
#[path = "arcade_names_tests.rs"]
pub(crate) mod tests;
