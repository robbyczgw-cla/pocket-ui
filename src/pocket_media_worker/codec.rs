//! What a file holds that the engine doesn't play, so that a message can say what is missing.
//!
//! The engine says no to AV1 (and, where it has no decoder for it, to H.265) with the same number as to a picture that is too
//! large, and to DTS with the same as to a damaged file. This looks for the names Matroska and MP4 give them. It runs in the
//! jailed process only, after the engine's no.

use super::ffi;
use std::ffi::c_int;

/// Bytes read in all at most. An MP4 has the names in its `moov`, before the long tables of the first track, or of the second.
const READ_MOST: u64 = 8 << 20;
/// Matroska has its tracks before the first picture.
const TRACKS_WITHIN: u64 = 1 << 20;
/// Boxes of an MP4 looked at on the way to its `moov`.
const BOXES: u32 = 64;
const CHUNK: usize = 64 << 10;
/// Longer than any name with what stands before it. So much of a chunk is looked at again with the next one.
const OVERLAP: usize = 24;

/// By the names of `V_…` and `A_…` in Matroska.
const NAMES: [(&[u8], c_int); 3] = [(b"V_MPEGH/ISO/HEVC", ffi::PM_NO_HEVC), (b"V_AV1", ffi::PM_NO_VIDEO_CODEC), (b"A_DTS", ffi::PM_NO_SOUND_CODEC)];
/// By the entries of an MP4's sample description.
const ENTRIES: [(&[&[u8; 4]], c_int); 3] = [
    (&[b"hvc1", b"hev1", b"dvh1", b"dvhe"], ffi::PM_NO_HEVC),
    (&[b"av01"], ffi::PM_NO_VIDEO_CODEC),
    (&[b"dtsc", b"dtsh", b"dtsl", b"dtse", b"dtsx"], ffi::PM_NO_SOUND_CODEC),
];

/// Sound an MP4 may have that plays.
const PLAYED: [&[u8; 4]; 7] = [b"mp4a", b"ac-3", b"ec-3", b"Opus", b"fLaC", b"alac", b".mp3"];

/// The code for what is missing, or None when nothing known is. Of the sound only the first track counts, which is the one that plays. `read` fills a buffer from a place in the file and says how much it got.
/// `hevc`: the engine plays H.265, so that name stands for nothing missing. Where both the picture and the sound can't be
/// played, it is the picture.
pub fn missing(len: u64, hevc: bool, mut read: impl FnMut(u64, &mut [u8]) -> usize) -> Option<c_int> {
    let mut head = [0u8; 8];
    if read(0, &mut head) < head.len() {
        return None;
    }
    if head[..4] == [0x1a, 0x45, 0xdf, 0xa3] {
        return scan(0, len.min(TRACKS_WITHIN), hevc, &mut read, matroska);
    }
    if &head[4..] != b"ftyp" {
        return None;
    }
    let mut at = 0u64;
    for _ in 0..BOXES {
        let mut head = [0u8; 16];
        if read(at, &mut head) < 8 {
            return None;
        }
        let size = match u32::from_be_bytes([head[0], head[1], head[2], head[3]]) {
            0 => len.saturating_sub(at),
            1 => u64::from_be_bytes(head[8..].try_into().ok()?),
            size => size.into(),
        };
        if &head[4..8] == b"moov" {
            return scan(at, at.saturating_add(size).min(len).min(at.saturating_add(READ_MOST)), hevc, &mut read, mp4);
        }
        if size < 8 {
            return None;
        }
        at = at.checked_add(size).filter(|at| *at < len)?;
    }
    None
}

