//! The games on a Miyoo Mini card: `Roms/<FOLDER>/` as Allium, Onion and the stock firmware lay them out, read into
//! pocket-ui's own `library::System` / `library::Game` (so the names, the favourites and recents files and the case art
//! work as on the big pocket-ui). A folder is known by its Miyoo name ("GBA", "SFC", "FC", "PS") or by pocket-ui's
//! system id ("gba", "snes"); its games are the files with the system's extensions, at most one folder deep.

use std::path::{Path, PathBuf};

use pocket_ui::library::{Game, System};

/// (Miyoo folder names, pocket-ui system id, extensions). The folder names are the ones Allium's consoles.toml and
/// Onion's Emu configs use for the systems the Mini runs well (each one both start: Allium's patterns include SGB, FDS,
/// PSX, PS1 and CPS1 to CPS3, as Onion's own folders); the extensions add the archives the cores open.
pub(crate) const SYSTEMS: &[(&[&str], &str, &[&str])] = &[
    (&["GB", "SGB"], "gb", &["gb", "zip", "7z"]),
    (&["GBC"], "gbc", &["gbc", "zip", "7z"]),
    (&["GBA"], "gba", &["gba", "zip", "7z"]),
    (&["FC", "NES", "FDS"], "nes", &["nes", "fds", "zip", "7z"]),
    (&["SFC", "SNES"], "snes", &["sfc", "smc", "zip", "7z"]),
    (&["MD", "GENESIS"], "megadrive", &["md", "gen", "bin", "smd", "zip", "7z"]),
    (&["MS", "SMS"], "mastersystem", &["sms", "zip", "7z"]),
    (&["GG"], "gamegear", &["gg", "zip", "7z"]),
    (&["PCE", "TG16"], "pcengine", &["pce", "zip", "7z"]),
    (&["NGP", "NGPC"], "ngp", &["ngp", "ngc", "zip", "7z"]),
    (&["WS", "WSC"], "wonderswan", &["ws", "wsc", "zip", "7z"]),
    (&["ATARI", "A2600"], "atari2600", &["a26", "bin", "zip"]),
    (&["LYNX"], "atarilynx", &["lnx", "zip"]),
    (&["VB"], "virtualboy", &["vb", "vboy", "zip"]),
    (&["POKE", "POKEMINI"], "pokemini", &["min", "zip"]),
    (&["SEGACD"], "segacd", &["chd", "cue", "m3u"]),
    (&["PS", "PSX", "PS1"], "psx", &["chd", "pbp", "cue", "m3u", "iso"]),
    (&["PICO", "PICO8"], "pico8", &["p8", "png"]),
    (&["ARCADE", "FBNEO", "MAME", "CPS1", "CPS2", "CPS3"], "arcade", &["zip", "7z"]),
    (&["NEOGEO"], "neogeo", &["zip", "7z"]),
];

