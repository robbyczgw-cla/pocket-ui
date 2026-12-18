//! Settings → Games → RomM, how much of a big RomM library comes onto the card: **Show games** (all of the server's, or only
//! those downloaded to this handheld) and **Box art for** (all games, or downloaded games only; a not-downloaded game's
//! pictures then come when its card is opened), and **Box art from RomM first** (RomM's covers before the libretro
//! collection's and ScreenScraper's, `romm::covers_first`). Kept in `<data>/romm/shelf.json`.
//!
//! * An existing pairing without the file keeps All and All: nothing changes by itself. A new pairing writes the file with
//!   Box art undecided; the first list read decides it ([`Prefs::decide`]): Downloaded games for a list of more than
//!   [`BIG`] games, else All games, and the page says why once.
//! * The shelf's not-downloaded RomM games are the ones `romm::shelf_games` placed (where their download will go); each
//!   read of the library publishes them here when it is through ([`publish_remote`]), so asking "is this one on the card"
//!   needs no look at the card. Before the first read of a start nothing is known ([`remote_known`]), and the art runs wait.
//! * With Show games Downloaded those games stay off the shelf, kept aside for Search ([`off_shelf`]): its "All RomM" finds
//!   them, and they still count as not on the card here.
//! * **Delete art of games not on this handheld**: the pictures our own downloads keep for such games, by the paths the
//!   downloaders write ([`art_files`]): box art, screenshots, title screens and ScreenScraper's faces. A file is ours to
//!   delete only when it is a plain file directly in one of those cache folders, under the data folder, with no link on the
//!   way, and no file on the card (shown, hidden, any name in any case) has the same picture ([`owned_art`], [`art_files`]);
//!   right before each file goes, its game is checked to be still not on the card ([`delete_art`]). A player's own covers
//!   (`covers::custom`) and anything else are never touched.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use serde::{Deserialize, Serialize};

