//! What is on the card for Pocket Media: films and series in `Roms/Videos`, albums in `Roms/Music`.
//!
//! Three steps, so that Linux folders and Android's chosen ones give the same library: [`folder`] finds the media folder,
//! [`read`] walks it into a [`Listing`] (Android fills its own from the document tree), and [`Library::of`] turns the names
//! into films, series and albums. Nothing here opens a media file, follows a link or writes; all of it belongs on a thread.

use super::formats;
use super::identity::{self, Kind, Media};
use super::progress::{Item, View};
use crate::document_library::{is_media_folder, MEDIA_FOLDERS};
use crate::fsutil::dirfd::{DirFd, EntryKind};
use crate::game_table::natural_cmp;
use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::fs::File;
use std::io;
use std::path::{Path, PathBuf};

/// Folders below the media folder that are read, and files kept. Past either, the page says that there is more.
pub const MAX_DEPTH: usize = 8;
pub const MAX_FILES: usize = 20_000;
/// Entries looked at, whatever they are: a folder full of something else ends too.
const MAX_ENTRIES: usize = 4 * MAX_FILES;
/// How many names that aren't valid text are kept to be shown.
const ODD_SHOWN: usize = 3;

/// The names a media folder may have, in lower case; the first one is made when there is none.
fn folder_name(kind: Kind) -> &'static str {
    match kind {
        Kind::Video => MEDIA_FOLDERS[0],
        Kind::Music => MEDIA_FOLDERS[1],
    }
}

/// The media folder of a kind in one `roms` folder.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Folder {
    Missing,
    Here(PathBuf),
    /// `Videos` and `videos` side by side, and nobody chose yet. Neither is merged, renamed or deleted.
    Two(Vec<String>),
}

/// Whether a system's folder is one of Pocket Media's, also when the system list calls it something else (`mplayer`).
pub fn is_media_system(dir: &Path) -> bool {
    dir.file_name().and_then(|n| n.to_str()).is_some_and(is_media_folder) || under_roms(dir)
}

/// A `Roms` folder with a media folder in it, somewhere on the way to `dir`.
fn under_roms(dir: &Path) -> bool {
    let names: Vec<&str> = dir.iter().filter_map(|n| n.to_str()).collect();
    names.windows(2).any(|w| w[0].eq_ignore_ascii_case("roms") && is_media_folder(w[1]))
}

/// Finds the media folder, however its name is written. `chosen` is the name the player picked when there were two.
pub fn folder(roms: &Path, kind: Kind, chosen: Option<&str>) -> io::Result<Folder> {
    let mut names = Vec::new();
    for e in std::fs::read_dir(roms)? {
        let e = e?;
        // A media folder may itself be a link the player made; below it none is followed.
        if let Some(name) = e.file_name().to_str().filter(|n| n.eq_ignore_ascii_case(folder_name(kind))) {
            if e.path().is_dir() {
                names.push(name.to_string());
            }
        }
    }
    names.sort_unstable();
    let picked = names.iter().find(|n| Some(n.as_str()) == chosen).or_else(|| names.first().filter(|_| names.len() == 1));
    Ok(match picked {
        Some(name) => Folder::Here(roms.join(name)),
        None if names.is_empty() => Folder::Missing,
        None => Folder::Two(names),
    })
}

/// [`folder`], made when no spelling of it exists. For when the player opens Pocket Media, never for the start.
pub fn folder_or_make(roms: &Path, kind: Kind, chosen: Option<&str>) -> io::Result<Folder> {
    let found = folder(roms, kind, chosen)?;
    if found != Folder::Missing {
        return Ok(found);
    }
    match std::fs::create_dir(roms.join(folder_name(kind))) {
        Err(e) if e.kind() != io::ErrorKind::AlreadyExists => Err(e),
        _ => folder(roms, kind, chosen),
    }
}

