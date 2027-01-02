//! Which file is it? A film's place must come back for the same film and not for another one that has its name.
//!
//! This is a good guess, not a proof. It tells replaced, shortened and newly encoded files apart by their size and a few
//! samples. A change that keeps the size, the time and the path and misses every sample goes unnoticed, and the film then
//! starts at the old place; comparing whole films would take minutes. Whatever is not certain is asked, and no answer
//! ever removes a saved place.

use crate::fsutil::dirfd::DirFd;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::fs::File;
use std::io;
use std::os::unix::fs::{FileExt, MetadataExt};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Video,
    Music,
}

/// [`Media::root`] of a card that has no name of its own. Two of these are not the same card.
pub const UNKNOWN_ROOT: &str = "?";

/// What is known of a media file.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Media {
    pub kind: Kind,
    /// The card or drive it is on ([`root_of`], [`split_document_id`]).
    pub root: String,
    /// The path from the media folder on, with `/`.
    pub rel: String,
    pub size: u64,
    /// Unix time in seconds.
    pub mtime: i64,
    /// [`mark`].
    pub mark: String,
}

/// What one saved place belongs to: a film, or a whole album (its folder), so that a large collection of music doesn't fill
/// the list.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct Key {
    pub kind: Kind,
    pub root: String,
    pub rel: String,
    pub size: u64,
    pub mark: String,
}

impl Media {
    /// The file `file` as it is now, `rel` below the media folder on `root`.
    pub fn of(kind: Kind, root: &str, rel: &str, file: &File) -> io::Result<Media> {
        let meta = file.metadata()?;
        Ok(Media { kind, root: root.into(), rel: rel.into(), size: meta.len(), mtime: meta.mtime(), mark: mark(file, 0, meta.len())? })
    }

    pub fn key(&self) -> Key {
        match self.kind {
            Kind::Video => Key { kind: self.kind, root: self.root.clone(), rel: self.rel.clone(), size: self.size, mark: self.mark.clone() },
            Kind::Music => {
                let album = self.rel.rsplit_once('/').map_or("", |(folder, _)| folder);
                Key { kind: self.kind, root: self.root.clone(), rel: album.into(), size: 0, mark: String::new() }
            }
        }
    }
}

const EDGE: u64 = 64 << 10;
const SAMPLE: u64 = 16 << 10;
const WHOLE: u64 = 256 << 10;

/// 16 hex digits over a file's size, its first and last 64 KiB and four samples of 16 KiB in between, at one to four fifths.
/// A small file is taken whole. The file is the `len` bytes from `start` on: what Android grants can lie inside a larger one.
pub fn mark(file: &File, start: u64, len: u64) -> io::Result<String> {
    let mut hash = Sha256::new();
    hash.update(len.to_le_bytes());
    let mut take = |at: u64, n: u64| -> io::Result<()> {
        let mut buf = vec![0u8; n as usize];
        file.read_exact_at(&mut buf, start + at)?;
        hash.update(&buf);
        Ok(())
    };
    if len < WHOLE {
        take(0, len)?;
    } else {
        take(0, EDGE)?;
        for fifth in 1..5 {
            take(len / 5 * fifth, SAMPLE)?;
        }
        take(len - EDGE, EDGE)?;
    }
    Ok(crate::durable::hex(&hash.finalize()[..8]))
}

/// What to do with a file that is opened, given the saved places.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Resume {
    /// Go on at this one's place.
    Continue(usize),
    /// "Continue at 12:31?", with this one's place.
    Ask(usize),
    Start,
}

/// Looks `file` up among the saved places, each with its number `(session, entry)`: the one with the highest is the latest.
/// It goes on by itself only when everything is the same, the card is known, and no second place could be meant as well.
pub fn resume<'a>(file: &Media, places: impl IntoIterator<Item = (&'a Media, (u64, u64))>) -> Resume {
    let mut fits = places.into_iter().enumerate().filter(|(_, (m, _))| m.kind == file.kind && m.size == file.size && m.mark == file.mark);
    let Some(first) = fits.next() else { return Resume::Start };
    let mut best = first;
    let mut alone = true;
    for other in fits {
        alone = false;
        if other.1 .1 > best.1 .1 {
            best = other;
        }
    }
    let (i, (m, _)) = best;
    if alone && m.root == file.root && m.root != UNKNOWN_ROOT && m.rel == file.rel && same_time(m, file) {
        Resume::Continue(i)
    } else {
        Resume::Ask(i)
    }
}

/// FAT and exFAT keep local time: after a change of time zone every file is off by the same quarters of an hour.
fn same_time(a: &Media, b: &Media) -> bool {
    let off = a.mtime.abs_diff(b.mtime);
    let fat = ["vfat-", "exfat-"].iter().any(|t| a.root.starts_with(t));
    off == 0 || fat && off % 900 == 0 && off <= 14 * 3600
}

