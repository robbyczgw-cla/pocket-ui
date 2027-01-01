//! Durable automatic states, compressed outside the legacy namespace. Manual/undo/Earlier files stay raw so older
//! players can still use them. Old players never open `.pstate.auto.z`; their quit cannot replace the saved moment.
//! Linux handheld players and Android use these same readers and writers.

use std::io::{self, Read};
use std::path::{Path, PathBuf};

const MAGIC: &[u8; 8] = b"PCKSTZ\x01\0";
const HEADER: usize = 32;
pub const MAX_STATE: usize = 256 * 1024 * 1024;
pub(crate) const MAX_FILE: usize = MAX_STATE + MAX_STATE / 16 + HEADER;

fn bad(why: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, why)
}

/// Why a file holds no moment this player can hand to a core. None of them says whose file it is: whatever the reason,
/// the file is kept, never emptied. A wrong checksum too, for a file that carries this format's header and doesn't add up
/// can just as well be another program's.
#[derive(Debug)]
pub enum StateError {
    /// The card or the system said no. Nothing is known about the content.
    Io(io::Error),
    /// Not this format, or another version of it.
    Unknown,
    /// This format, cut short.
    Truncated,
    /// Larger than a moment may be ([`MAX_STATE`]), whether or not it is whole.
    TooLarge,
    /// The packed bytes are the ones the header names, and they don't unpack to the length it names.
    Inflate,
    /// All there, but the sums or lengths in the header are not those of the content.
    Checksum,
}

impl std::fmt::Display for StateError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            StateError::Io(e) => return e.fmt(f),
            StateError::Unknown => "compressed save state header is damaged or unsupported",
            StateError::Truncated => "compressed save state is cut short",
            StateError::TooLarge => "save state is too large",
            StateError::Inflate => "compressed save state is damaged",
            StateError::Checksum => "save state checksum failed",
        })
    }
}

impl std::error::Error for StateError {}

impl From<io::Error> for StateError {
    fn from(e: io::Error) -> StateError {
        StateError::Io(e)
    }
}

/// For the callers that only pass an error on: damage of any kind is `InvalidData`, the card's own error stays itself.
impl From<StateError> for io::Error {
    fn from(e: StateError) -> io::Error {
        match e {
            StateError::Io(e) => e,
            e => io::Error::new(io::ErrorKind::InvalidData, e),
        }
    }
}

/// The old name of an automatic state (also its taken/retry names, preview and Android mark).
pub fn legacy_path(path: &Path) -> Option<PathBuf> {
    use std::os::unix::ffi::{OsStrExt, OsStringExt};
    let bytes = path.file_name()?.as_bytes();
    let needle = b".pstate.auto.z";
    let at = bytes.windows(needle.len()).rposition(|w| w == needle)?;
    let rest = &bytes[at + needle.len()..];
    let state_rest = rest.strip_suffix(b".png").unwrap_or(rest);
    let kept = state_rest.strip_prefix(b".kept").is_some_and(|n| !n.is_empty() && n.iter().all(u8::is_ascii_digit));
    if ![b"".as_slice(), b".taken", b".taken.retry", b".prev"].contains(&state_rest)
        && !kept && rest != b".mark" && rest != b".battery-unsaved" {
        return None;
    }
    let mut raw = bytes[..at + needle.len() - 2].to_vec();
    raw.extend_from_slice(rest);
    Some(path.with_file_name(std::ffi::OsString::from_vec(raw)))
}

/// Existing compressed name first, then the old raw name. Does not guess formats from arbitrary core bytes.
pub fn resolve(path: &Path) -> PathBuf {
    if path.exists() { path.to_path_buf() } else { legacy_path(path).filter(|p| p.exists()).unwrap_or_else(|| path.to_path_buf()) }
}

pub fn exists(path: &Path) -> bool {
    resolve(path).is_file()
}

/// Whether `path` starts with this player's own compressed header (magic and version), whatever follows. A read that fails
/// on such a file is damage; a file of another version (a newer player's, after a rollback) is not this one's to judge.
pub fn is_own_format(path: &Path) -> bool {
    let mut head = [0u8; MAGIC.len()];
    std::fs::File::open(path).and_then(|mut f| f.read_exact(&mut head)).is_ok() && &head == MAGIC
}