/// Looks through the file from `at` to `end`.
fn scan(mut at: u64, end: u64, hevc: bool, read: &mut impl FnMut(u64, &mut [u8]) -> usize, look: fn(&[u8]) -> Option<c_int>) -> Option<c_int> {
    let mut buf = vec![0u8; CHUNK];
    let mut sound = None;
    while at < end {
        let want = usize::try_from(end - at).unwrap_or(CHUNK).min(CHUNK);
        let got = read(at, &mut buf[..want]).min(want);
        for i in 0..got {
            match look(&buf[i..got]) {
                Some(ffi::PM_NO_HEVC) if hevc => {}
                Some(code @ (ffi::PM_NO_VIDEO_CODEC | ffi::PM_NO_HEVC)) => return Some(code),
                Some(code) => sound = sound.or(Some(code)),
                None => {}
            }
        }
        if got <= OVERLAP || got < want {
            break;
        }
        if at + got as u64 >= end {
            break;
        }
        at += (got - OVERLAP) as u64;
    }
    sound.filter(|code| *code != ffi::PM_OK)
}

/// A track's `CodecID` (0x86), its length in one byte, and the name. DTS has longer names as well (`A_DTS/LOSSLESS`). `PM_OK`: other sound.
fn matroska(at: &[u8]) -> Option<c_int> {
    let [0x86, size, name @ ..] = at else { return None };
    let long = usize::from(size.checked_sub(0x80)?);
    NAMES.iter().find(|(known, _)| name.starts_with(known) && (long == known.len() || long > known.len() && name.get(known.len()) == Some(&b'/'))).map(|(_, code)| *code).or(name.starts_with(b"A_").then_some(ffi::PM_OK))
}

/// `stsd`, its version and count, then the first entry: its size and its name. `PM_OK`: other sound.
fn mp4(at: &[u8]) -> Option<c_int> {
    let name = at.strip_prefix(b"stsd")?.get(12..16)?;
    ENTRIES.iter().find(|(names, _)| names.iter().any(|n| *n == name)).map(|(_, code)| *code).or(PLAYED.iter().any(|n| *n == name).then_some(ffi::PM_OK))
}

#[cfg(test)]
mod tests {
    use super::*;

    const VIDEO: Option<c_int> = Some(ffi::PM_NO_VIDEO_CODEC);
    const SOUND: Option<c_int> = Some(ffi::PM_NO_SOUND_CODEC);
    const HEVC: Option<c_int> = Some(ffi::PM_NO_HEVC);

    /// What is missing in `file`, and how many bytes were read for that.
    fn read(file: &[u8]) -> (Option<c_int>, u64) {
        read_with(false, file)
    }

    fn read_with(hevc: bool, file: &[u8]) -> (Option<c_int>, u64) {
        let mut bytes = 0;
        let found = missing(file.len() as u64, hevc, |at, to| {
            let from = &file[(at as usize).min(file.len())..];
            let n = from.len().min(to.len());
            to[..n].copy_from_slice(&from[..n]);
            bytes += n as u64;
            n
        });
        (found, bytes)
    }

    fn mkv(before: usize, names: &[&str]) -> Vec<u8> {
        let mut file = vec![0x1a, 0x45, 0xdf, 0xa3];
        file.resize(4 + before, 0);
        for name in names {
            file.extend([0x86, 0x80 | name.len() as u8]);
            file.extend(name.as_bytes());
        }
        file.resize(file.len() + 100, 0);
        file
    }

    fn boxed(name: &[u8; 4], holds: &[u8]) -> Vec<u8> {
        [&(8 + holds.len() as u32).to_be_bytes()[..], name, holds].concat()
    }

    fn mp4_file(film: usize, tables: usize, entries: &[&[u8; 4]]) -> Vec<u8> {
        let tracks: Vec<u8> = entries.iter().flat_map(|e| [boxed(b"stsd", &[&[0, 0, 0, 0, 0, 0, 0, 1][..], &boxed(e, &[0; 70])].concat()), vec![0; tables]].concat()).collect();
        // The brand of an AV1 file is the name of its codec, and says nothing about the tracks.
        [boxed(b"ftyp", b"isomav01mp41"), boxed(b"mdat", &vec![0; film]), boxed(b"moov", &tracks)].concat()
    }

