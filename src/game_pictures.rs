//! In-game screenshots and title screens from the libretro thumbnail collection, next to the box art
//! (`covers.rs`): the same site, the same free access, the same name matching (the checksum's name, then
//! `covers::best_match` on the file name: `covers::pick`), the same rules for when it may run (`auto_covers.rs`).
//!
//! Where they live: parallel to `<data>/covers/<system>/<rom stem>.png`, one folder per kind,
//!
//! * `<data>/snaps/<system>/<rom stem>.png`: the game running (the collection's `Named_Snaps`),
//! * `<data>/titles/<system>/<rom stem>.png`: its title screen (`Named_Titles`),
//!
//! each with a `.missing` list of the games the collection has no picture for (looked up once, not again). A PNG
//! you put there under the right name is used like a downloaded one. A picture is only kept when its header says
//! it is a PNG of a size pocket-ui is willing to decode (`image::size_ok`), so an absurd file never
//! reaches the shelf; the download is cut off at [`MAX_BYTES`].
//!
//! `run_until` is the whole job (box art first, then the pictures), for the automatic download and for
//! Settings > Games > Box art & downloads > Cover art alike.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use crate::covers;

/// The largest picture file that is downloaded (the collection's biggest are a few hundred KB).
pub const MAX_BYTES: u64 = 3_000_000;

/// Which picture of a game.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub enum Kind {
    /// The box art (`covers`); not one of the pictures in `ALL`.
    Box,
    /// The game running.
    Snap,
    /// The title screen.
    Title,
}

impl Kind {
    pub const ALL: [Kind; 2] = [Kind::Snap, Kind::Title];

    /// The folder in the data directory.
    pub fn folder(self) -> &'static str {
        match self {
            Kind::Box => "covers",
            Kind::Snap => "snaps",
            Kind::Title => "titles",
        }
    }

    /// The directory of the collection.
    pub fn remote(self) -> &'static str {
        match self {
            Kind::Box => "Named_Boxarts",
            Kind::Snap => "Named_Snaps",
            Kind::Title => "Named_Titles",
        }
    }
}

/// Where the picture of a game is kept, whether or not it is there yet. The same stem rule as the box art
/// (`covers::cover_path`).
pub fn path(data_dir: &Path, kind: Kind, system: &str, rom: &Path) -> PathBuf {
    let system = crate::region_pairs::own_system(system, rom);
    let stem = rom.file_stem().and_then(|s| s.to_str()).unwrap_or("unknown");
    crate::media_place::dir(data_dir).join(kind.folder()).join(system).join(format!("{stem}.png"))
}

fn missing_file(data_dir: &Path, kind: Kind, system: &str) -> PathBuf {
    crate::media_place::dir(data_dir).join(kind.folder()).join(system).join(".missing")
}

/// The games a `.missing` list of this kind names, by ROM stem.
pub fn listed_missing(data_dir: &Path, kind: Kind, system: &str) -> HashSet<String> {
    crate::background_io::read_to_string(missing_file(data_dir, kind, system)).unwrap_or_default().lines().map(str::to_string).collect()
}

fn is_png(file: &Path) -> bool {
    use std::io::Read;
    let mut head = [0u8; 8];
    std::fs::File::open(file).and_then(|mut f| f.read_exact(&mut head)).is_ok() && head == *b"\x89PNG\r\n\x1a\n"
}

/// A downloaded file is kept only when it is a PNG whose size may be decoded.
pub fn acceptable(file: &Path) -> bool {
    crate::image::png_size(file).is_some()
}

/// The games (system id, ROM path) that still lack a picture of some kind the collection may have: a known
/// system, no file, not in that system's `.missing` list, and not looked up already (`tried`, this session).
pub fn missing(data_dir: &Path, games: &[(String, PathBuf)], tried: &HashSet<PathBuf>) -> Vec<(String, PathBuf)> {
    missing_with_policy(data_dir, games, tried, false)
}

fn missing_with_policy(data_dir: &Path, games: &[(String, PathBuf)], tried: &HashSet<PathBuf>, retry_missing: bool) -> Vec<(String, PathBuf)> {
    let mut card = Lacking { retry_missing, ..Default::default() };
    games
        .iter()
        .filter(|(sys, rom)| covers::playlist(sys).is_some() && !tried.contains(rom) && card.lacks(data_dir, sys, rom) && !crate::fsutil::is_empty_file(rom))
        .cloned()
        .collect()
}