/// The file in `<data>/romm/`.
pub const FILE: &str = "shelf.json";
/// A new pairing's list with more games than this starts with Box art for: Downloaded games.
pub const BIG: usize = 2_000;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Games {
    #[default]
    All,
    Downloaded,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Art {
    #[default]
    All,
    Downloaded,
    /// A new pairing whose list hasn't been read yet: All until it is ([`Prefs::decide`]).
    Undecided,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Prefs {
    #[serde(default)]
    pub games: Games,
    #[serde(default)]
    pub art: Art,
    /// The list decided Box art for by its size: the page says so (cleared once the player changes the row).
    #[serde(default)]
    pub art_by_size: bool,
    /// **Box art from RomM first**: a box art download asks RomM for the cover of a game it has before the libretro
    /// collection and ScreenScraper (`romm::covers_first`). Off unless the player switches it on; kept in the file only
    /// while on.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub romm_first: bool,
}

impl Prefs {
    /// From `<data>/romm/shelf.json`; no file or a broken one is All and All.
    pub fn load(data_dir: &Path) -> Prefs {
        crate::background_io::read_to_string(file(data_dir)).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
    }

    pub fn save(&self, data_dir: &Path) -> std::io::Result<()> {
        std::fs::create_dir_all(crate::romm::dir(data_dir))?;
        crate::fsutil::write_atomic(&file(data_dir), &serde_json::to_vec_pretty(self).map_err(std::io::Error::other)?)
    }

    /// Changes the kept choices one writer at a time (the page's presses, the first list's decision, unpairing): `f` gets
    /// what the file has now. The choices as kept, or why they couldn't be.
    pub fn update(data_dir: &Path, f: impl FnOnce(&mut Prefs)) -> std::io::Result<Prefs> {
        let _one = WRITER.lock().unwrap_or_else(|e| e.into_inner());
        let mut p = Prefs::load(data_dir);
        f(&mut p);
        p.save(data_dir)?;
        Ok(p)
    }

    /// A first pairing (no `shelf.json` yet, which unpairing writes): Box art for is left to the first list. Under the
    /// same lock as [`update`](Self::update).
    pub fn first_pairing(data_dir: &Path) {
        let _one = WRITER.lock().unwrap_or_else(|e| e.into_inner());
        if !crate::background_io::exists(file(data_dir)) {
            let _ = Prefs::default().for_new_pairing().save(data_dir);
        }
    }

    /// A new pairing: games shown as before, Box art decided by the first list.
    pub fn for_new_pairing(self) -> Prefs {
        Prefs { art: Art::Undecided, art_by_size: false, ..self }
    }

    /// The first list after a pairing came with `games` games: Box art for is decided. True when it changed.
    pub fn decide(&mut self, games: usize) -> bool {
        if self.art != Art::Undecided {
            return false;
        }
        self.art = if games > BIG { Art::Downloaded } else { Art::All };
        self.art_by_size = self.art == Art::Downloaded;
        true
    }

    /// Art only for games on the card.
    pub fn art_downloaded_only(&self) -> bool {
        self.art == Art::Downloaded
    }

    pub fn games_downloaded_only(&self) -> bool {
        self.games == Games::Downloaded
    }
}

/// One writer of `shelf.json` at a time.
static WRITER: Mutex<()> = Mutex::new(());

/// An art run asked before it could know which RomM games are on the card (`App::art_games`): the end of the next read of
/// the library asks again.
pub static ART_WAITED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub fn file(data_dir: &Path) -> PathBuf {
    crate::romm::dir(data_dir).join(FILE)
}

// ---- the shelf's not-downloaded games --------------------------------------------------------------------------------

/// By path only: a merged shelf (Mega Drive with Genesis, `region_pairs`) shows a game under another system id than
/// its folder's.
static REMOTE: Mutex<Option<HashSet<PathBuf>>> = Mutex::new(None);

/// Every system's RomM games the shelf has where their download will go, from a whole read of the library
/// (`library::load_with`): replaces what an earlier read published.
pub fn publish_remote(by_system: HashMap<String, Vec<PathBuf>>) {
    let set = by_system.into_values().flatten().collect();
    *REMOTE.lock().unwrap_or_else(|e| e.into_inner()) = Some(set);
    REMOTE_GEN.fetch_add(1, std::sync::atomic::Ordering::Release);
}

static REMOTE_GEN: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// How many times [`publish_remote`] has published: a reader that counted from it knows when to count again.
pub fn remote_gen() -> u64 {
    REMOTE_GEN.load(std::sync::atomic::Ordering::Acquire)
}

/// A read of the library has published which games are not on the card.
pub fn remote_known() -> bool {
    REMOTE.lock().unwrap_or_else(|e| e.into_inner()).is_some()
}

/// A RomM game on the shelf that is not on the card (whichever shelf shows it).
pub fn is_remote(path: &Path) -> bool {
    REMOTE.lock().unwrap_or_else(|e| e.into_inner()).as_ref().is_some_and(|r| r.contains(path))
}

/// The paired server's games the shelf leaves out while Show games is Downloaded, as systems of their own (a system may
/// have none on the card): Search's "All RomM" finds them, and one starts as its system's games do. Empty with All.
static OFF_SHELF: Mutex<Option<std::sync::Arc<Vec<crate::library::System>>>> = Mutex::new(None);

/// What a whole read of the library left off the shelf (`library::load_with`): replaces what an earlier read published,
/// and keeps the same list (the same `Arc`) when nothing changed, so a reader can tell a new one by its pointer.
pub fn publish_off_shelf(systems: Vec<crate::library::System>) {
    let mut kept = OFF_SHELF.lock().unwrap_or_else(|e| e.into_inner());
    if kept.as_deref() != Some(&systems) {
        *kept = Some(std::sync::Arc::new(systems));
    }
}

/// The RomM games the shelf leaves out (none before the first read of the library, or with Show games All).
pub fn off_shelf() -> std::sync::Arc<Vec<crate::library::System>> {
    OFF_SHELF.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_with(Default::default).clone()
}

/// `games` without the not-downloaded RomM ones (what the art downloads may look up when art is for downloaded games).
pub fn on_card(games: Vec<(String, PathBuf)>) -> Vec<(String, PathBuf)> {
    let r = REMOTE.lock().unwrap_or_else(|e| e.into_inner());
    let Some(r) = r.as_ref() else { return games };
    games.into_iter().filter(|(_, p)| !r.contains(p)).collect()
}

/// The not-downloaded RomM games of `games`.
pub fn remote_of(games: &[(String, PathBuf)]) -> Vec<(String, PathBuf)> {
    games.iter().filter(|(_, p)| is_remote(p)).cloned().collect()
}

// ---- their art -----------------------------------------------------------------------------------------------------

/// The cache folders under the data folder our own art downloads write a game's pictures into.
pub fn art_folders() -> Vec<&'static str> {
    let mut f: Vec<&str> = vec![crate::game_pictures::Kind::Box.folder()];
    f.extend(crate::game_pictures::Kind::ALL.iter().map(|k| k.folder()));
    f.extend(crate::screenscraper::Face::ALL.iter().map(|k| k.folder()));
    f.sort_unstable();
    f.dedup();
    f
}

/// Every path our downloaders keep a picture of `system`'s `rom` at, whether or not it is there.
pub fn art_paths(data_dir: &Path, system: &str, rom: &Path) -> Vec<PathBuf> {
    let mut p = vec![crate::covers::cover_path(data_dir, system, rom)];
    p.extend(crate::game_pictures::Kind::ALL.iter().map(|k| crate::game_pictures::path(data_dir, *k, system, rom)));
    p.extend(crate::screenscraper::Face::ALL.iter().map(|f| crate::screenscraper::path(data_dir, *f, system, rom)));
    p.sort();
    p.dedup();
    p
}

/// A path is ours to delete: `<data>/<art folder>/<one folder>/<name>.png`, no `..`, no link, a plain file.
pub fn owned_art(data_dir: &Path, path: &Path) -> bool {
    // The art folders are where the artwork is kept (`media_place`: the data folder, or the card's folder on Android).
    let root = crate::media_place::dir(data_dir);
    let data_dir = root.as_path();
    let Ok(rest) = path.strip_prefix(data_dir) else { return false };
    let parts: Vec<&str> = rest.components().filter_map(|c| match c {
        std::path::Component::Normal(s) => s.to_str(),
        _ => Some(".."),
    }).collect();
    let [folder, system, name] = parts.as_slice() else { return false };
    // A folder of its own in a cache (the player's covers in `covers/.custom`) is never a console's.
    if !art_folders().contains(folder) || system.starts_with('.') || name.starts_with('.') || !name.ends_with(".png") {
        return false;
    }
    // No link on the way: the cache folder and the console's folder are real folders, the picture a real file.
    let real_dir = |p: &Path| std::fs::symlink_metadata(p).is_ok_and(|m| m.file_type().is_dir());
    real_dir(&data_dir.join(folder)) && real_dir(&data_dir.join(folder).join(system)) && std::fs::symlink_metadata(path).is_ok_and(|m| m.file_type().is_file())
}

/// One picture Delete art may remove: the file, its size and the not-downloaded game it is of.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ArtFile {
    pub path: PathBuf,
    pub len: u64,
    pub rom: PathBuf,
}

