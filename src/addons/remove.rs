//! Taking files away: what an update left, what a stopped installation left, or all of it.
//!
//! The pointer always goes first. Files go only once both of its places no longer name them, and only if they prove to be
//! ours. A known name proves nothing, and neither does the folder a file lies in:
//!
//! | File | Proof |
//! |---|---|
//! | of a version, or unpacked | a manifest signed by us names it, and its bytes have that hash |
//! | `<name>.<32 hex>.part` | its bytes are the beginning of that file in the checked package |
//! | a download | its bytes are the beginning of the checked package, header included |
//! | in `channel/` | it is signed by us, or the pointer or a list signed by us names its hash |
//!
//! Everything else stays where it is and is counted, so that the player can be told. Nothing follows a link, and nothing goes
//! into another file system. Between the last look at a file and its removal somebody else could still put another one in
//! its place: Linux has no call that removes a name only while it stands for a certain file.

use super::catalog::{Package, MAX_SIG, POCKET_MEDIA};
use super::channel::saved_files;
use super::install::{hash_of, unpacked_limit};
use super::loader::{MANIFEST_FILE, SIGNATURE_FILE};
use super::proof::{Manifest, FILES, MAX_MANIFEST};
use super::state::{is_staging, is_token, read_pair, settled, Addons, Pointer, Trouble, CHANNEL, DOWNLOADS, LOCK, PLACES};
use super::transport::{copy_from_card, Part};
use crate::durable;
use crate::fsutil::dirfd::{DirEntryInfo, DirFd, EntryKind, FileId};
use crate::untar::package::{Bad, Package as Unpacker};
use std::ffi::OsStr;
use std::fs::File;
use std::io;
use std::os::unix::fs::FileExt;
use std::sync::atomic::AtomicBool;

/// It is removed for good: no damaged card brings it back.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Removed {
    /// Files that stayed because they don't prove to be ours.
    pub left: usize,
    /// [`Trouble::CheckCard`]: two folders stayed as they are.
    pub check_card: bool,
}

#[derive(Debug)]
pub enum NotRemoved {
    /// Nothing was deleted. Which state counts after a restart can be open, but either is whole.
    Nothing(Trouble),
    /// It won't start any more, but isn't gone yet. Removing it again goes on from here.
    Unfinished(io::Error),
}

pub(super) fn remove(addons: &Addons) -> Result<Removed, NotRemoved> {
    let nothing = NotRemoved::Nothing;
    let lock = addons.lock().map_err(nothing)?;
    if matches!(addons.view(), Err(Trouble::Repair)) {
        addons.repair(&lock).map_err(nothing)?;
    }
    let mut pointer = addons.change_only(&lock).map_err(nothing)?;
    let twin = pointer.twin;
    let state = &pointer.state;
    let mut gone: Vec<String> = state.removing.iter().chain(&state.staging).chain(&state.active).chain(&state.good).cloned().collect();
    if !twin {
        gone.append(&mut pointer.unnamed);
    }
    {
        let _changing = crate::store::change_guard();
        pointer.hold(|s| {
            (s.active, s.good, s.staging) = (None, None, None);
            // A version that doesn't fit is found again as one nobody names.
            gone.iter().for_each(|name| { s.remove_later(name.clone()); });
        }).map_err(|e| if e.places == 0 { NotRemoved::Nothing(Trouble::Card(e.error)) } else { NotRemoved::Unfinished(e.error) })?;
    }
    // From here on it is removed. What follows only frees the space.
    gone.retain(|name| !(twin && is_staging(name)));
    let rest = |pointer: &mut Pointer| -> io::Result<Removed> {
        delete(addons, &gone)?;
        if !twin {
            downloads(addons)?;
        }
        papers(addons, pointer)?;
        pointer.write(|s| s.removing.retain(|name| !gone.contains(name)))?;
        for name in [DOWNLOADS, POCKET_MEDIA] {
            match durable::remove_dir(&addons.root, name) {
                Err(e) if !matches!(e.raw_os_error(), Some(libc::ENOTEMPTY | libc::EEXIST | libc::ENOENT | libc::ENOTDIR | libc::EBUSY)) => return Err(e),
                _ => {}
            }
        }
        settled(&addons.root)?;
        Ok(Removed { left: count_left(addons)?, check_card: twin })
    };
    rest(&mut pointer).map_err(NotRemoved::Unfinished)
}