/// Looks on the card, one game after the other, for a picture of some kind the collection may still have. Each system's
/// `.missing` lists are read once.
#[derive(Default)]
pub struct Lacking<'a> {
    listed: HashMap<(Kind, &'a str), HashSet<String>>,
    /// Games on a `.missing` list count too (`run_manual`).
    retry_missing: bool,
}

impl<'a> Lacking<'a> {
    /// A picture is neither there nor on its `.missing` list. File system calls: threads only for a whole library.
    pub fn lacks(&mut self, data_dir: &Path, system: &'a str, rom: &Path) -> bool {
        let stem = rom.file_stem().and_then(|s| s.to_str()).unwrap_or_default();
        Kind::ALL.iter().any(|&kind| {
            !crate::background_io::exists(path(data_dir, kind, system, rom))
                && (self.retry_missing || !self.listed.entry((kind, system)).or_insert_with(|| listed_missing(data_dir, kind, system)).contains(stem))
        })
    }
}

/// What asking the collection for one picture came to.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Fetched {
    Got,
    /// The file came but is not one pocket-ui will decode: it counts as not there.
    Unusable,
    /// No answer (offline, a timeout): not the collection's "no", so ask again next time.
    Failed,
}

/// The collection, as far as the job needs it (replaced in the tests).
pub trait Remote {
    /// The names listed for a playlist's directory; empty when it could not be read.
    fn index(&self, playlist: &str, kind: Kind) -> Vec<String>;
    fn download(&self, playlist: &str, kind: Kind, name: &str, dest: &Path) -> Fetched;
    /// A listed picture answers (`scratch` holds it meanwhile).
    fn available(&self, playlist: &str, kind: Kind, name: &str, scratch: &Path) -> bool;
}

pub(crate) enum Lookup {
    Got,
    Unusable,
    Failed,
    Missing,
}

/// A listing and whether a file from it has answered in this run. A stale listing surviving a
/// server outage cannot rule out an unlisted game on its own.
pub(crate) struct Catalog {
    playlist: String,
    kind: Kind,
    names: covers::Index,
    available: Option<bool>,
}

impl Catalog {
    pub(crate) fn for_playlist<'a>(
        current: &'a mut Option<Self>, remote: &dyn Remote, playlist: &str, kind: Kind,
    ) -> &'a mut Self {
        if current.as_ref().is_none_or(|c| c.playlist != playlist) {
            *current = Some(Self { playlist: playlist.into(), kind, names: covers::Index::new(remote.index(playlist, kind)), available: None });
        }
        current.as_mut().unwrap()
    }

    /// `arcade`: the game is an arcade set, its title matched strictly (`covers::pick_arcade`).
    pub(crate) fn lookup(&mut self, remote: &dyn Remote, stem: &str, identified: Option<&str>, arcade: bool, dest: &Path) -> Lookup {
        let picked = if arcade { covers::pick_arcade(stem, identified, &self.names) } else { covers::pick(stem, identified, &self.names) };
        if let Some(name) = picked {
            return match remote.download(&self.playlist, self.kind, name, dest) {
                Fetched::Got => {
                    self.available = Some(true);
                    Lookup::Got
                }
                Fetched::Unusable => Lookup::Unusable,
                Fetched::Failed => {
                    self.available = Some(false);
                    Lookup::Failed
                }
            };
        }
        let available = self.available.get_or_insert_with(|| {
            self.names.names().first().is_some_and(|name| remote.available(&self.playlist, self.kind, name, &dest.with_extension("probe")))
        });
        if *available { Lookup::Missing } else { Lookup::Failed }
    }
}

/// The Libretro thumbnail collection and its GitHub mirror.
pub struct Libretro;

impl Remote for Libretro {
    fn index(&self, playlist: &str, kind: Kind) -> Vec<String> {
        covers::fetch_index_in(playlist, kind.remote())
    }

    fn available(&self, playlist: &str, kind: Kind, name: &str, scratch: &Path) -> bool {
        covers::picture_available(playlist, kind.remote(), name, &["--max-filesize", &MAX_BYTES.to_string()], scratch)
    }

    fn download(&self, playlist: &str, kind: Kind, name: &str, dest: &Path) -> Fetched {
        let unusable = std::cell::Cell::new(false);
        let accept = |f: &Path| {
            let ok = acceptable(f);
            // Only a real PNG the app won't decode (absurdly large) is the collection's doing; anything else (a login
            // page with status 200, half a file) is the network's and is asked for again.
            unusable.set(!ok && is_png(f));
            ok
        };
        let max = MAX_BYTES.to_string();
        if covers::download_from(playlist, kind.remote(), name, dest, &["--max-filesize", &max], &accept) {
            Fetched::Got
        } else if unusable.get() {
            Fetched::Unusable
        } else {
            Fetched::Failed
        }
    }
}