/// The name of the card a folder is on, from its file system's own number: it stays when the card moves to another slot.
/// [`UNKNOWN_ROOT`] when it can't be told.
pub fn root_of(dir: &DirFd) -> String {
    let read = || -> io::Result<Option<String>> {
        let dev = dir.dir_id()?.dev as libc::dev_t;
        let about = std::fs::read_to_string(format!("/sys/dev/block/{}:{}/uevent", libc::major(dev), libc::minor(dev)))?;
        let Some(name) = about.lines().find_map(|l| l.strip_prefix("DEVNAME=")) else { return Ok(None) };
        let mut head = [0u8; 2048];
        File::open(std::path::Path::new("/dev").join(name))?.read_exact_at(&mut head, 0)?;
        Ok(root_in(&head))
    };
    read().ok().flatten().unwrap_or_else(|| UNKNOWN_ROOT.into())
}

/// The number in a file system's first 2 KiB. A card formatted without one (all zeros) has no name.
fn root_in(head: &[u8; 2048]) -> Option<String> {
    let serial = |at: usize| u32::from_le_bytes([head[at], head[at + 1], head[at + 2], head[at + 3]]);
    let named = |kind: &str, n: u32| (n != 0).then(|| format!("{kind}-{n:08X}"));
    if &head[3..11] == b"EXFAT   " {
        named("exfat", serial(100))
    } else if &head[0x52..0x57] == b"FAT32" {
        named("vfat", serial(0x43))
    } else if &head[0x36..0x39] == b"FAT" {
        named("vfat", serial(0x27))
    } else if head[1080..1082] == [0x53, 0xEF] {
        let uuid = &head[1128..1144];
        uuid.iter().any(|&b| b != 0).then(|| format!("ext4-{}", crate::durable::hex(uuid)))
    } else {
        None
    }
}