fn encode(raw: &[u8]) -> io::Result<Vec<u8>> {
    if raw.is_empty() || raw.len() > MAX_STATE {
        return Err(bad("save state size is unsupported"));
    }
    let packed = miniz_oxide::deflate::compress_to_vec(raw, 1);
    let mut file = Vec::with_capacity(HEADER + packed.len());
    file.extend_from_slice(MAGIC);
    file.extend_from_slice(&(raw.len() as u64).to_le_bytes());
    file.extend_from_slice(&(packed.len() as u64).to_le_bytes());
    file.extend_from_slice(&crc32fast::hash(raw).to_le_bytes());
    file.extend_from_slice(&crc32fast::hash(&packed).to_le_bytes());
    file.extend_from_slice(&packed);
    Ok(file)
}

/// Whether `file` says of itself that it holds the packed form.
pub fn says_packed(file: &[u8]) -> bool {
    file.starts_with(MAGIC)
}

/// A core's moment as the Continue file holds it (the compressed form [`write`] puts under the Auto name), for a moment
/// that comes from elsewhere as a core wrote it (RomM's Continue, `romm_states`) and is staged before one rename.
pub fn pack(raw: &[u8]) -> io::Result<Vec<u8>> {
    encode(raw)
}

/// The moment inside a Continue file's bytes (the compressed form), checked as [`read`] checks it.
pub fn unpack_packed(file: &[u8]) -> io::Result<Vec<u8>> {
    Ok(unpack_moment(file)?)
}

/// [`unpack_packed`] that says what is wrong with the bytes.
pub fn unpack_moment(file: &[u8]) -> Result<Vec<u8>, StateError> {
    let start = file.len().min(MAGIC.len());
    if file.is_empty() || file[..start] != MAGIC[..start] {
        return Err(StateError::Unknown);
    }
    if file.len() < HEADER {
        return Err(StateError::Truncated);
    }
    let raw_len = u64::from_le_bytes(file[8..16].try_into().unwrap());
    let packed_len = u64::from_le_bytes(file[16..24].try_into().unwrap());
    let there = (file.len() - HEADER) as u64;
    if raw_len > MAX_STATE as u64 || file.len() > MAX_FILE {
        return Err(StateError::TooLarge);
    }
    if packed_len > there {
        return Err(StateError::Truncated);
    }
    let packed = &file[HEADER..];
    if raw_len == 0 || packed_len < there || crc32fast::hash(packed) != u32::from_le_bytes(file[28..32].try_into().unwrap()) {
        return Err(StateError::Checksum);
    }
    let raw = miniz_oxide::inflate::decompress_to_vec_with_limit(packed, raw_len as usize).map_err(|_| StateError::Inflate)?;
    if raw.len() as u64 != raw_len {
        return Err(StateError::Inflate);
    }
    if crc32fast::hash(&raw) != u32::from_le_bytes(file[24..28].try_into().unwrap()) {
        return Err(StateError::Checksum);
    }
    Ok(raw)
}

/// Reads Auto or a raw slot. A damaged compressed file is never passed to a core as raw bytes.
pub fn read(path: &Path) -> io::Result<Vec<u8>> {
    Ok(read_moment(path)?)
}

/// [`read`] that says what is wrong with the file.
pub fn read_moment(path: &Path) -> Result<Vec<u8>, StateError> {
    let actual = resolve(path);
    let mut file = std::fs::File::open(&actual)?;
    if file.metadata()?.len() > MAX_FILE as u64 {
        return Err(StateError::TooLarge);
    }
    let mut bytes = Vec::new();
    file.by_ref().take(MAX_FILE as u64 + 1).read_to_end(&mut bytes)?;
    if bytes.len() > MAX_FILE {
        return Err(StateError::TooLarge);
    }
    if legacy_path(&actual).is_some() { unpack_moment(&bytes) } else { Ok(bytes) }
}

/// Decodes bytes read from one already-open inode (fallback copies keep its matching timestamp).
pub fn unpack(path: &Path, bytes: Vec<u8>) -> io::Result<Vec<u8>> {
    if legacy_path(path).is_some() { unpack_packed(&bytes) } else { Ok(bytes) }
}