/// What `scrape_until` got through.
pub struct Scraped {
    pub found: usize,
    /// The games it looked at (found or not); the rest were left for later.
    pub looked_up: Vec<PathBuf>,
    /// It gave up: `covers::GIVE_UP_AFTER` requests in a row got no answer.
    pub unreachable: bool,
}

/// Asked after a look-up that brought no picture: whether `stop` says so now. A card that was just taken out is noticed
/// at once: the download failed because of it, and the last look at the card may be from before.
pub(crate) fn stopped_without(data_dir: &Path, stop: &dyn Fn() -> bool) -> bool {
    crate::media_place::recheck(data_dir);
    stop()
}

fn note_missing(data_dir: &Path, kind: Kind, system: &str, stem: &str) {
    let file = missing_file(data_dir, kind, system);
    let now = crate::background_io::read_to_string(&file).unwrap_or_default();
    if crate::background_io::cancelled() { return; }
    if !now.lines().any(|l| l == stem) {
        let _ = crate::fsutil::write_atomic(&file, format!("{now}{stem}\n").as_bytes());
    }
}

/// Downloads the missing pictures of `games` (system id, ROM path). `stop` is asked before every file (a game was
/// started): the job ends after the file it is on. `progress(done, total, found)` runs after each game.
pub fn scrape_until(
    remote: &dyn Remote,
    data_dir: &Path,
    games: &[(String, PathBuf)],
    progress: impl Fn(usize, usize, usize),
    stop: impl Fn() -> bool,
) -> Scraped {
    scrape_with_policy(remote, data_dir, games, false, progress, stop)
}

fn scrape_with_policy(
    remote: &dyn Remote,
    data_dir: &Path,
    games: &[(String, PathBuf)],
    retry_missing: bool,
    progress: impl Fn(usize, usize, usize),
    stop: impl Fn() -> bool,
) -> Scraped {
    let total = games.len();
    let (mut done, mut found, mut failures) = (0, 0, 0);
    let mut unreachable = false;
    let mut looked_up = Vec::new();
    // The listing of the playlist being worked through, per kind: games come system by system.
    let mut indexes: [Option<Catalog>; Kind::ALL.len()] = [None, None];
    // The proper names the games' checksums gave (`rom_id`).
    let names = crate::rom_id::known_for_pictures(data_dir, games);
    'games: for (sys, rom) in games {
        let Some(list) = covers::playlist(sys) else { continue };
        let stem = rom.file_stem().and_then(|s| s.to_str()).unwrap_or_default();
        for (kind, index) in Kind::ALL.into_iter().zip(&mut indexes) {
            if stop() { break 'games; }
            let dest = path(data_dir, kind, sys, rom);
            if crate::background_io::exists(&dest) || (!retry_missing && listed_missing(data_dir, kind, sys).contains(stem)) {
                continue;
            }
            if stop() {
                break 'games;
            }
            let catalog = Catalog::for_playlist(index, remote, list, kind);
            let answer = catalog.lookup(remote, stem, names.get(rom).map(String::as_str), crate::arcade_names::is_arcade(sys), &dest);
            if !matches!(answer, Lookup::Got) && stopped_without(data_dir, &stop) {
                break 'games;
            }
            match answer {
                Lookup::Got => {
                    found += 1;
                    failures = 0;
                }
                Lookup::Unusable | Lookup::Missing => note_missing(data_dir, kind, sys, stem),
                Lookup::Failed => failures += 1,
            }
            if failures >= covers::GIVE_UP_AFTER {
                unreachable = true;
                break 'games;
            }
        }
        looked_up.push(rom.clone());
        done += 1;
        progress(done, total, found);
    }
    Scraped { found, looked_up, unreachable }
}

/// What `run_until` got through.
pub struct Outcome {
    /// New files, box art and pictures.
    pub found: usize,
    /// The games whose box art was looked up, and those whose pictures were; the rest were left for later.
    pub covers_looked_up: Vec<PathBuf>,
    pub pictures_looked_up: Vec<PathBuf>,
    /// How many games each part had to do (the progress counts both).
    pub covers_total: usize,
    pub pictures_total: usize,
    /// The server didn't answer; the run gave up and the rest waits for the next start.
    pub unreachable: bool,
    /// The artwork's card went out, or a move of the artwork began (`media_place`), and ended the run; `unreachable` too.
    pub card_out: bool,
}

