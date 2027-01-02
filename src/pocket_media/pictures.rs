//! The small pictures of films and albums: what one may be, where they are kept, and who makes them.
//!
//! Every picture is somebody else's file, so nothing is decoded here. A [`Source`] does that in its own confined process
//! (Linux) or service (Android) and hands over plain pixels. They are kept as pixels too, with their own checksum: a JPEG
//! on the card could be swapped for another one, and would be foreign input again. What doesn't check out is made anew.

use std::fs::File;
use std::io::{self, Read};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};

use super::backend::{Fault, Files, Span};
use super::identity::Kind;
use super::library::Root;

/// 320x180, 240x240 or 180x320.
pub const MAX_PIXELS: usize = 57_600;
const MAX_SIDE: u16 = 320;
/// All of them on the card. The one that wasn't looked at for the longest time goes first.
pub const MAX_BYTES: u64 = 64 << 20;
/// Kept in memory, each up to 230 KB.
pub const IN_MEMORY: usize = 24;

const MAGIC: &[u8; 8] = b"PUIMPIC1";
/// Magic, key, width, height, checksum of the pixels.
const HEAD: usize = 8 + 32 + 2 + 2 + 32;

/// Pixels as RGB565, row by row.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Picture {
    w: u16,
    h: u16,
    px: Vec<u16>,
}

impl Picture {
    /// None: not a size a picture may have, or not that many pixels.
    pub fn new(w: u16, h: u16, px: Vec<u16>) -> Option<Picture> {
        let n = w as usize * h as usize;
        (n > 0 && n <= MAX_PIXELS && w <= MAX_SIDE && h <= MAX_SIDE && px.len() == n).then_some(Picture { w, h, px })
    }

    pub fn image(&self) -> crate::image::Image {
        let wide = |p: u16| {
            let (r, g, b) = (p as u32 >> 11, p as u32 >> 5 & 63, p as u32 & 31);
            (r << 3 | r >> 2) << 16 | (g << 2 | g >> 4) << 8 | b << 3 | b >> 2
        };
        crate::image::Image { w: self.w as u32, h: self.h as u32, px: self.px.iter().map(|p| wide(*p)).collect() }
    }
}

/// Which picture: of this very file, made by this version of the engine. A changed file or a newer engine asks again.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Key([u8; 32]);

impl Key {
    /// `rel`: the file the picture is made of, the poster beside a film before the film itself. The folder counts as well as
    /// the card: a card without a name is not every card without one.
    pub fn new(kind: Kind, root: &Root, rel: &str, span: &Span, engine: &str) -> Key {
        let mut h = Sha256::new();
        h.update([kind as u8]);
        for part in [root.id.as_bytes(), root.dir.as_os_str().as_bytes(), rel.as_bytes(), engine.as_bytes()] {
            h.update((part.len() as u64).to_le_bytes());
            h.update(part);
        }
        h.update(span.offset.to_le_bytes());
        h.update(span.len.to_le_bytes());
        h.update(span.mtime.to_le_bytes());
        Key(h.finalize().into())
    }

    fn name(&self) -> String {
        self.0[..16].iter().map(|b| format!("{b:02x}")).collect::<String>() + ".pic"
    }
}

/// What the player wants to see.
pub struct Ask {
    pub file: Span,
    /// A picture file (a poster) rather than a film or a song.
    pub poster: bool,
}

/// Makes a picture: the add-on's worker on Linux, the decoding service on Android. It may take seconds and is only called on
/// a thread of its own. `Ok(None)`: there is none in this file, or it can't be read, and asking again won't change that.
/// An error: it couldn't be asked now (the engine is busy, or was told to stop).
pub trait Source: Send + Sync {
    /// Names what it makes pictures with; a new name lets files that had none try again.
    fn engine(&self) -> String;
    fn picture(&self, ask: Ask, stop: &dyn Fn() -> bool) -> io::Result<Option<Picture>>;
}

/// What is kept for a key.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Kept {
    Picture(Picture),
    /// This file had none.
    None,
    Unknown,
}

/// The folder of pictures.
pub struct Cache {
    dir: PathBuf,
    most: u64,
}

impl Cache {
    pub fn new(data: &Path) -> Cache {
        Cache { dir: data.join("media-pictures"), most: MAX_BYTES }
    }