/// Android names a file `primary:Movies/Film.mkv` or `1A2B-3C4D:Movies/Film.mkv`: the storage and the path on it.
pub fn split_document_id(id: &str) -> (&str, &str) {
    match id.split_once(':') {
        Some((root, rel)) if !root.is_empty() => (root, rel),
        _ => (UNKNOWN_ROOT, id),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::TestDir;

    const MIB: usize = 1 << 20;

    fn film(d: &TestDir, name: &str, bytes: &[u8]) -> Media {
        std::fs::write(d.join(name), bytes).unwrap();
        Media { mtime: 1_797_000_000, ..Media::of(Kind::Video, "vfat-1A2B3C4D", "Show/E01.mkv", &File::open(d.join(name)).unwrap()).unwrap() }
    }

    fn noise(len: usize) -> Vec<u8> {
        (0..len as u32).map(|i| (i.wrapping_mul(2_654_435_761) >> 24) as u8).collect()
    }

    fn look(file: &Media, places: &[&Media]) -> Resume {
        resume(file, places.iter().enumerate().map(|(i, m)| (*m, (i as u64, 0))))
    }

    /// The same path and size on two cards, with other contents: two places, and neither film takes the other's.
    #[test]
    fn two_cards_with_the_same_path_keep_two_places() {
        let d = TestDir::new("media-cards");
        let one = film(&d, "a", &noise(MIB));
        let mut other = noise(MIB);
        other[MIB / 5 + 100] ^= 1;
        let two = Media { root: "vfat-99999999".into(), ..film(&d, "b", &other) };
        assert_eq!((one.size, &one.rel), (two.size, &two.rel));
        assert_ne!(one.key(), two.key());
        assert_eq!((look(&one, &[&one, &two]), look(&two, &[&one, &two])), (Resume::Continue(0), Resume::Continue(1)));
        // The same film on both: still two places, and it asks, with the later one's.
        let copy = Media { root: "vfat-99999999".into(), ..one.clone() };
        assert_ne!(one.key(), copy.key());
        assert_eq!(look(&one, &[&one, &copy]), Resume::Ask(1));
    }

    /// A change inside any of the samples, at the edges or of the size is another film: it starts at the beginning.
    #[test]
    fn a_change_a_sample_sees_starts_over() {
        let d = TestDir::new("media-samples");
        let bytes = noise(10 * MIB);
        let was = film(&d, "a", &bytes);
        assert_eq!((was.mark.len(), look(&film(&d, "b", &bytes), &[&was])), (16, Resume::Continue(0)));
        for at in [0, EDGE as usize - 1, 2 * MIB, 4 * MIB + 16_383, 6 * MIB, 8 * MIB, 10 * MIB - 1] {
            let mut now = bytes.clone();
            now[at] ^= 1;
            assert_eq!(look(&film(&d, "b", &now), &[&was]), Resume::Start, "byte {at}");
        }
        assert_eq!(look(&film(&d, "b", &bytes[..10 * MIB - 1]), &[&was]), Resume::Start);
        // Small files are compared whole, and every size is safe to look at.
        for len in [0, 1, WHOLE as usize - 1, WHOLE as usize, WHOLE as usize + 1] {
            let was = film(&d, "a", &bytes[..len]);
            assert_eq!(was.mark, film(&d, "b", &bytes[..len]).mark);
            if (1..WHOLE as usize).contains(&len) {
                let mut now = bytes[..len].to_vec();
                now[len / 2] ^= 1;
                assert_ne!(was.mark, film(&d, "b", &now).mark, "{len} bytes");
            }
        }
        // A part of a larger file, as Android may grant it.
        std::fs::write(d.join("c"), [noise(77), bytes.clone(), noise(5)].concat()).unwrap();
        assert_eq!(mark(&File::open(d.join("c")).unwrap(), 77, bytes.len() as u64).unwrap(), was.mark);
    }

    /// The known limit: 4 KiB changed between the samples, with the same size, time and path. It is not noticed, the film
    /// goes on at the old place, and nothing saved is lost by it.
    #[test]
    fn a_change_between_the_samples_is_not_noticed() {
        let d = TestDir::new("media-limit");
        let mut bytes = noise(10 * MIB);
        let was = film(&d, "a", &bytes);
        bytes[5 * MIB..5 * MIB + 4096].iter_mut().for_each(|b| *b ^= 0xFF);
        let now = film(&d, "b", &bytes);
        assert_eq!((look(&now, &[&was]), now.key()), (Resume::Continue(0), was.key()));
    }

    /// Everything that is not certain is asked: a card without a name on either side, a file that moved or was touched.
    #[test]
    fn what_is_not_certain_is_asked() {
        let d = TestDir::new("media-ask");
        let was = film(&d, "a", &noise(MIB));
        let unknown = Media { root: UNKNOWN_ROOT.into(), ..was.clone() };
        assert_eq!(look(&unknown, &[&unknown]), Resume::Ask(0), "two unknown cards are not the same one");
        assert_eq!((look(&was, &[&unknown]), look(&unknown, &[&was])), (Resume::Ask(0), Resume::Ask(0)));
        let moved = Media { rel: "Other/E01.mkv".into(), ..was.clone() };
        let touched = Media { mtime: was.mtime + 7, ..was.clone() };
        let elsewhere = Media { root: "ext4-00".into(), ..was.clone() };
        for other in [&moved, &touched, &elsewhere] {
            assert_eq!(look(other, &[&was]), Resume::Ask(0));
        }
        assert_eq!(look(&Media { kind: Kind::Music, ..was.clone() }, &[&was]), Resume::Start);
    }

    /// Another time zone moves the times on FAT and exFAT by whole quarters of an hour, up to fourteen hours; ext4 has no such
    /// excuse.
    #[test]
    fn a_time_zone_is_no_other_file_on_fat() {
        let at = |root: &str, off: i64| {
            let was = Media { kind: Kind::Video, root: root.into(), rel: "a".into(), size: 1, mtime: 1_797_000_000, mark: "m".into() };
            look(&Media { mtime: was.mtime + off, ..was.clone() }, &[&was])
        };
        for root in ["vfat-1", "exfat-1"] {
            for off in [3600, -7200, 20_700, 14 * 3600] {
                assert_eq!(at(root, off), Resume::Continue(0), "{root} {off}");
            }
            for off in [901, 15 * 3600, -14 * 3600 - 900] {
                assert_eq!(at(root, off), Resume::Ask(0), "{root} {off}");
            }
        }
        assert_eq!(at("ext4-1", 3600), Resume::Ask(0));
    }

    #[test]
    fn an_album_has_one_place() {
        let track = |rel: &str, mark: &str| Media { kind: Kind::Music, root: "vfat-1".into(), rel: rel.into(), size: 5, mtime: 0, mark: mark.into() };
        assert_eq!(track("Artist/Album/01.flac", "a").key(), track("Artist/Album/02.flac", "b").key());
        assert_ne!(track("Artist/Album/01.flac", "a").key(), track("Artist/Live/01.flac", "a").key());
        assert_eq!(track("loose.mp3", "a").key().rel, "");
    }

    /// The number stands where each file system keeps it; none, or a card we can't read, is unknown.
    #[test]
    fn a_card_is_named_by_its_own_number() {
        let blank = [0u8; 2048];
        let with = |parts: &[(usize, &[u8])]| {
            let mut head = blank;
            for (at, bytes) in parts {
                head[*at..at + bytes.len()].copy_from_slice(bytes);
            }
            root_in(&head)
        };
        let serial: &[u8] = &[0x4D, 0x3C, 0x2B, 0x1A];
        assert_eq!(with(&[(0x52, b"FAT32   "), (0x43, serial)]).unwrap(), "vfat-1A2B3C4D");
        assert_eq!(with(&[(0x36, b"FAT16   "), (0x27, serial)]).unwrap(), "vfat-1A2B3C4D");
        assert_eq!(with(&[(3, b"EXFAT   "), (100, serial)]).unwrap(), "exfat-1A2B3C4D");
        assert_eq!(with(&[(1080, &[0x53, 0xEF]), (1128, &[0xAB; 16])]).unwrap(), format!("ext4-{}", "ab".repeat(16)));
        assert_eq!((with(&[]), with(&[(0x52, b"FAT32   ")]), with(&[(1080, &[0x53, 0xEF])])), (None, None, None));
        assert_eq!((split_document_id("primary:Movies/a.mkv"), split_document_id("1A2B-3C4D:b"), split_document_id("c")), (("primary", "Movies/a.mkv"), ("1A2B-3C4D", "b"), ("?", "c")));
    }
}