/// The files of one media folder, by name. Paths are relative to it, with `/`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Listing {
    /// [`identity::root_of`]; on Android the storage part of the document id.
    pub root: String,
    /// The folder itself, to open a file from. Empty on Android, which opens documents.
    pub dir: PathBuf,
    media: Vec<(String, u64)>,
    /// Pictures, and subtitles.
    beside: Vec<String>,
    /// Names that aren't valid text can't be saved or shown right: how many, and the first few as well as they can be shown.
    pub odd: usize,
    pub odd_names: Vec<String>,
    /// There is more than was read: too many files or folders in folders.
    pub cut: bool,
    /// Folders that couldn't be read.
    pub unread: usize,
}

impl Listing {
    pub fn new(root: String, dir: PathBuf) -> Listing {
        Listing { root, dir, ..Listing::default() }
    }

    /// Takes a file when it is one for `kind` or goes with one. False: no more fit, and the walk can end.
    pub fn file(&mut self, kind: Kind, rel: &str, size: u64) -> bool {
        let name = rel.rsplit('/').next().unwrap_or(rel);
        let plays = formats::of(name).is_some_and(|f| f.kind == kind);
        if !plays && !formats::is_cover(name) && !(kind == Kind::Video && is_subtitle(name)) {
            return true;
        }
        if self.media.len() + self.beside.len() >= MAX_FILES {
            self.cut = true;
            return false;
        }
        if plays {
            self.media.push((rel.to_string(), size));
        } else {
            self.beside.push(rel.to_string());
        }
        true
    }

    /// A file or folder whose name isn't valid text.
    pub fn odd(&mut self, name: &OsStr) {
        self.odd += 1;
        if self.odd_names.len() < ODD_SHOWN {
            self.odd_names.push(name.to_string_lossy().into_owned());
        }
    }
}

fn is_subtitle(name: &str) -> bool {
    !name.starts_with('.') && name.rsplit_once('.').is_some_and(|(_, end)| end.eq_ignore_ascii_case("srt"))
}

/// Reads a media folder. Hidden files, a computer's litter and links are passed over. `stop` ends it early (the player left).
pub fn read(dir: &Path, kind: Kind, mut stop: impl FnMut() -> bool) -> io::Result<Listing> {
    let top = DirFd::open_root_allow_mount(dir)?;
    let mut out = Listing::new(identity::root_of(&top), dir.to_path_buf());
    let mut seen = 0;
    // Level by level: what is cut off is what lies deepest. The folders wait as names, not open.
    let mut waiting = std::collections::VecDeque::from([(String::new(), 0)]);
    while let Some((rel, depth)) = waiting.pop_front() {
        if stop() {
            return Err(io::ErrorKind::Interrupted.into());
        }
        let entries = match top.open_rel_dir(Path::new(&rel)).and_then(|d| d.read_entries()) {
            Ok(entries) => entries,
            Err(e) if rel.is_empty() => return Err(e),
            Err(_) => {
                out.unread += 1;
                continue;
            }
        };
        for e in entries {
            seen += 1;
            if seen > MAX_ENTRIES {
                out.cut = true;
                return Ok(out);
            }
            if !matches!(e.kind, EntryKind::File | EntryKind::Dir) {
                continue;
            }
            let Some(name) = e.name.to_str() else {
                out.odd(&e.name);
                continue;
            };
            if crate::library::computer_litter(name) {
                continue;
            }
            let path = if rel.is_empty() { name.to_string() } else { format!("{rel}/{name}") };
            if e.kind == EntryKind::File {
                if !out.file(kind, &path, e.size) {
                    return Ok(out);
                }
            } else if depth < MAX_DEPTH {
                waiting.push_back((path, depth + 1));
            } else {
                out.cut = true;
            }
        }
    }
    Ok(out)
}

/// What a card in the library is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Shape {
    Film,
    Series,
    Album,
}

/// A film, an episode or a track.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Part {
    pub rel: String,
    pub title: String,
    pub size: u64,
    /// The season's folder, of an episode that lies in one.
    pub season: Option<String>,
    /// Its `.srt` files.
    pub subs: Vec<String>,
}

/// One card: a film, a series or an album.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Title {
    pub shape: Shape,
    /// Which of [`Library::roots`] it is on.
    pub on: usize,
    /// Its folder, or the film's file.
    pub rel: String,
    /// Empty for the songs that lie in no album's folder: the page has words for them.
    pub name: String,
    /// The picture the player put beside it. Foreign: only ever decoded in the worker.
    pub cover: Option<String>,
    pub parts: Vec<Part>,
}