/// Deletes what the pointer has marked, what a stopped installation was unpacking, and versions nobody names. Returns how many
/// files had to stay. They are not looked at again until the add-on is removed.
pub(super) fn tidy(addons: &Addons, pointer: &mut Pointer) -> Result<usize, Trouble> {
    let unnamed = std::mem::take(&mut pointer.unnamed);
    if unnamed.is_empty() && pointer.state.staging.is_none() && pointer.state.removing.is_empty() {
        return Ok(0);
    }
    pointer.hold(|s| {
        let staging = s.staging.take();
        staging.into_iter().chain(unnamed).for_each(|name| { s.remove_later(name); });
    }).map_err(|e| Trouble::Card(e.error))?;
    let names = pointer.state.removing.clone();
    let left = delete(addons, &names)?;
    papers(addons, pointer)?;
    pointer.write(|s| s.removing.clear())?;
    Ok(left)
}

/// A manifest that vouches for files, as it was signed.
struct Paper {
    manifest: Manifest,
    raw: Vec<u8>,
}

/// Deletes the versions and unpacking folders with these names, as far as they prove to be ours.
fn delete(addons: &Addons, names: &[String]) -> io::Result<usize> {
    if names.is_empty() {
        return Ok(0);
    }
    let mut papers = second_copies(addons)?;
    let mut left = 0;
    for name in names.iter().filter(|n| is_staging(n)) {
        left += folder(addons, &addons.root, name, &mut papers)?;
    }
    settled(&addons.root)?;
    let Some(versions) = addons.folder_if_any(POCKET_MEDIA)? else { return Ok(left) };
    for sha256 in names.iter().filter(|n| !is_staging(n)) {
        // Its manifest names the folder. When the one inside is damaged, the second copy does.
        let inside = addons.generation(sha256)?.map(|g| super::state::folder_name(&g.manifest));
        let name = inside.or_else(|| papers.iter().find(|p| p.manifest.sha256 == *sha256).map(|p| super::state::folder_name(&p.manifest)));
        if let Some(name) = name {
            left += folder(addons, &versions, &name, &mut papers)?;
        }
    }
    settled(&versions)?;
    Ok(left)
}

/// A file that would be the beginning of `whole`, if the package says so.
struct Fragment {
    folder: DirFd,
    name: String,
    /// Its path in the package.
    whole: String,
    file: File,
    id: FileId,
}

/// Deletes one folder. Returns how many files are left in it.
fn folder(addons: &Addons, parent: &DirFd, name: &str, papers: &mut Vec<Paper>) -> io::Result<usize> {
    let folder = match parent.open_subdir(OsStr::new(name)) {
        Ok(folder) => folder,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(0),
        // Not a folder at all.
        Err(e) if matches!(e.raw_os_error(), Some(libc::ENOTDIR | libc::ELOOP)) => return Ok(1),
        Err(e) => return Err(e),
    };
    let device = parent.dir_id()?.dev;
    if folder.dir_id()?.dev != device {
        return Ok(1);
    }
    if let Some((raw, sig)) = read_pair(&folder, MANIFEST_FILE, SIGNATURE_FILE)? {
        papers.extend(Manifest::read(&raw, &sig, &addons.key).ok().map(|manifest| Paper { manifest, raw }));
    }
    let mut fragments = Vec::new();
    // The folder of the licences first: it has to be empty before this one can be.
    let entries = folder.read_all_entries()?;
    let texts = FILES.iter().find_map(|f| f.split_once('/')).map(|(sub, _)| sub);
    for entry in entries.iter().filter(|e| e.kind == EntryKind::Dir && e.dev == device) {
        if entry.name.to_str() != texts {
            continue;
        }
        let texts = folder.open_subdir(&entry.name)?;
        let prefix = format!("{}/", entry.name.to_string_lossy());
        for inner in texts.read_all_entries()? {
            judge(addons, &texts, &prefix, &inner, papers, &mut fragments)?;
        }
    }
    // The manifest and its signature last: while they are there, everything else can still be told.
    let (own, others): (Vec<_>, Vec<_>) = entries.iter().partition(|e| e.name == MANIFEST_FILE || e.name == SIGNATURE_FILE);
    for entry in others.into_iter().filter(|e| e.kind != EntryKind::Dir) {
        judge(addons, &folder, "", entry, papers, &mut fragments)?;
    }
    if !fragments.is_empty() {
        for fragment in proven(addons, fragments)? {
            unlink(&fragment.folder, &fragment.name, &fragment.id)?;
        }
    }
    for entry in own {
        judge(addons, &folder, "", entry, papers, &mut Vec::new())?;
    }
    if let Some(texts) = texts {
        if let Ok(inner) = folder.open_subdir(OsStr::new(texts)) {
            settled(&inner)?;
            remove_empty(&folder, texts)?;
        }
    }
    settled(&folder)?;
    let left = count(&folder)?;
    if left == 0 {
        remove_empty(parent, name)?;
    }
    Ok(left)
}