impl Outcome {
    /// A game cut it short (not the server: that run is not taken up again until the next start).
    pub fn stopped(&self) -> bool {
        !self.unreachable && (self.covers_looked_up.len() < self.covers_total || self.pictures_looked_up.len() < self.pictures_total)
    }
}

/// The whole download: box art for `games` first (with Box art from RomM first on, RomM's covers before the collection,
/// `romm::covers_first`; then `covers::scrape_until`), then, when `pictures` is given, those games' screenshots and title
/// screens. `progress(done, total, found)` counts the games of both parts. It ends when `stop` says so or the pictures
/// can't be kept any more (`Outcome::card_out`).
pub fn run_until(
    remote: &dyn Remote,
    data_dir: &Path,
    covers_for: &[(String, PathBuf)],
    pictures: Option<&[(String, PathBuf)]>,
    progress: impl Fn(usize, usize, usize),
    stop: impl Fn() -> bool,
) -> Outcome {
    run_with_policy(remote, data_dir, covers_for, pictures, false, progress, stop)
}

/// An explicit download checks old negative entries again, leaving existing picture files alone.
pub fn run_manual(
    remote: &dyn Remote,
    data_dir: &Path,
    games: &[(String, PathBuf)],
    pictures: bool,
    progress: impl Fn(usize, usize, usize),
    stop: impl Fn() -> bool,
) -> Outcome {
    let wanted = pictures.then(|| missing_with_policy(data_dir, games, &HashSet::new(), true));
    run_with_policy(remote, data_dir, games, wanted.as_deref(), true, progress, stop)
}

/// `romm::covers_first` where there is RomM (the shelf's builds). Android's player is built without it and downloads no box
/// art of its own.
#[cfg(any(target_os = "linux", target_os = "emscripten", all(target_os = "android", feature = "handheld")))]
fn romm_first(data_dir: &Path, games: &[(String, PathBuf)], stop: &dyn Fn() -> bool) -> usize {
    crate::romm::covers_first(data_dir, games, stop)
}

#[cfg(not(any(target_os = "linux", target_os = "emscripten", all(target_os = "android", feature = "handheld"))))]
fn romm_first(_: &Path, _: &[(String, PathBuf)], _: &dyn Fn() -> bool) -> usize {
    0
}