    pub fn load(&self, key: &Key) -> Kept {
        let path = self.dir.join(key.name());
        let Some((of, kept)) = read(&path) else { return Kept::Unknown };
        if of != *key {
            return Kept::Unknown;
        }
        // Looked at now: the ones that go first are those nobody looks at.
        if let Ok(f) = File::open(&path) {
            let _ = f.set_modified(std::time::SystemTime::now());
        }
        kept
    }

    /// Keeps a picture, or that there is none. Losing one in a power cut costs nothing, half a one is never read.
    pub fn store(&self, key: &Key, picture: Option<&Picture>) -> io::Result<()> {
        let (w, h, px) = picture.map_or((0, 0, &[][..]), |p| (p.w, p.h, &p.px[..]));
        let px: Vec<u8> = px.iter().flat_map(|p| p.to_le_bytes()).collect();
        let mut bytes = Vec::with_capacity(HEAD + px.len());
        bytes.extend(MAGIC);
        bytes.extend(key.0);
        bytes.extend(w.to_le_bytes());
        bytes.extend(h.to_le_bytes());
        bytes.extend(Sha256::digest(&px));
        bytes.extend(px);
        std::fs::create_dir_all(&self.dir)?;
        self.make_room(bytes.len() as u64)?;
        crate::fsutil::replace_file(&self.dir.join(key.name()), &bytes)
    }

    /// Takes the oldest away until `more` fits. Only files that prove to be ours go; the others stay and count.
    fn make_room(&self, more: u64) -> io::Result<()> {
        let mut all: Vec<_> = std::fs::read_dir(&self.dir)?
            .flatten()
            .filter_map(|e| {
                let m = e.metadata().ok().filter(|m| m.is_file())?;
                Some((m.modified().ok()?, m.len(), e.path()))
            })
            .collect();
        let mut sum: u64 = all.iter().map(|f| f.1).sum::<u64>() + more;
        if sum <= self.most {
            return Ok(());
        }
        all.sort();
        for (_, len, path) in all {
            if sum <= self.most {
                break;
            }
            let ours = read(&path).is_some_and(|(key, _)| path.file_name().is_some_and(|n| n == key.name().as_str()));
            if ours && std::fs::remove_file(&path).is_ok() {
                sum -= len;
            }
        }
        if sum > self.most { Err(io::Error::other("no room for another picture")) } else { Ok(()) }
    }
}

/// A picture wanted for a card or an episode.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Want {
    pub kind: Kind,
    pub root: Root,
    /// What it may be made of, best first, each with whether it is a poster.
    pub files: Vec<(String, bool)>,
}

/// The picture for `want`: the kept one, else a new one from `source`, which is then kept. Only a file that is gone leaves
/// its turn to the next one; whatever may be over in a moment is an error, and nothing is kept for it.
pub fn fetch(cache: &Cache, files: &dyn Files, source: &dyn Source, want: &Want, stop: &dyn Fn() -> bool) -> io::Result<Option<Picture>> {
    let engine = source.engine();
    for (rel, poster) in &want.files {
        let file = match files.open(want.kind, &want.root, rel, stop) {
            Ok(span) => span,
            Err(_) if stop() => return Err(io::ErrorKind::Interrupted.into()),
            Err(Fault::Gone) => continue,
            Err(f) => return Err(io::Error::other(format!("{f:?}"))),
        };
        let key = Key::new(want.kind, &want.root, rel, &file, &engine);
        match cache.load(&key) {
            Kept::Picture(p) => return Ok(Some(p)),
            Kept::None => continue,
            Kept::Unknown if stop() => return Err(io::ErrorKind::Interrupted.into()),
            Kept::Unknown => {}
        }
        let made = source.picture(Ask { file, poster: *poster }, stop)?;
        if made.is_none() && stop() {
            return Err(io::ErrorKind::Interrupted.into());
        }
        if let Err(e) = cache.store(&key, made.as_ref()) {
            eprintln!("pocket media: a picture can't be kept: {e}");
        }
        if made.is_some() {
            return Ok(made);
        }
    }
    Ok(None)
}