/// Where a listing came from.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Root {
    pub id: String,
    pub dir: PathBuf,
}

/// All films and series, or all albums, in the order they are shown.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Library {
    pub roots: Vec<Root>,
    pub titles: Vec<Title>,
    pub odd: usize,
    pub odd_names: Vec<String>,
    pub cut: bool,
    pub unread: usize,
}

impl Library {
    pub fn of(kind: Kind, listings: Vec<Listing>) -> Library {
        let mut all = Library::default();
        for (on, l) in listings.into_iter().enumerate() {
            all.odd += l.odd;
            all.odd_names.extend(l.odd_names.iter().take(ODD_SHOWN - all.odd_names.len().min(ODD_SHOWN)).cloned());
            all.cut |= l.cut;
            all.unread += l.unread;
            all.roots.push(Root { id: l.root.clone(), dir: l.dir.clone() });
            titles(kind, on, l, &mut all.titles);
        }
        all.titles.sort_by(|a, b| a.name.is_empty().cmp(&b.name.is_empty()).then_with(|| natural_cmp(&a.name, &b.name)).then_with(|| (a.on, &a.rel).cmp(&(b.on, &b.rel))));
        all
    }

    pub fn is_empty(&self) -> bool {
        self.titles.is_empty()
    }

    /// Opens a part from its folder, following no link on the way, and tells what file it is.
    pub fn open(&self, kind: Kind, title: &Title, part: &Part) -> io::Result<(File, Media)> {
        let root = &self.roots[title.on];
        let (file, _) = DirFd::open_root_allow_mount(&root.dir)?.open_rel_file_read(Path::new(&part.rel))?;
        let media = Media::of(kind, &root.id, &part.rel, &file)?;
        Ok((file, media))
    }

    /// The saved place to show at a film or episode: only when exactly one can be meant. Opening it looks closer
    /// ([`identity::resume`]). Tracks have none of their own, their album has ([`Library::album_place`]).
    pub fn place<'a>(&self, view: &'a View, title: &Title, part: &Part) -> Option<&'a Item> {
        let root = &self.roots[title.on].id;
        one(view.items.iter().filter(|i| i.media.kind == Kind::Video && i.media.root == *root && i.media.rel == part.rel && i.media.size == part.size))
    }

    /// The saved place of an album: the track it stopped in.
    pub fn album_place<'a>(&self, view: &'a View, title: &Title) -> Option<&'a Item> {
        let root = &self.roots[title.on].id;
        one(view.items.iter().filter(|i| i.media.kind == Kind::Music && i.media.root == *root && folder_of(&i.media.rel) == title.rel))
    }
}

fn one<'a>(mut found: impl Iterator<Item = &'a Item>) -> Option<&'a Item> {
    found.next().filter(|_| found.next().is_none())
}

fn folder_of(rel: &str) -> &str {
    rel.rsplit_once('/').map_or("", |(dir, _)| dir)
}

fn name_of(rel: &str) -> &str {
    rel.rsplit('/').next().unwrap_or(rel)
}

fn stem_of(rel: &str) -> &str {
    let name = name_of(rel);
    name.rsplit_once('.').map_or(name, |(stem, _)| stem)
}

/// A file name as a title: `The_Long.Way` is "The Long Way"; a name with spaces is left as the player wrote it.
fn title_of(stem: &str) -> String {
    let dots = stem.matches('.').count();
    let plain = if stem.contains(' ') || (dots < 2 && !stem.contains('_')) { stem.to_string() } else { stem.replace(['_', '.'], " ") };
    let plain = plain.split_whitespace().collect::<Vec<_>>().join(" ");
    if plain.is_empty() { stem.to_string() } else { plain }
}

/// `Season 1`, `Staffel 02`, `S3`, `シーズン1`: a word for a season and a number.
fn is_season(folder: &str) -> bool {
    const WORDS: &[&str] = &["season", "staffel", "saison", "stagione", "temporada", "mùa", "series", "s", "シーズン", "시즌", "第"];
    let name = folder.trim().to_lowercase();
    let end = |c: char| c.is_ascii_digit() || matches!(c, ' ' | '季' | '期');
    WORDS.iter().any(|w| name.strip_prefix(w).is_some_and(|n| n.contains(|c: char| c.is_ascii_digit()) && n.chars().all(end)))
}