fn remove_empty(parent: &DirFd, name: &str) -> io::Result<()> {
    match durable::remove_dir(parent, name) {
        // Something is in it by now, or mounted on it.
        Err(e) if matches!(e.raw_os_error(), Some(libc::ENOTEMPTY | libc::EEXIST | libc::EBUSY)) => Ok(()),
        other => other,
    }
}

/// Deletes one file if a manifest proves that it is ours, or puts it with the fragments.
fn judge(addons: &Addons, folder: &DirFd, prefix: &str, entry: &DirEntryInfo, papers: &[Paper], fragments: &mut Vec<Fragment>) -> io::Result<()> {
    let Some(name) = entry.name.to_str().filter(|_| entry.kind == EntryKind::File) else { return Ok(()) };
    let path = format!("{prefix}{name}");
    let ours = |path: &str| path == MANIFEST_FILE || path == SIGNATURE_FILE || FILES.contains(&path);
    if ours(&path) {
        let (file, id) = folder.open_file_read(&entry.name)?;
        let proven = match path.as_str() {
            MANIFEST_FILE => id.size <= MAX_MANIFEST && { let bytes = all(&file, id.size)?; papers.iter().any(|p| p.raw == bytes) },
            SIGNATURE_FILE => id.size <= MAX_SIG && {
                let bytes = all(&file, id.size)?;
                papers.iter().any(|p| Manifest::read(&p.raw, &bytes, &addons.key).is_ok())
            },
            _ => {
                let mut signed = papers.iter().flat_map(|p| &p.manifest.files).filter(|f| f.name == path && f.size == id.size).peekable();
                signed.peek().is_some() && { let hash = hash_of(&file)?; signed.any(|f| f.sha256 == hash) }
            }
        };
        if proven {
            unlink(folder, name, &id)?;
        }
    } else if let Some((whole, token)) = path.strip_suffix(".part").and_then(|p| p.rsplit_once('.')) {
        if is_token(token) && ours(whole) {
            let (file, id) = folder.open_file_read(&entry.name)?;
            fragments.push(Fragment { folder: folder.try_clone()?, name: name.to_string(), whole: whole.to_string(), file, id });
        }
    }
    Ok(())
}

fn all(file: &File, size: u64) -> io::Result<Vec<u8>> {
    let mut bytes = vec![0; size as usize];
    file.read_exact_at(&mut bytes, 0)?;
    Ok(bytes)
}