/// The pocket-ui system id and extensions of a `Roms/` folder, by its name; `None`: not a game folder we know.
pub fn system_of_folder(folder: &str) -> Option<(&'static str, &'static [&'static str])> {
    SYSTEMS.iter().find(|(names, id, _)| names.iter().any(|n| n.eq_ignore_ascii_case(folder)) || id.eq_ignore_ascii_case(folder)).map(|(_, id, ext)| (*id, *ext))
}

/// The full name of a system for the header: pocket-ui's own (in the player's language).
pub fn full_name(id: &str) -> String {
    pocket_ui::document_library::system_name(id)
}

/// Every system with games under `roms` (the card's `Roms` folder), in name order, games in name order.
pub fn scan(roms: &Path) -> Vec<System> {
    let Ok(dir) = std::fs::read_dir(roms) else { return Vec::new() };
    let mut systems: Vec<System> = Vec::new();
    // The kind from the directory entry itself: no stat per entry (on FAT each is a linear search of the folder).
    let mut folders: Vec<PathBuf> = dir.flatten().filter(|e| is_dir(e)).map(|e| e.path()).collect();
    folders.sort();
    for folder in folders {
        let Some(name) = folder.file_name().and_then(|n| n.to_str()) else { continue };
        let Some((id, exts)) = system_of_folder(name) else { continue };
        let mut games = Vec::new();
        collect(&folder, exts, 1, &mut games);
        if games.is_empty() {
            continue;
        }
        match systems.iter_mut().find(|s| s.name == id) {
            Some(s) => s.games.extend(games),
            None => systems.push(System { name: id.to_string(), fullname: full_name(id), emulator: None, core: None, emulators: Vec::new(), parts: Vec::new(), games }),
        }
    }
    for s in &mut systems {
        s.games.sort_by_cached_key(|g| g.name.to_lowercase());
    }
    systems.sort_by_cached_key(|s| s.fullname.to_lowercase());
    systems
}

/// A folder, by the directory entry's own type (a link is followed with one stat, as before).
fn is_dir(e: &std::fs::DirEntry) -> bool {
    match e.file_type() {
        Ok(t) if t.is_symlink() => e.path().is_dir(),
        Ok(t) => t.is_dir(),
        Err(_) => e.path().is_dir(),
    }
}

fn collect(dir: &Path, exts: &[&str], depth: u32, out: &mut Vec<Game>) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        let os_name = e.file_name();
        let Some(file) = os_name.to_str() else { continue };
        // Box art, guides, hidden files and macOS litter are not games.
        if file.starts_with('.') || file.eq_ignore_ascii_case("Imgs") || file.eq_ignore_ascii_case("Guides") || file.eq_ignore_ascii_case(SPINES) {
            continue;
        }
        let dir_here = is_dir(&e);
        if dir_here {
            if depth > 0 {
                collect(&e.path(), exts, depth - 1, out);
            }
            continue;
        }
        let Some((stem, ext)) = file.rsplit_once('.') else { continue };
        if stem.is_empty() || !exts.iter().any(|x| x.eq_ignore_ascii_case(ext)) {
            continue;
        }
        out.push(Game { name: pocket_ui::disc_serial::shelf_name(stem), path: e.path() });
    }
}

/// The folder of the card's own spine pictures beside the games (`Roms/GBA/spines/<file name>.png|jpg`), as `Imgs` is
/// for the box art.
pub const SPINES: &str = "spines";

/// The box art of a game: the card's own (`Imgs/<file name>.png|jpg` beside the game or in a folder above, as Allium,
/// Onion and the stock firmware keep it), else the cover pocket-ui itself saved (`<data>/covers/<system>/`). Each
/// `Imgs` folder is listed once (one directory read, not a file test per game: the card is slow FAT).
#[derive(Default)]
pub struct ImgIndex {
    dirs: std::collections::HashMap<PathBuf, std::collections::HashSet<String>>,
}

impl ImgIndex {
    fn listed(&mut self, dir: &Path) -> &std::collections::HashSet<String> {
        self.dirs.entry(dir.to_path_buf()).or_insert_with(|| {
            std::fs::read_dir(dir).map(|rd| rd.flatten().filter_map(|e| e.file_name().into_string().ok()).collect()).unwrap_or_default()
        })
    }

    /// A folder's listing read again next time (a cover was saved into it).
    pub fn forget(&mut self, dir: &Path) {
        self.dirs.remove(dir);
    }

    pub fn cover_path(&mut self, system: &str, rom: &Path, data_dir: &Path) -> Option<PathBuf> {
        let stem = rom.file_stem()?.to_str()?;
        let mut name = String::with_capacity(stem.len() + 5);
        let mut dir = rom.parent();
        for _ in 0..3 {
            let Some(d) = dir else { break };
            let imgs = d.join("Imgs");
            let listed = self.listed(&imgs);
            if !listed.is_empty() {
                for ext in ["png", "jpg", "jpeg"] {
                    name.clear();
                    name.push_str(stem);
                    name.push('.');
                    name.push_str(ext);
                    if listed.contains(&name) {
                        return Some(imgs.join(&name));
                    }
                }
            }
            if d.file_name().is_some_and(|n| n.eq_ignore_ascii_case("Roms")) {
                break;
            }
            dir = d.parent();
        }
        let own = pocket_ui::covers::cover_path(data_dir, system, rom);
        let (dir, fname) = (own.parent()?.to_path_buf(), own.file_name()?.to_str()?);
        self.listed(&dir).contains(fname).then_some(own)
    }