fn run_with_policy(
    remote: &dyn Remote,
    data_dir: &Path,
    covers_for: &[(String, PathBuf)],
    pictures: Option<&[(String, PathBuf)]>,
    retry_missing: bool,
    progress: impl Fn(usize, usize, usize),
    stop: impl Fn() -> bool,
) -> Outcome {
    // The artwork's card is out or a move is on its way (`media_place`): nothing is asked, as with no answer.
    if !crate::media_place::writable(data_dir) {
        return Outcome { found: 0, covers_looked_up: Vec::new(), pictures_looked_up: Vec::new(), covers_total: covers_for.len(), pictures_total: pictures.map_or(0, <[_]>::len), unreachable: true, card_out: true };
    }
    // Out for a moment is out for this run: what it looked for meanwhile has to be looked for again.
    let card_out = std::cell::Cell::new(false);
    let stop = || {
        card_out.set(card_out.get() || !crate::media_place::writable(data_dir));
        card_out.get() || stop()
    };
    // Settings → Games → RomM → Box art from RomM first: the paired RomM's covers come before the collection is asked,
    // and only what RomM couldn't give is looked up below (`romm::covers_first`; off, nothing is asked).
    let from_romm = romm_first(data_dir, covers_for, &stop);
    let covers_total = covers::todo(data_dir, covers_for).len();
    let pictures = pictures.unwrap_or_default();
    let pictures_total = pictures.len();
    let total = covers_total + pictures_total;
    let first = covers::scrape_from(remote, data_dir, covers_for, retry_missing, |done, _, found| progress(done, total, found), &stop);
    let mut out = Outcome { found: from_romm + first.found, covers_looked_up: first.looked_up, pictures_looked_up: Vec::new(), covers_total, pictures_total, unreachable: first.unreachable || card_out.get(), card_out: card_out.get() };
    if out.unreachable || out.covers_looked_up.len() < covers_total {
        return out;
    }
    let second = scrape_with_policy(remote, data_dir, pictures, retry_missing, |done, _, found| progress(covers_total + done, total, from_romm + first.found + found), &stop);
    out.found += second.found;
    out.pictures_looked_up = second.looked_up;
    out.unreachable = second.unreachable || card_out.get();
    out.card_out = card_out.get();
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::TestDir;
    use std::cell::RefCell;

    fn dir(name: &str) -> crate::testutil::TestDir {
        TestDir::new(&format!("pictures-{name}"))
    }

    fn game(sys: &str, stem: &str) -> (String, PathBuf) {
        (sys.to_string(), PathBuf::from(format!("/storage/roms/{sys}/{stem}.rom")))
    }

    /// A PNG header of `w` x `h` (what `png_size` reads), and nothing after it.
    fn png_header(w: u32, h: u32) -> Vec<u8> {
        let mut b = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR".to_vec();
        b.extend(w.to_be_bytes());
        b.extend(h.to_be_bytes());
        b
    }

    /// A made-up collection: these names exist, in both directories; each download is `size` big.
    struct Fake {
        names: Vec<String>,
        size: (u32, u32),
        online: bool,
        asked: RefCell<Vec<String>>,
    }

    impl Fake {
        fn new(names: &[&str]) -> Fake {
            Fake { names: names.iter().map(|s| s.to_string()).collect(), size: (256, 224), online: true, asked: RefCell::default() }
        }
    }

    impl Remote for Fake {
        fn index(&self, playlist: &str, kind: Kind) -> Vec<String> {
            self.asked.borrow_mut().push(format!("index {playlist} {}", kind.remote()));
            if self.online {
                self.names.clone()
            } else {
                Vec::new()
            }
        }

        fn available(&self, _playlist: &str, _kind: Kind, _name: &str, _scratch: &Path) -> bool {
            self.online
        }

        fn download(&self, _playlist: &str, kind: Kind, name: &str, dest: &Path) -> Fetched {
            self.asked.borrow_mut().push(format!("{} {name}", kind.remote()));
            if !self.online {
                return Fetched::Failed;
            }
            let tmp = dest.with_extension("part");
            std::fs::create_dir_all(dest.parent().unwrap()).unwrap();
            std::fs::write(&tmp, png_header(self.size.0, self.size.1)).unwrap();
            if !acceptable(&tmp) {
                let _ = std::fs::remove_file(&tmp);
                return Fetched::Unusable;
            }
            std::fs::rename(&tmp, dest).unwrap();
            Fetched::Got
        }
    }

    #[test]
    fn pictures_are_kept_next_to_the_covers_by_the_same_stem() {
        let d = Path::new("/data");
        let rom = Path::new("/storage/roms/gba/Advance Wars (USA).gba");
        assert_eq!(covers::cover_path(d, "gba", rom), Path::new("/data/covers/gba/Advance Wars (USA).png"));
        assert_eq!(path(d, Kind::Snap, "gba", rom), Path::new("/data/snaps/gba/Advance Wars (USA).png"));
        assert_eq!(path(d, Kind::Title, "gba", rom), Path::new("/data/titles/gba/Advance Wars (USA).png"));
        assert_eq!(Kind::Snap.remote(), "Named_Snaps");
        assert_eq!(Kind::Title.remote(), "Named_Titles");
    }

    /// A real Brick right after the first start, 2026-11-06: the first start's picture run had no game to stop for,
    /// so it went on fetching and writing while a game started (4 audio underruns at the game's start). A game that
    /// starts (`covers::set_game_on`) ends the run after the picture in flight, also the first start's.
    #[test]
    fn a_game_that_starts_stops_the_picture_run_after_the_picture_in_flight() {
        let _lock = covers::READER_TEST.lock().unwrap_or_else(|e| e.into_inner());
        let d = dir("game-on");
        let games = vec![game("gba", "Advance Wars (USA)"), game("gba", "Wario Land 4 (USA, Europe)"), game("gba", "Tekken Advance (USA)")];
        let fake = Fake::new(&["Advance Wars (USA)", "Wario Land 4 (USA, Europe)", "Tekken Advance (USA)"]);
        covers::set_game_on(false);
        let done = scrape_until(&fake, &d, &games, |done, _, _| covers::set_game_on(done == 1), covers::game_on);
        covers::set_game_on(false);
        assert_eq!(done.found, 2, "the first game's snap and title, then nothing: {:?}", fake.asked.borrow());
        assert!(!path(&d, Kind::Snap, "gba", &games[1].1).exists() && !path(&d, Kind::Snap, "gba", &games[2].1).exists());
    }

    #[test]
    fn they_are_matched_by_the_names_the_box_art_is() {
        let d = dir("match");
        // A scene-numbered file name and a short region still find the No-Intro entry, as for the box art.
        let games = vec![game("gba", "0902 - MegaMan & Bass (U)(Venom)")];
        let fake = Fake::new(&["Mega Man & Bass (Japan)", "Mega Man & Bass (USA)"]);
        let done = scrape_until(&fake, &d, &games, |_, _, _| {}, || false);
        assert_eq!(done.found, 2, "a snap and a title");
        assert!(fake.asked.borrow().contains(&"Named_Snaps Mega Man & Bass (USA)".to_string()));
        assert!(path(&d, Kind::Snap, "gba", &games[0].1).is_file() && path(&d, Kind::Title, "gba", &games[0].1).is_file());
    }

    #[test]
    fn a_game_recognised_by_its_checksum_is_asked_for_under_that_name() {
        let d = dir("checksum");
        let rom = d.join("roms/gba/mmb.gba");
        std::fs::create_dir_all(rom.parent().unwrap()).unwrap();
        std::fs::write(&rom, b"mmbs").unwrap();
        let games = vec![("gba".to_string(), rom.clone())];
        let dat = "game (\n\tname \"Mega Man & Bass (USA)\"\n\trom ( name \"x.gba\" size 4 crc 36C08112 )\n)\n";
        crate::rom_id::run_until(&d, &games, &|_| Some(dat.to_string()), true, || false);
        let fake = Fake::new(&["Mega Man & Bass (USA)", "Mega Man Zero (USA)"]);
        let done = scrape_until(&fake, &d, &games, |_, _, _| {}, || false);
        assert_eq!(done.found, 2);
        assert!(fake.asked.borrow().contains(&"Named_Titles Mega Man & Bass (USA)".to_string()), "{:?}", fake.asked.borrow());
        // Kept under the file's own stem, like every picture.
        assert!(path(&d, Kind::Snap, "gba", &rom).ends_with("snaps/gba/mmb.png"));
    }

    #[test]
    fn a_login_page_instead_of_a_picture_counts_as_no_answer_not_as_missing() {
        let d = dir("portal");
        let page = d.join("page.part");
        std::fs::write(&page, "<html>Sign in to the Wi-Fi</html>").unwrap();
        assert!(!acceptable(&page) && !is_png(&page), "not a PNG: the network's doing, asked for again (Fetched::Failed)");
        let big = d.join("big.part");
        std::fs::write(&big, png_header(100, 50_000_000)).unwrap();
        assert!(!acceptable(&big) && is_png(&big), "a real PNG nobody will decode: the collection's, remembered");
        // And a run that got no usable answer leaves the lists empty.
        let games = vec![game("gba", "Advance Wars (USA)")];
        let mut fake = Fake::new(&["Advance Wars (USA)"]);
        fake.online = false;
        scrape_until(&fake, &d, &games, |_, _, _| {}, || false);
        assert_eq!(missing(&d, &games, &HashSet::new()), games);
    }

    #[test]
    fn a_game_the_collection_does_not_have_is_remembered_and_not_asked_for_again() {
        let d = dir("not-found");
        let games = vec![game("snes", "Homebrew Thing"), game("snes", "Tetris Attack (USA)")];
        let fake = Fake::new(&["Tetris Attack (USA)"]);
        let done = scrape_until(&fake, &d, &games, |_, _, _| {}, || false);
        assert_eq!(done.found, 2);
        assert_eq!(done.looked_up.len(), 2, "looked at both");
        for kind in Kind::ALL {
            assert_eq!(std::fs::read_to_string(d.join(kind.folder()).join("snes/.missing")).unwrap(), "Homebrew Thing\n");
        }
        // Next time: only what is new. The remembered one and the one on the card are left alone.
        assert!(missing(&d, &games, &HashSet::new()).is_empty());
        let more = vec![game("snes", "Homebrew Thing"), game("snes", "Brand New (USA)")];
        assert_eq!(missing(&d, &more, &HashSet::new()), vec![game("snes", "Brand New (USA)")]);
        let again = Fake::new(&[]);
        scrape_until(&again, &d, &games, |_, _, _| {}, || false);
        assert!(again.asked.borrow().is_empty(), "no request for a game that is remembered or has its pictures");
    }

    #[test]
    fn manual_download_retries_old_missing_entries_for_disc_games() {
        for (system, extension) in [
            ("psp", "chd"), ("psp", "cso"), ("dreamcast", "gdi"), ("saturn", "cue"),
            ("psx", "pbp"), ("ps2", "iso"), ("segacd", "m3u"), ("gamecube", "rvz"), ("xbox", "xiso.iso"),
        ] {
            let d = dir("manual");
            let stem = "Known Game (Europe) (En,Fr,De,Es,It)";
            let game = (system.to_string(), d.join(format!("{stem}.{extension}")));
            std::fs::write(&game.1, b"disc").unwrap();
            let games = [game];
            let fake = Fake::new(&[stem]);
            let marker_stem = games[0].1.file_stem().unwrap().to_str().unwrap();
            for kind in [Kind::Box, Kind::Snap, Kind::Title] {
                note_missing(&d, kind, system, marker_stem);
            }
            let candidates = crate::auto_covers::AutoCovers::default().candidates(games.to_vec(), true);
            assert_eq!(crate::auto_covers::missing_until(&d, &candidates, &|_, _| false, &|| false), Some(Default::default()));
            assert!(missing(&d, &games, &HashSet::new()).is_empty());
            assert_eq!(run_manual(&fake, &d, &games, true, |_, _, _| {}, || false).found, 3, "{system} .{extension}");
            for kind in [Kind::Box, Kind::Snap, Kind::Title] {
                assert!(path(&d, kind, system, &games[0].1).is_file());
            }
            assert_eq!(run_manual(&fake, &d, &games, true, |_, _, _| {}, || false).found, 0);
        }
    }

    #[test]
    fn a_listing_that_did_not_load_does_not_mark_games_missing() {
        let d = dir("offline");
        let games = vec![game("gba", "Advance Wars (USA)")];
        let mut fake = Fake::new(&["Advance Wars (USA)"]);
        fake.online = false;
        let done = scrape_until(&fake, &d, &games, |_, _, _| {}, || false);
        assert_eq!(done.found, 0);
        assert!(!d.join("snaps/gba/.missing").exists() && !d.join("titles/gba/.missing").exists());
        assert_eq!(missing(&d, &games, &HashSet::new()).len(), 1, "tried again at the next start");
        // Only this session skips it.
        assert!(missing(&d, &games, &done.looked_up.iter().cloned().collect()).is_empty());
    }

    #[test]
    fn an_absurd_picture_is_never_kept_and_not_asked_for_again() {
        let d = dir("absurd");
        let games = vec![game("gba", "Advance Wars (USA)")];
        let mut fake = Fake::new(&["Advance Wars (USA)"]);
        // A 196-byte PNG claiming 100 x 50,000,000 pixels.
        fake.size = (100, 50_000_000);
        let done = scrape_until(&fake, &d, &games, |_, _, _| {}, || false);
        assert_eq!(done.found, 0);
        assert!(!path(&d, Kind::Snap, "gba", &games[0].1).exists());
        assert!(!d.join("snaps/gba/Advance Wars (USA).part").exists(), "no leftovers");
        assert_eq!(listed_missing(&d, Kind::Snap, "gba").len(), 1);
    }

    #[test]
    fn a_game_stops_the_job_after_the_file_it_is_on() {
        let d = dir("stop");
        let games = vec![game("nes", "A (USA)"), game("nes", "B (USA)"), game("nes", "C (USA)")];
        let fake = Fake::new(&["A (USA)", "B (USA)", "C (USA)"]);
        let fetched = || fake.asked.borrow().iter().filter(|a| a.starts_with("Named_")).count();
        // Two files may be fetched, then a game starts.
        let done = scrape_until(&fake, &d, &games, |_, _, _| {}, || fetched() >= 2);
        assert_eq!(done.found, 2);
        assert_eq!(done.looked_up, vec![games[0].1.clone()], "A is through, B is left for after the game");
        assert_eq!(missing(&d, &games, &done.looked_up.iter().cloned().collect()).len(), 2);
        // The file already fetched for the cut-off game is not fetched twice later.
        let fake = Fake::new(&["A (USA)", "B (USA)", "C (USA)"]);
        scrape_until(&fake, &d, &games, |_, _, _| {}, || false);
        assert_eq!(fake.asked.borrow().iter().filter(|a| a.starts_with("Named_")).count(), 4, "B and C, two pictures each");
    }

    #[test]
    fn systems_without_a_collection_are_left_out() {
        let d = dir("unknown-system");
        let games = vec![game("tools", "Calculator"), game("gba", "A")];
        assert_eq!(missing(&d, &games, &HashSet::new()), vec![game("gba", "A")]);
    }

    #[test]
    fn the_job_counts_box_art_and_pictures_and_does_the_box_art_first() {
        let d = dir("run");
        let games = vec![game("gba", "Advance Wars (USA)")];
        // The box art needs the network; with none, only the order and the totals are checked.
        let fake = Fake::new(&["Advance Wars (USA)"]);
        let seen = RefCell::new(Vec::new());
        let todo = missing(&d, &games, &HashSet::new());
        let out = run_until(&fake, &d, &games, Some(&todo), |done, total, _| seen.borrow_mut().push((done, total)), || true);
        assert_eq!((out.covers_total, out.pictures_total), (1, 1));
        assert!(out.stopped() && seen.borrow().is_empty(), "stopped before the first file");
        let none = run_until(&fake, &d, &games, None, |_, _, _| {}, || true);
        assert_eq!(none.pictures_total, 0, "Box art only: no pictures");
    }

    /// Settings → Games → RomM → Box art from RomM first, through a real local server. On: a game the paired RomM has a
    /// cover for gets RomM's cover (asked with the pairing's token), and the collection is not asked for its box art; a
    /// cover RomM fails on (500), a game without one and a game RomM doesn't have get the collection's as before, and so
    /// does a game whose box art the player chose themselves. Off: RomM is not asked at all.
    #[test]
    fn box_art_from_romm_first_comes_before_the_collection_and_leaves_the_rest_to_it() {
        use crate::testutil::{png_of, romm_entry, romm_paired, HttpMock, Reply, ROMM_TOKEN};
        let cover = |id: u64| format!("/assets/romm/resources/roms/{id}/cover/big.png");
        let romms = png_of(40, 56, [200, 30, 30]);
        let stems = ["Voxelburg", "Lost Cover", "No Cover", "Homebrew Hero", "Own Pick"];
        let games: Vec<(String, PathBuf)> = stems.iter().map(|s| ("gba".to_string(), PathBuf::from(format!("/storage/roms/gba/{s}.gba")))).collect();
        let server = HttpMock::new(vec![(cover(10), Reply::ok(romms.clone())), (cover(11), Reply::status(500)), (cover(14), Reply::ok(romms.clone()))]);
        let list = || {
            vec![
                romm_entry(10, "gba", "Voxelburg.gba", Some(&cover(10)), None),
                romm_entry(11, "gba", "Lost Cover.gba", Some(&cover(11)), None),
                romm_entry(12, "gba", "No Cover.gba", None, None),
                romm_entry(14, "gba", "Own Pick.gba", Some(&cover(14)), None),
            ]
        };
        for first in [true, false] {
            let d = dir(if first { "romm-first-on" } else { "romm-first-off" });
            romm_paired(&d, &server.url, list(), first);
            // The player's own box art for one game (`covers::custom`).
            let own = crate::covers::custom::path(&d, "gba", &games[4].1);
            std::fs::create_dir_all(own.parent().unwrap()).unwrap();
            std::fs::write(&own, png_of(8, 8, [1, 2, 3])).unwrap();
            let before = server.asked();
            let fake = Fake::new(&stems);
            let out = run_until(&fake, &d, &games, None, |_, _, _| {}, || false);
            let asked = fake.asked.borrow().clone();
            let romm_asked = server.heads("/").split_off(before);
            let voxelburg = std::fs::read(covers::cover_path(&d, "gba", &games[0].1)).unwrap();
            if first {
                assert_eq!(voxelburg, romms, "RomM's cover is the one on the shelf");
                assert!(!asked.contains(&"Named_Boxarts Voxelburg".to_string()), "the collection is not asked for it: {asked:?}");
                for s in ["Lost Cover", "No Cover", "Homebrew Hero"] {
                    assert!(asked.contains(&format!("Named_Boxarts {s}")), "{s} falls back to the collection: {asked:?}");
                    assert!(covers::cover_path(&d, "gba", &games[stems.iter().position(|x| *x == s).unwrap()].1).is_file());
                }
                assert_eq!(romm_asked.len(), 2, "only the covers RomM has for games without box art, not the own pick's: {romm_asked:?}");
                assert!(romm_asked.iter().all(|h| h.contains(&format!("Authorization: Bearer {ROMM_TOKEN}"))), "the paired server gets the token");
                assert_eq!(out.found, 5, "RomM's one and the collection's four (the own pick's download stays behind it)");
            } else {
                assert_ne!(voxelburg, romms, "off: the collection's");
                assert!(asked.contains(&"Named_Boxarts Voxelburg".to_string()));
                assert!(romm_asked.is_empty(), "off: RomM is not asked: {romm_asked:?}");
            }
            assert_eq!(std::fs::read(&own).unwrap(), png_of(8, 8, [1, 2, 3]), "the player's own box art stays");
            let leftovers: Vec<_> = std::fs::read_dir(d.join("covers/gba")).unwrap().filter_map(|e| e.ok()).map(|e| e.file_name().to_string_lossy().into_owned()).filter(|n| n.starts_with(".romm-")).collect();
            assert!(leftovers.is_empty(), "{leftovers:?}");
        }
    }
}