    #[test]
    fn the_names_of_what_is_missing_are_found_in_both_kinds_of_file() {
        let matroska: [(&[&str], _); 8] = [
            // The second sound track isn't the one that plays.
            (&["V_MPEG4/ISO/AVC", "A_AAC", "A_DTS"], None),
            (&["V_MPEGH/ISO/HEVC", "A_AAC"], HEVC), (&["V_AV1", "A_OPUS"], VIDEO), (&["V_MPEG4/ISO/AVC", "A_DTS"], SOUND),
            (&["V_MPEG4/ISO/AVC", "A_DTS/LOSSLESS"], SOUND), (&["A_DTS", "V_MPEGH/ISO/HEVC"], HEVC), (&["V_MPEG4/ISO/AVC", "A_AAC"], None), (&["V_AV1X"], None),
        ];
        for (names, want) in matroska {
            // Also where a chunk ends in the middle of a name.
            for before in [300, CHUNK - 20, CHUNK - 8, CHUNK - 1, 3 * CHUNK] {
                assert_eq!(read(&mkv(before, names)).0, want, "{names:?} after {before}");
            }
        }
        let mp4: [(&[&[u8; 4]], _); 7] = [(&[b"avc1", b"mp4a", b"dtsc"], None), (&[b"hvc1", b"mp4a"], HEVC), (&[b"mp4a", b"hev1"], HEVC), (&[b"av01"], VIDEO), (&[b"avc1", b"dtsc"], SOUND), (&[b"dtse", b"dvh1"], HEVC), (&[b"avc1", b"mp4a"], None)];
        for (entries, want) in mp4 {
            for (film, tables) in [(0, 0), (300_000, 100_000)] {
                assert_eq!(read(&mp4_file(film, tables, entries)).0, want, "{entries:?} after {film}");
            }
        }
        // An engine that plays H.265 misses nothing there; the sound beside it still counts.
        for (names, want) in [(&["V_MPEGH/ISO/HEVC", "A_AAC"][..], None), (&["V_MPEGH/ISO/HEVC", "A_DTS"], SOUND), (&["V_AV1"], VIDEO)] {
            assert_eq!(read_with(true, &mkv(300, names)).0, want, "{names:?}");
        }
        assert_eq!(read_with(true, &mp4_file(0, 0, &[b"hvc1", b"mp4a", b"dtsc"])).0, None);
        assert_eq!(read_with(true, &mp4_file(0, 0, &[b"dtsc", b"hvc1"])).0, SOUND);
        // A subtitle that speaks of it is no track.
        assert_eq!(read(&[&mkv(300, &["V_MPEG4/ISO/AVC"])[..], b"V_MPEGH/ISO/HEVC and hvc1"].concat()).0, None);
    }

    #[test]
    fn a_damaged_or_endless_file_is_read_only_so_far() {
        for file in [&b""[..], b"\x1a\x45\xdf", b"RIFF....AVI ", &[0xff; 200], &[0; 200]] {
            assert_eq!(read(file).0, None);
        }
        // Boxes that lead nowhere, in a circle or behind the end.
        for size in [0u32, 1, 7, 8, u32::MAX] {
            let file = [&boxed(b"ftyp", b"isom")[..], &size.to_be_bytes(), b"free", &[0xff; 5_000]].concat();
            assert!(read(&file).0.is_none() && read(&file).1 < 4_096, "{size}");
        }
        let long = |file: &[u8]| read(&[file, &vec![0x86; 20 << 20][..]].concat());
        let (none, bytes) = long(&mkv(300, &["V_MPEG4/ISO/AVC"]));
        assert!(none.is_none() && bytes <= TRACKS_WITHIN + (TRACKS_WITHIN / CHUNK as u64 + 2) * OVERLAP as u64 + 8, "{bytes}");
        let (none, bytes) = long(&[&boxed(b"ftyp", b"isom")[..], &(30u32 << 20).to_be_bytes(), b"moov"].concat());
        assert!(none.is_none() && bytes <= READ_MOST + (READ_MOST / CHUNK as u64 + 2) * OVERLAP as u64 + 100, "{bytes}");
    }
}