/// Atomic state write, retaining file and directory fsync: a slot, Before load, an earlier state. Never a name that
/// [`crate::moments`] gives: this replaces what lies there, and nothing may do that to a Continue.
pub fn write(path: &Path, raw: &[u8]) -> io::Result<()> {
    if crate::moments::is_guarded(path) {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, format!("{} is moments' alone", path.display())));
    }
    crate::fsutil::write_atomic(path, raw)
}

/// Writes a state under any name in the format that name stands for, to prepare a test's files. The players have no use
/// for it: [`write`] and `moments` are their ways.
#[doc(hidden)]
pub fn lay_out(path: &Path, raw: &[u8]) -> io::Result<()> {
    if legacy_path(path).is_some() { crate::fsutil::write_atomic(path, &encode(raw)?) } else { crate::fsutil::write_atomic(path, raw) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::TestDir;

    /// This one replaces what lies there: a slot, or "Before load". What a Continue may lie under is `moments`' alone.
    #[test]
    fn a_plain_write_refuses_every_name_of_a_continue() {
        let d = TestDir::new("state-write-guard");
        for rest in ["", "1", ".undo"] {
            let path = d.join(format!("Game.pstate{rest}"));
            write(&path, b"older").unwrap();
            write(&path, b"newer").unwrap();
            assert_eq!(read(&path).unwrap(), b"newer", "{rest}");
        }
        for rest in [".auto.z", ".auto", ".auto.z.prev", ".auto.z.taken", ".auto.taken", ".auto.z.kept0", ".auto.z.held"] {
            let path = d.join(format!("Game.pstate{rest}"));
            assert!(write(&path, b"new").is_err() && !path.exists(), "{rest}");
            std::fs::write(&path, b"a Continue").unwrap();
            assert!(write(&path, b"new").is_err(), "{rest}");
            assert_eq!(std::fs::read(&path).unwrap(), b"a Continue", "{rest}");
        }
    }

    #[test]
    fn automatic_moment_round_trips_and_old_raw_states_still_load() {
        let d = TestDir::new("state-codec-roundtrip");
        let auto = d.join("Game.pstate.auto.z");
        let raw = (0..400_000).map(|i| (i % 173) as u8).collect::<Vec<_>>();
        lay_out(&auto, &raw).unwrap();
        assert!(std::fs::metadata(&auto).unwrap().len() < raw.len() as u64 / 5);
        assert_eq!(read(&auto).unwrap(), raw);
        let kept = std::fs::read(&auto).unwrap();
        crate::fsutil::fail_next_write();
        assert!(lay_out(&auto, b"newer progress on a full card").is_err());
        assert_eq!(std::fs::read(&auto).unwrap(), kept, "a failed durable write cannot replace the previous moment");
        let old = legacy_path(&auto).unwrap();
        std::fs::remove_file(&auto).unwrap();
        std::fs::write(&old, &raw).unwrap();
        assert_eq!(read(&auto).unwrap(), raw, "an upgrade reads raw Auto too");
        let slot = d.join("Game.pstate");
        write(&slot, &raw).unwrap();
        assert_eq!(std::fs::read(&slot).unwrap(), raw, "manual slots remain readable by older players");
        let named = d.join("Game.pstate.auto.z.pstate");
        write(&named, &raw).unwrap();
        assert_eq!(std::fs::read(named).unwrap(), raw, "a game name containing the format suffix is still a raw manual slot");
    }

    #[test]
    fn damaged_or_truncated_moment_is_rejected_before_a_core_can_see_it() {
        let d = TestDir::new("state-codec-corrupt");
        let auto = d.join("Game.pstate.auto.z");
        let good = encode(&vec![41; 200_000]).unwrap();
        for cut in [0, 1, 7, 8, 16, 24, 31, 32, good.len() - 1] {
            std::fs::write(&auto, &good[..cut]).unwrap();
            assert!(read(&auto).is_err(), "cut at {cut}");
        }
        for at in [0, 7, 8, 15, 16, 23, 24, 28, 32, good.len() - 1] {
            let mut corrupt = good.clone(); corrupt[at] ^= 0x80;
            std::fs::write(&auto, &corrupt).unwrap();
            assert!(read(&auto).is_err(), "damage at {at}");
        }
        let mut extra = good.clone(); extra.push(1);
        std::fs::write(&auto, &extra).unwrap();
        assert!(read(&auto).is_err());
        let mut huge = good; huge[8..16].copy_from_slice(&u64::MAX.to_le_bytes());
        std::fs::write(&auto, huge).unwrap();
        assert!(read(&auto).is_err(), "bounded before allocating decoded size");
        let mut bomb = encode(&vec![0; 200_000]).unwrap();
        bomb[8..16].copy_from_slice(&1u64.to_le_bytes());
        std::fs::write(&auto, bomb).unwrap();
        assert!(read(&auto).is_err(), "inflate cannot exceed the declared decoded length");
    }

    /// Each kind of damage says what it is, and a wrong checksum is only that: no proof of whose file it is, so nothing that
    /// empties a file takes it (`fsutil::owned::Known`). The callers that pass errors on see what they always saw.
    #[test]
    fn every_kind_of_damage_has_its_own_error() {
        let d = TestDir::new("state-codec-errors");
        let auto = d.join("Game.pstate.auto.z");
        let good = encode(&(0..200_000u32).map(|i| (i * i % 251) as u8).collect::<Vec<_>>()).unwrap();
        let set = |at: usize, bytes: &[u8]| {
            let mut b = good.clone();
            b[at..at + bytes.len()].copy_from_slice(bytes);
            b
        };
        // Packed bytes that carry the right sum and don't unpack to what the header says.
        let packed_sum = |mut b: Vec<u8>| {
            let sum = crc32fast::hash(&b[HEADER..]).to_le_bytes();
            b[28..32].copy_from_slice(&sum);
            b
        };
        let mut garbage = good.clone();
        garbage[HEADER..].fill(0xff);
        let cases: Vec<(&str, Vec<u8>, &str)> = vec![
            ("empty", Vec::new(), "Unknown"),
            ("another format", b"\x89PNG\r\n\x1a\n and more".to_vec(), "Unknown"),
            ("a newer version", set(6, &[2]), "Unknown"),
            ("cut in the magic", good[..5].to_vec(), "Truncated"),
            ("cut in the header", good[..20].to_vec(), "Truncated"),
            ("cut at the end", good[..good.len() - 1].to_vec(), "Truncated"),
            ("larger than a moment may be", set(8, &(MAX_STATE as u64 + 1).to_le_bytes()), "TooLarge"),
            ("garbage with the right sum", packed_sum(garbage), "Inflate"),
            ("shorter than it says", set(8, &300_000u64.to_le_bytes()), "Inflate"),
            ("longer than it says", set(8, &1u64.to_le_bytes()), "Inflate"),
            ("a byte changed", set(good.len() - 1, &[good[good.len() - 1] ^ 1]), "Checksum"),
            ("the sum of the state", set(24, &[good[24] ^ 1]), "Checksum"),
            ("the sum of the packed bytes", set(28, &[good[28] ^ 1]), "Checksum"),
            ("something behind it", [good.as_slice(), b"x"].concat(), "Checksum"),
            ("a state of no length", set(8, &0u64.to_le_bytes()), "Checksum"),
        ];
        for (what, bytes, kind) in cases {
            let name = |e: &StateError| format!("{e:?}").split('(').next().unwrap().to_string();
            assert_eq!(name(&unpack_moment(&bytes).unwrap_err()), kind, "{what}");
            std::fs::write(&auto, &bytes).unwrap();
            assert_eq!(name(&read_moment(&auto).unwrap_err()), kind, "{what}, read");
            assert_eq!(read(&auto).unwrap_err().kind(), io::ErrorKind::InvalidData, "{what}");
            assert!(crate::fsutil::owned::Known::of(&bytes).is_err(), "{what}");
        }
        std::fs::remove_file(&auto).unwrap();
        assert!(matches!(read_moment(&auto), Err(StateError::Io(_))));
        assert_eq!(read(&auto).unwrap_err().kind(), io::ErrorKind::NotFound);
        std::fs::write(&auto, &good).unwrap();
        crate::fsutil::owned::Known::of(&good).unwrap();
        assert_eq!(read(&auto).unwrap(), read_moment(&auto).unwrap());
    }
}