    /// The photo of a game's real spine: the card's own (`spines/<file name>.png|jpg` beside the game or in a folder
    /// above, up to `Roms/<SYSTEM>`), else the one ScreenScraper brought (`<data>/boxsides/<system>/<file name>.png`,
    /// where the big pocket-ui keeps it: `pocket_ui::screenscraper::path`). None: the case gets its painted spine.
    pub fn spine_path(&mut self, system: &str, rom: &Path, data_dir: &Path) -> Option<PathBuf> {
        let stem = rom.file_stem()?.to_str()?;
        let mut name = String::with_capacity(stem.len() + 5);
        let mut dir = rom.parent();
        for _ in 0..3 {
            let Some(d) = dir else { break };
            if d.file_name().is_some_and(|n| n.eq_ignore_ascii_case("Roms")) {
                break;
            }
            let spines = d.join(SPINES);
            let listed = self.listed(&spines);
            if !listed.is_empty() {
                for ext in ["png", "jpg", "jpeg"] {
                    name.clear();
                    name.push_str(stem);
                    name.push('.');
                    name.push_str(ext);
                    if listed.contains(&name) {
                        return Some(spines.join(&name));
                    }
                }
            }
            dir = d.parent();
        }
        let got = pocket_ui::screenscraper::path(data_dir, pocket_ui::screenscraper::Face::BoxSide, system, rom);
        let (dir, fname) = (got.parent()?.to_path_buf(), got.file_name()?.to_str()?);
        self.listed(&dir).contains(fname).then_some(got)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn miyoo_folders_map_to_pocket_ui_systems() {
        assert_eq!(system_of_folder("SFC").map(|s| s.0), Some("snes"));
        assert_eq!(system_of_folder("fc").map(|s| s.0), Some("nes"));
        assert_eq!(system_of_folder("PS").map(|s| s.0), Some("psx"));
        assert_eq!(system_of_folder("gba").map(|s| s.0), Some("gba"));
        assert_eq!(system_of_folder("Imgs"), None);
    }

    /// The folder names Allium's consoles.toml and OnionOS's own folders use beside the short ones: their games are on
    /// the shelf too (both systems start them), in the system they belong to.
    #[test]
    fn allium_s_and_onion_s_other_folder_names_show_their_games() {
        for (folder, id) in [("PSX", "psx"), ("PS1", "psx"), ("FDS", "nes"), ("SGB", "gb"), ("CPS1", "arcade"), ("CPS2", "arcade"), ("CPS3", "arcade")] {
            assert_eq!(system_of_folder(folder).map(|s| s.0), Some(id), "{folder}");
        }
        let root = std::env::temp_dir().join(format!("mini-lib-alias-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        for (dir, file) in [("PSX", "Vagrant Story.chd"), ("FDS", "Zelda no Densetsu.fds"), ("FC", "Kirby's Adventure.nes"), ("CPS2", "ssf2t.zip")] {
            std::fs::create_dir_all(root.join("Roms").join(dir)).unwrap();
            std::fs::write(root.join("Roms").join(dir).join(file), b"x").unwrap();
        }
        let systems = scan(&root.join("Roms"));
        let count = |id: &str| systems.iter().find(|s| s.name == id).map_or(0, |s| s.games.len());
        assert_eq!((count("psx"), count("nes"), count("arcade")), (1, 2, 1), "FDS joins FC's shelf");
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn scan_reads_games_and_finds_their_box_art() {
        let root = std::env::temp_dir().join(format!("mini-lib-{}", std::process::id()));
        let gba = root.join("Roms/GBA");
        std::fs::create_dir_all(gba.join("Imgs")).unwrap();
        std::fs::write(gba.join("Advance Wars (USA).gba"), b"x").unwrap();
        std::fs::write(gba.join("notes.txt"), b"x").unwrap();
        std::fs::write(gba.join("Imgs/Advance Wars (USA).png"), b"x").unwrap();
        let systems = scan(&root.join("Roms"));
        assert_eq!(systems.len(), 1);
        assert_eq!(systems[0].name, "gba");
        assert_eq!(systems[0].games.len(), 1);
        assert_eq!(systems[0].games[0].name, "Advance Wars");
        let cover = ImgIndex::default().cover_path("gba", &systems[0].games[0].path, &root.join("data"));
        assert_eq!(cover, Some(gba.join("Imgs/Advance Wars (USA).png")));
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn an_empty_or_missing_card_is_an_empty_library() {
        assert!(scan(Path::new("/nonexistent/Roms")).is_empty());
    }
}