/// The art files of `remote` (not-downloaded RomM games) that are on the card and ours to delete, with their sizes: none
/// that a file of `on_card` would use (every file on the card in the systems' folders, shown or hidden; compared in
/// small letters).
pub fn art_files(data_dir: &Path, remote: &[(String, PathBuf)], on_card: &[(String, PathBuf)]) -> Vec<ArtFile> {
    // Compared in small letters: on a card that doesn't tell cases apart, "Tetris.png" is "tetris.png".
    let key = |p: &Path| p.to_string_lossy().to_lowercase();
    let kept: HashSet<String> = on_card.iter().flat_map(|(s, p)| art_paths(data_dir, s, p)).map(|p| key(&p)).collect();
    // Each cache folder is listed once (a big list has ten paths per game, most not there): only the files that are
    // there are looked at.
    let mut listed: HashMap<PathBuf, HashSet<std::ffi::OsString>> = HashMap::new();
    let mut there = |p: &Path| {
        let (Some(dir), Some(name)) = (p.parent(), p.file_name()) else { return false };
        listed
            .entry(dir.to_path_buf())
            .or_insert_with(|| std::fs::read_dir(dir).map(|r| r.filter_map(|e| e.ok()).map(|e| e.file_name()).collect()).unwrap_or_default())
            .contains(name)
    };
    let mut seen = HashSet::new();
    remote
        .iter()
        .flat_map(|(s, rom)| art_paths(data_dir, s, rom).into_iter().map(move |p| (p, rom)))
        .filter(|(p, _)| !kept.contains(&key(p)) && seen.insert(key(p)))
        .filter(|(p, _)| there(p) && owned_art(data_dir, p))
        .filter_map(|(path, rom)| {
            let len = std::fs::symlink_metadata(&path).ok()?.len();
            Some(ArtFile { path, len, rom: rom.clone() })
        })
        .collect()
}