/// `CD1`, `Disc 2`: one disc of an album, whose own name says too little.
fn is_disc(folder: &str) -> bool {
    let name = folder.trim().to_lowercase();
    ["cd", "disc", "disk", "part"].iter().any(|w| name.strip_prefix(w).is_some_and(|n| !n.trim().is_empty() && n.trim().chars().all(|c| c.is_ascii_digit())))
}

/// The films, series and albums of one listing.
fn titles(kind: Kind, on: usize, l: Listing, out: &mut Vec<Title>) {
    let mut covers: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut subs: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for rel in l.beside {
        let map = if is_subtitle(&rel) { &mut subs } else { &mut covers };
        map.entry(folder_of(&rel).to_string()).or_default().push(rel);
    }
    // The folder each file belongs to: its own, or the series above a season's.
    let mut groups: BTreeMap<String, Vec<(String, u64)>> = BTreeMap::new();
    for (rel, size) in l.media {
        let dir = folder_of(&rel);
        let above = folder_of(dir);
        let owner = if kind == Kind::Video && !above.is_empty() && is_season(name_of(dir)) { above } else { dir };
        groups.entry(owner.to_string()).or_default().push((rel, size));
    }
    let picture = |dir: &str, names: &[&str]| -> Option<String> {
        let here = covers.get(dir)?;
        names.iter().find_map(|n| here.iter().find(|rel| stem_of(rel).to_lowercase() == n.to_lowercase())).cloned()
    };
    let shared = ["poster", "cover", "folder"];
    for (dir, mut files) in groups {
        files.sort_by(|a, b| natural_cmp(&a.0, &b.0));
        let mut parts: Vec<Part> = files
            .into_iter()
            .map(|(rel, size)| {
                let (at, stem) = (folder_of(&rel), stem_of(&rel).to_string());
                Part {
                    title: title_of(&stem),
                    size,
                    season: (at != dir).then(|| name_of(at).to_string()),
                    subs: subs.get(at).into_iter().flatten().filter(|s| goes_with(&stem, stem_of(s))).cloned().collect(),
                    rel,
                }
            })
            .collect();
        let named: Vec<&str> = std::iter::once(name_of(&dir)).chain(shared).collect();
        if kind == Kind::Music {
            let above = folder_of(&dir);
            let disc = is_disc(name_of(&dir)) && !above.is_empty();
            let name = if disc { format!("{} {}", name_of(above), name_of(&dir)) } else { name_of(&dir).to_string() };
            let cover = picture(&dir, &named).or_else(|| picture(above, &shared).filter(|_| disc));
            out.push(Title { shape: Shape::Album, on, rel: dir, name, cover, parts });
        } else if dir.is_empty() || parts.len() == 1 {
            // In a folder of its own a film may have the folder's picture; among others only the one with its name.
            for part in parts.drain(..) {
                let (at, stem) = (folder_of(&part.rel), stem_of(&part.rel));
                let cover = picture(at, &[stem]).or_else(|| picture(&dir, &named).filter(|_| !dir.is_empty()));
                out.push(Title { shape: Shape::Film, on, rel: part.rel.clone(), name: part.title.clone(), cover, parts: vec![part] });
            }
        } else {
            let season = parts.iter().map(|p| folder_of(&p.rel)).find_map(|at| picture(at, &shared));
            let cover = picture(&dir, &named).or(season);
            out.push(Title { shape: Shape::Series, on, name: name_of(&dir).to_string(), rel: dir, cover, parts });
        }
    }
}

/// `Film.srt` and `Film.en.srt` go with `Film.mkv`, `Film 2.srt` doesn't.
fn goes_with(film: &str, sub: &str) -> bool {
    let (film, sub) = (film.to_lowercase(), sub.to_lowercase());
    sub.strip_prefix(&film).is_some_and(|rest| rest.is_empty() || rest.starts_with('.'))
}

#[cfg(test)]
#[path = "library_tests.rs"]
mod tests;