/// The fragments whose every byte is the beginning of their file in a package that is still here, whole and checked.
fn proven(addons: &Addons, mut open: Vec<Fragment>) -> io::Result<Vec<Fragment>> {
    let mut out = Vec::new();
    for (package, file) in packages(addons)? {
        let mut from = match Unpacker::open(file, unpacked_limit(&package)) {
            Ok(from) => from,
            Err(Bad::Package) => continue,
            Err(Bad::Io(e)) => return Err(e),
        };
        loop {
            let (path, size) = match from.next() {
                Ok(Some(next)) => next,
                Ok(None) | Err(Bad::Package) => break,
                Err(Bad::Io(e)) => return Err(e),
            };
            let (mut same, others): (Vec<_>, Vec<_>) = open.into_iter().partition(|f| f.whole == path && f.id.size <= size);
            open = others;
            let (mut buf, mut at) = (vec![0; 64 << 10], 0u64);
            while same.iter().any(|f| at < f.id.size) {
                let n = match from.read(&mut buf) {
                    Ok(0) | Err(Bad::Package) => break,
                    Ok(n) => n,
                    Err(Bad::Io(e)) => return Err(e),
                };
                let mut still = Vec::new();
                for fragment in same {
                    let part = (fragment.id.size.saturating_sub(at)).min(n as u64) as usize;
                    if matches(&fragment.file, at, &buf[..part])? { still.push(fragment) } else { open.push(fragment) }
                }
                same = still;
                at += n as u64;
            }
            let (whole, cut): (Vec<_>, Vec<_>) = same.into_iter().partition(|f| at >= f.id.size);
            out.extend(whole);
            open.extend(cut);
        }
    }
    Ok(out)
}

/// Whether `file` has `bytes` at `at`. A file that is shorter by now doesn't.
fn matches(file: &File, at: u64, bytes: &[u8]) -> io::Result<bool> {
    let mut found = vec![0; bytes.len()];
    match file.read_exact_at(&mut found, at) {
        Ok(()) => Ok(found == bytes),
        Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => Ok(false),
        Err(e) => Err(e),
    }
}

/// Every package that lies complete in `dl/`, checked against a list signed by us and open at its first byte.
fn packages(addons: &Addons) -> io::Result<Vec<(Package, File)>> {
    let mut out: Vec<(Package, File)> = Vec::new();
    if addons.folder_if_any(DOWNLOADS)?.is_none() {
        return Ok(out);
    }
    let folder = addons.path.join(DOWNLOADS);
    for package in addons.lists()?.into_iter().flat_map(|l| l.list.packages) {
        if out.iter().any(|(p, _)| p.sha256 == package.sha256) {
            continue;
        }
        // With no place to copy from this only looks for what is there already.
        if let Ok(file) = copy_from_card(&package, &[], &folder, &AtomicBool::new(false), &|_| {}) {
            out.push((package, file));
        }
    }
    Ok(out)
}

/// Deletes the downloads that are the beginning of a checked package, or all of it. The complete ones go last: without one the
/// others prove nothing.
pub(super) fn downloads(addons: &Addons) -> io::Result<()> {
    let Some(folder) = addons.folder_if_any(DOWNLOADS)? else { return Ok(()) };
    for (package, whole) in packages(addons)? {
        let mut parts = Vec::new();
        for entry in folder.read_all_entries()?.into_iter().filter(|e| e.kind == EntryKind::File) {
            let Some(name) = entry.name.to_str().filter(|n| is_part_of(n, &package.sha256)) else { continue };
            if entry.size > Part::HEADER + package.size {
                continue;
            }
            let (file, id) = folder.open_file_read(&entry.name)?;
            let (mut buf, mut at, mut same) = (vec![0; 256 << 10], 0, true);
            while same && at < id.size {
                let n = buf.len().min((id.size - at) as usize);
                whole.read_exact_at(&mut buf[..n], at)?;
                same = matches(&file, at, &buf[..n])?;
                at += n as u64;
            }
            // A header cut short says nothing about whose file it is.
            if same && id.size >= Part::HEADER {
                parts.push((name.to_string(), id));
            }
        }
        parts.sort_by_key(|(_, id)| id.size);
        for (name, id) in parts {
            unlink(&folder, &name, &id)?;
            settled(&folder)?;
        }
    }
    Ok(())
}

/// `<sha256>.part` or `<sha256>.<number>.part`.
fn is_part_of(name: &str, sha256: &str) -> bool {
    let middle = name.strip_prefix(sha256).and_then(|n| n.strip_suffix(".part"));
    middle.is_some_and(|m| m.is_empty() || m.strip_prefix('.').is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit())))
}