/// Deletes `files` (from [`art_files`]): each checked again to be ours, and its game to be still not on the card (in any
/// case of letters: a download or a copy since the count keeps its pictures). The bytes freed.
pub fn delete_art(data_dir: &Path, files: &[ArtFile]) -> u64 {
    // A folder's names in small letters; None when it is there but can't be read (nothing of it is taken for gone). A
    // folder that isn't there (a game in a folder of its own, not downloaded) has no names.
    let mut listed: HashMap<PathBuf, Option<HashSet<String>>> = HashMap::new();
    let mut on_card = |rom: &Path| {
        let (Some(dir), Some(name)) = (rom.parent(), rom.file_name()) else { return true };
        let names = listed.entry(dir.to_path_buf()).or_insert_with(|| match std::fs::read_dir(dir) {
            Ok(r) => Some(r.filter_map(|e| e.ok()).map(|e| e.file_name().to_string_lossy().to_lowercase()).collect()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Some(HashSet::new()),
            Err(_) => None,
        });
        // The game itself, looked at now (a download writes RomM's own name), then the folder's names as read once.
        rom.exists() || names.as_ref().is_none_or(|n| n.contains(&name.to_string_lossy().to_lowercase()))
    };
    files.iter().filter(|f| owned_art(data_dir, &f.path) && !on_card(&f.rom) && std::fs::remove_file(&f.path).is_ok()).map(|f| f.len).sum()
}

/// Every file in the systems' folders `dirs` (system id, folder), in every folder below, hidden ones too (a link to a
/// folder is not followed, it counts as a file): what is on the card, shown or hidden, for [`art_files`]. A thread's work.
pub fn files_on_card(dirs: &[(String, PathBuf)]) -> Vec<(String, PathBuf)> {
    fn walk(system: &str, dir: &Path, out: &mut Vec<(String, PathBuf)>) {
        let Ok(entries) = std::fs::read_dir(dir) else { return };
        for e in entries.filter_map(|e| e.ok()) {
            let path = e.path();
            match e.file_type() {
                Ok(t) if t.is_dir() => walk(system, &path, out),
                _ => out.push((system.to_string(), path)),
            }
        }
    }
    let mut out = Vec::new();
    for (system, dir) in dirs {
        walk(system, dir, &mut out);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::TestDir;

    #[test]
    fn an_existing_pairing_keeps_all_and_a_new_one_decides_by_the_size_of_its_list() {
        let dir = TestDir::new("romm-shelf-prefs");
        assert_eq!(Prefs::load(&dir), Prefs::default(), "no file: All and All");
        assert!(!Prefs::load(&dir).art_downloaded_only() && !Prefs::load(&dir).games_downloaded_only());
        let mut p = Prefs::default().for_new_pairing();
        assert!(!p.art_downloaded_only(), "undecided reads as All until the list is read");
        assert!(p.decide(12_345));
        assert_eq!((p.art, p.art_by_size), (Art::Downloaded, true));
        assert!(!p.decide(10), "decided once");
        let mut small = Prefs::default().for_new_pairing();
        small.decide(BIG);
        assert_eq!((small.art, small.art_by_size), (Art::All, false), "2,000 games or fewer: All");
        let mut kept = Prefs { art: Art::All, ..Default::default() };
        assert!(!kept.decide(50_000), "an existing choice is never decided again");
        p.games = Games::Downloaded;
        p.save(&dir).unwrap();
        assert_eq!(Prefs::load(&dir), p);
        std::fs::write(file(&dir), "{broken").unwrap();
        assert_eq!(Prefs::load(&dir), Prefs::default());
    }

    /// Box art from RomM first is off for every existing and new pairing, and the file says nothing of it until it is on:
    /// a file of an older version reads the same, and switching it off writes the file as it was.
    #[test]
    fn box_art_from_romm_first_is_off_and_unwritten_until_switched_on() {
        let dir = TestDir::new("romm-shelf-first");
        assert!(!Prefs::load(&dir).romm_first, "no file: off");
        assert!(!Prefs::default().for_new_pairing().romm_first, "a new pairing: off");
        std::fs::create_dir_all(crate::romm::dir(&dir)).unwrap();
        std::fs::write(file(&dir), r#"{"games":"downloaded","art":"all","art_by_size":false}"#).unwrap();
        assert_eq!(Prefs::load(&dir), Prefs { games: Games::Downloaded, ..Prefs::default() }, "an older file reads as before");
        let on = Prefs::update(&dir, |p| p.romm_first = true).unwrap();
        assert!(on.romm_first && Prefs::load(&dir).romm_first && on.games == Games::Downloaded);
        assert!(std::fs::read_to_string(file(&dir)).unwrap().contains("\"romm_first\": true"));
        assert!(Prefs::load(&dir).for_new_pairing().romm_first, "pairing again keeps the choice");
        Prefs::update(&dir, |p| p.romm_first = false).unwrap();
        assert!(!std::fs::read_to_string(file(&dir)).unwrap().contains("romm_first"), "off is not written");
        assert!(!Prefs::load(&dir).romm_first);
    }

    #[test]
    fn a_read_of_the_library_publishes_its_not_downloaded_games() {
        // System ids no other test's shelf uses: the note is shared by the whole test run, and published whole.
        let (sys, other) = ("note-test-gba", "note-test-snes");
        let a = PathBuf::from("/roms/gba/Remote.gba");
        publish_remote(HashMap::from([(sys.to_string(), vec![a.clone()])]));
        assert!(remote_known());
        let games = vec![(sys.to_string(), a.clone()), (sys.to_string(), PathBuf::from("/roms/gba/Local.gba")), (other.to_string(), a.clone())];
        assert!(is_remote(&a), "whichever shelf shows it (a merged Mega Drive shelf shows a Genesis folder's game)");
        assert_eq!(on_card(games.clone()).len(), 1);
        assert_eq!(remote_of(&games).len(), 2);
        publish_remote(HashMap::from([(other.to_string(), vec![PathBuf::from("/roms/snes/Other.sfc")])]));
        assert!(!is_remote(&a), "the next read replaces it, also for a system that has no RomM games any more");
        assert_eq!(on_card(games).len(), 3);
    }

    /// What a player must never lose: deleting the art of games not on the card touches only files in our art caches that
    /// belong to such a game, never a picture a file on the card would use (same name in any case, hidden games too), a
    /// custom cover, a game file, a `.missing` list, a link (as the picture or on the way), or anything outside the data
    /// folder, even if a path is handed in by hand; and a game that lands on the card before the delete keeps its pictures.
    #[test]
    fn deleting_art_touches_nothing_outside_our_caches_or_of_games_on_the_card() {
        let root = TestDir::new("romm-shelf-art");
        let data = root.join("data");
        let roms = root.join("roms");
        let write = |p: &Path, n: usize| {
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, vec![7u8; n]).unwrap();
        };
        let g = |p: &str| (String::from("gba"), roms.join(p));
        let remote = g("gba/Far Away.gba");
        let twin_remote = g("gba/Twin.gba");
        let case_remote = g("gba/Élan.gba");
        let later = g("gba/Later.gba");
        let local = g("gba/Here.gba");
        // On the card: a hidden game in a subfolder with the same name as a RomM one, and one in other letters.
        for f in ["gba/Here.gba", "gba/.translations/deep/er/still/Twin.gba", "gba/élan.GBA"] {
            write(&roms.join(f), 10);
        }
        for (s, p) in [&remote, &twin_remote, &local, &case_remote, &later] {
            for a in art_paths(&data, s, p) {
                write(&a, 100);
            }
        }
        let custom = crate::covers::custom::path(&data, &remote.0, &remote.1);
        write(&custom, 5);
        let missing = data.join("covers/gba/.missing");
        write(&missing, 5);
        let outside = root.join("elsewhere/Far Away.png");
        write(&outside, 5);
        #[cfg(unix)]
        std::os::unix::fs::symlink(&outside, data.join("snaps/gba/Link.png")).unwrap();

        let card = files_on_card(&[("gba".to_string(), roms.join("gba"))]);
        assert_eq!(card.len(), 3, "shown and hidden files, hidden folders, any depth");
        let files = art_files(&data, &[remote.clone(), twin_remote.clone(), case_remote.clone(), later.clone()], &card);
        let n = art_paths(&data, &remote.0, &remote.1).len();
        assert_eq!(files.len(), 2 * n, "Far Away's and Later's pictures; Twin's and Élan's are files on the card's too");
        // Later lands on the card between the count and the delete: its pictures stay.
        write(&later.1, 10);
        assert_eq!(delete_art(&data, &files), 100 * n as u64);
        assert!(art_paths(&data, &remote.0, &remote.1).iter().all(|a| !a.exists()));
        for (s, p) in [&local, &twin_remote, &case_remote, &later] {
            assert!(art_paths(&data, s, p).iter().all(|a| a.exists()), "{p:?} keeps its pictures");
        }
        assert!(local.1.exists() && custom.exists() && missing.exists() && outside.exists());
        // Paths handed in by hand are checked again.
        let by_hand: Vec<ArtFile> = [outside.clone(), missing.clone(), local.1.clone(), custom.clone(), data.join("snaps/gba/Link.png"), data.join("covers/gba/../../x.png"), root.join("data2/covers/gba/A.png")]
            .into_iter()
            .map(|path| ArtFile { path, len: 1, rom: roms.join("gba/Nowhere.gba") })
            .collect();
        assert_eq!(delete_art(&data, &by_hand), 0);
        assert!(outside.exists() && missing.exists() && local.1.exists() && custom.exists());
        assert!(data.join("snaps/gba/Link.png").symlink_metadata().is_ok(), "a link is not followed or removed");
        // A console's cache folder that is a link to somewhere else: nothing in it is ours.
        #[cfg(unix)]
        {
            let away = root.join("away/gba");
            write(&away.join("Gone.png"), 5);
            std::os::unix::fs::symlink(&away, data.join("titles/gba-link")).unwrap();
            let linked = data.join("titles/gba-link/Gone.png");
            assert!(!owned_art(&data, &linked));
            assert_eq!(delete_art(&data, &[ArtFile { path: linked, len: 5, rom: roms.join("gba/Gone.gba") }]), 0);
            assert!(away.join("Gone.png").exists());
        }
    }
}