/// A kept file, if every byte of it is as it was written.
fn read(path: &Path) -> Option<(Key, Kept)> {
    let file = std::fs::OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC).open(path).ok()?;
    let len = file.metadata().ok().filter(|m| m.is_file())?.len() as usize;
    if !(HEAD..=HEAD + MAX_PIXELS * 2).contains(&len) {
        return None;
    }
    let mut bytes = Vec::with_capacity(len);
    file.take(len as u64 + 1).read_to_end(&mut bytes).ok()?;
    let rest = bytes.strip_prefix(MAGIC).filter(|_| bytes.len() == len)?;
    let (key, rest) = rest.split_first_chunk::<32>()?;
    let (w, rest) = rest.split_first_chunk::<2>()?;
    let (h, rest) = rest.split_first_chunk::<2>()?;
    let (sum, px) = rest.split_first_chunk::<32>()?;
    if Sha256::digest(px)[..] != sum[..] {
        return None;
    }
    let kept = match (u16::from_le_bytes(*w), u16::from_le_bytes(*h), px.len()) {
        (0, 0, 0) => Kept::None,
        (w, h, n) if n % 2 == 0 => Kept::Picture(Picture::new(w, h, px.chunks_exact(2).map(|b| u16::from_le_bytes([b[0], b[1]])).collect())?),
        _ => return None,
    };
    Some((Key(*key), kept))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::TestDir;

    fn picture(colour: u16) -> Picture {
        Picture::new(320, 180, vec![colour; MAX_PIXELS]).unwrap()
    }

    fn named(root: &str, dir: &str, rel: &str, (offset, len, mtime): (u64, u64, i64), engine: &str) -> Key {
        let span = Span { file: File::open("/dev/null").unwrap(), offset, len, mtime };
        Key::new(Kind::Video, &Root { id: root.into(), dir: dir.into() }, rel, &span, engine)
    }

    fn key(rel: &str) -> Key {
        named("card", "/v", rel, (0, 7, 8), "engine 1")
    }

    #[test]
    fn only_small_pictures_are_pictures() {
        for (w, h, n, ok) in [(320, 180, 57_600, true), (240, 240, 57_600, true), (180, 320, 57_600, true), (1, 1, 1, true), (321, 1, 321, false), (320, 181, 57_920, false), (0, 0, 0, false), (4, 4, 15, false), (4, 4, 17, false)] {
            assert_eq!(Picture::new(w, h, vec![0; n]).is_some(), ok, "{w}x{h} with {n}");
        }
        assert_eq!(Picture::new(4, 1, vec![0xffff, 0xf800, 0x07e0, 0x001f]).unwrap().image().px, [0xff_ffff, 0xff_0000, 0x00_ff00, 0x00_00ff]);
    }

    #[test]
    fn a_picture_comes_back_for_its_own_file_only() {
        let d = TestDir::new("media-pictures");
        let c = Cache::new(&d);
        assert_eq!(c.load(&key("a")), Kept::Unknown);
        c.store(&key("a"), Some(&picture(5))).unwrap();
        c.store(&key("b"), None).unwrap();
        assert_eq!((c.load(&key("a")), c.load(&key("b"))), (Kept::Picture(picture(5)), Kept::None));
        for other in [
            named("usb", "/v", "a", (0, 7, 8), "engine 1"),
            named("card", "/w", "a", (0, 7, 8), "engine 1"),
            named("card", "/v", "a", (1, 7, 8), "engine 1"),
            named("card", "/v", "a", (0, 9, 8), "engine 1"),
            named("card", "/v", "a", (0, 7, 9), "engine 1"),
            named("card", "/v", "a", (0, 7, 8), "engine 2"),
            named("car", "d/v", "a", (0, 7, 8), "engine 1"),
        ] {
            assert_eq!(c.load(&other), Kept::Unknown);
        }
        // The same bytes under another picture's name are not that picture.
        std::fs::copy(c.dir.join(key("a").name()), c.dir.join(key("z").name())).unwrap();
        assert_eq!(c.load(&key("z")), Kept::Unknown);
    }

    #[test]
    fn a_changed_file_is_no_picture() {
        let d = TestDir::new("media-pictures-changed");
        let c = Cache::new(&d);
        c.store(&key("a"), Some(&picture(5))).unwrap();
        let path = c.dir.join(key("a").name());
        let good = std::fs::read(&path).unwrap();
        let mut one = good.clone();
        *one.last_mut().unwrap() ^= 1;
        for bad in [one, good[..good.len() - 2].to_vec(), [&good[..], &[0, 0]].concat(), vec![], b"\x89PNG".to_vec()] {
            std::fs::write(&path, bad).unwrap();
            assert_eq!(c.load(&key("a")), Kept::Unknown);
        }
        std::fs::remove_file(&path).unwrap();
        let kept = d.join("elsewhere");
        std::fs::write(&kept, &good).unwrap();
        std::os::unix::fs::symlink(&kept, &path).unwrap();
        assert_eq!(c.load(&key("a")), Kept::Unknown, "a link is not followed");
        c.store(&key("a"), Some(&picture(6))).unwrap();
        assert_eq!((c.load(&key("a")), std::fs::read(&kept).unwrap()), (Kept::Picture(picture(6)), good), "it is made anew, nothing is written through the link");
    }

    #[test]
    fn the_folder_stays_under_its_limit_and_foreign_files_stay() {
        let d = TestDir::new("media-pictures-full");
        let one = (HEAD + MAX_PIXELS * 2) as u64;
        let c = Cache { most: 3 * one + 100, ..Cache::new(&d) };
        std::fs::create_dir_all(&c.dir).unwrap();
        let foreign = c.dir.join("holiday.pic");
        std::fs::write(&foreign, [1; 90]).unwrap();
        let old = |rel: &str, days: u64| {
            let f = File::options().write(true).open(c.dir.join(key(rel).name())).unwrap();
            f.set_modified(std::time::SystemTime::now() - std::time::Duration::from_secs(days * 86_400)).unwrap();
        };
        File::options().write(true).open(&foreign).unwrap().set_modified(std::time::UNIX_EPOCH).unwrap();
        for (n, rel) in ["a", "b", "c"].into_iter().enumerate() {
            c.store(&key(rel), Some(&picture(n as u16))).unwrap();
            old(rel, 9 - n as u64);
        }
        // Looking at the oldest saves it.
        assert_ne!(c.load(&key("a")), Kept::Unknown);
        c.store(&key("d"), Some(&picture(9))).unwrap();
        let there = ["a", "b", "c", "d"].map(|r| c.load(&key(r)) != Kept::Unknown);
        assert_eq!((there, std::fs::read(&foreign).unwrap()), ([true, false, true, true], vec![1; 90]));
        let sum: u64 = std::fs::read_dir(&c.dir).unwrap().map(|e| e.unwrap().metadata().unwrap().len()).sum();
        assert!(sum <= c.most, "{sum}");
    }

    /// Reads the file: its first byte is the colour, an empty one has no picture.
    struct Reader(std::sync::Mutex<Vec<bool>>);

    impl Source for Reader {
        fn engine(&self) -> String {
            "reader".into()
        }

        fn picture(&self, ask: Ask, _: &dyn Fn() -> bool) -> io::Result<Option<Picture>> {
            self.0.lock().unwrap().push(ask.poster);
            let mut b = Vec::new();
            ask.file.reader().read_to_end(&mut b)?;
            Ok(b.first().and_then(|c| Picture::new(1, 1, vec![*c as u16])))
        }
    }

    #[test]
    fn a_poster_wins_a_broken_one_doesnt_and_nothing_is_asked_twice() {
        let d = TestDir::new("media-pictures-fetch");
        std::fs::write(d.join("a.mkv"), [1]).unwrap();
        std::fs::write(d.join("a.jpg"), [2]).unwrap();
        let (cache, reader) = (Cache::new(&d), Reader(Default::default()));
        let local = crate::pocket_media::local::Local(Vec::new());
        let want = Want { kind: Kind::Video, root: Root { id: "card".into(), dir: d.to_path_buf() }, files: vec![("a.jpg".into(), true), ("a.mkv".into(), false)] };
        let get = |stop: bool| fetch(&cache, &local, &reader, &want, &|| stop).map(|p| p.map(|p| p.px[0]));
        let asked = || std::mem::take(&mut *reader.0.lock().unwrap());
        assert!(get(true).is_err() && asked().is_empty(), "stopped before anything is decoded");
        assert_eq!((get(false).unwrap(), get(true).unwrap(), asked()), (Some(2), Some(2), vec![true]), "the kept one needs nobody");
        std::fs::write(d.join("a.jpg"), []).unwrap();
        assert_eq!((get(false).unwrap(), get(false).unwrap(), asked()), (Some(1), Some(1), vec![true, false]), "the film's own, and the broken poster is remembered");
        std::fs::remove_file(d.join("a.jpg")).unwrap();
        std::fs::remove_file(d.join("a.mkv")).unwrap();
        assert_eq!((get(false).unwrap(), asked()), (None, vec![]));
    }
}