/// The second copies of manifests in `channel/`.
fn second_copies(addons: &Addons) -> io::Result<Vec<Paper>> {
    let mut out = Vec::new();
    let Some(channel) = addons.folder_if_any(CHANNEL)? else { return Ok(out) };
    for entry in channel.read_all_entries()?.iter().filter(|e| e.kind == EntryKind::File) {
        let Some(stem) = entry.name.to_str().and_then(|n| n.strip_suffix(".manifest")) else { continue };
        if let Some((raw, sig)) = read_pair(&channel, &format!("{stem}.manifest"), &format!("{stem}.sig"))? {
            out.extend(Manifest::read(&raw, &sig, &addons.key).ok().map(|manifest| Paper { manifest, raw }));
        }
    }
    Ok(out)
}

/// Deletes the second copies of manifests that belong to no version any more, and the lists older than the one that counts.
/// That one names every version the older ones block.
fn papers(addons: &Addons, pointer: &Pointer) -> io::Result<()> {
    let Some(channel) = addons.folder_if_any(CHANNEL)? else { return Ok(()) };
    let (state, lists) = (&pointer.state, saved_files(&channel, &addons.key)?);
    // The signature goes first, for good. A manifest without it is still ours when the pointer or a signed list names its hash.
    let named = |sha256: &String| {
        state.removing.contains(sha256) || lists.iter().any(|l| l.list.list.packages.iter().any(|p| p.manifest_sha256 == *sha256))
    };
    for entry in channel.read_all_entries()?.iter().filter(|e| e.kind == EntryKind::File && e.size <= MAX_MANIFEST) {
        let Some(stem) = entry.name.to_str().and_then(|n| n.strip_suffix(".manifest")) else { continue };
        let (file, id) = channel.open_file_read(&entry.name)?;
        let raw = all(&file, id.size)?;
        let sha256 = durable::sha256_hex(&raw);
        if state.names(&sha256) {
            continue;
        }
        let sig = format!("{stem}.sig");
        // Looked at before it is read, so that one put in its place since then stays.
        let sig_id = channel.stat_entry(OsStr::new(&sig)).ok().map(|s| FileId::from_stat(&s));
        let signed = read_pair(&channel, &format!("{stem}.manifest"), &sig)?.is_some_and(|(_, sig)| Manifest::read(&raw, &sig, &addons.key).is_ok());
        if let Some(sig_id) = sig_id.filter(|_| signed) {
            unlink(&channel, &sig, &sig_id)?;
            settled(&channel)?;
        }
        if signed || named(&sha256) {
            unlink(&channel, &format!("{stem}.manifest"), &id)?;
            settled(&channel)?;
        }
    }
    if lists.iter().any(|l| l.list.list.sha256 == state.channel.list_sha256) {
        // Exactly the two files that were read. Under the name such a list should have there can be somebody else's by now.
        for old in lists.iter().filter(|l| l.list.list.serial < state.channel.serial) {
            for (name, id) in [&old.sig, &old.json] {
                unlink(&channel, name, id)?;
                settled(&channel)?;
            }
        }
    }
    Ok(())
}

/// Takes a name away if it still stands for exactly the file that was checked.
fn unlink(folder: &DirFd, name: &str, checked: &FileId) -> io::Result<()> {
    if FileId::from_stat(&folder.stat_entry(OsStr::new(name))?) == *checked {
        durable::remove(folder, name)?;
    }
    Ok(())
}

/// The files in a folder, further down too. What another file system has mounted there counts as one.
fn count(folder: &DirFd) -> io::Result<usize> {
    let device = folder.dir_id()?.dev;
    let mut files = 0;
    for entry in folder.read_all_entries()? {
        files += if entry.kind == EntryKind::Dir && entry.dev == device { count(&folder.open_subdir(&entry.name)?)? } else { 1 };
    }
    Ok(files)
}

/// What is still in the add-ons' folder besides what has to stay: the lock, the two places and the list that counts.
fn count_left(addons: &Addons) -> io::Result<usize> {
    let mut left = count(&addons.root)?;
    for name in PLACES.into_iter().chain([LOCK]) {
        left -= usize::from(addons.root.stat_entry(OsStr::new(name)).is_ok());
    }
    if let Some(channel) = addons.folder_if_any(CHANNEL)? {
        left -= 2 * saved_files(&channel, &addons.key)?.len();
    }
    Ok(left)
}
