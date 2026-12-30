//! What is installed: the pointer in `<data>/addons`, and the folders it names.
//!
//! The pointer names versions by the full hash of their signed manifest. `active` is the one that starts, `good` the last one
//! that has really played something. It stands in two places (`durable::TwoSlots`), because on FAT a rename is no safe switch.
//! It can only choose between versions that vouch for themselves, never allow one: before anything of a version is used, its
//! own manifest is read from its folder and has to be exactly the one the pointer names ([`Addons::generation`]).
//!
//! What can't be read is never taken for empty. Then nothing starts, nothing is written and nothing tidied up until the
//! player asks for a repair ([`Addons::repair`]).

use super::catalog::{Invalid, Json, SignedList, MAX_SIG, POCKET_MEDIA};
use super::channel::{self, ChannelState, Keep, Known, Refusal, Slot};
use super::loader::{MANIFEST_FILE, SIGNATURE_FILE};
use super::proof::{Manifest, MAX_MANIFEST};
use crate::durable::{self, sync_dir, Change, Found, HoldError, SlotError, SlotWriter, TwoSlots};
use crate::fsutil::dirfd::{DirFd, EntryKind, FileLock};
use serde::Serialize;
use std::collections::BTreeSet;
use std::ffi::OsStr;
use std::io;
use std::path::{Path, PathBuf};

pub(super) const FOLDER: &str = "addons";
pub(super) const CHANNEL: &str = "channel";
pub(super) const DOWNLOADS: &str = "dl";
pub(super) const LOCK: &str = "lock";
pub(super) const PLACES: [&str; 2] = ["state-a.json", "state-b.json"];
const PLACE_SIZE: usize = 16 << 10;
const NEW: &str = ".new-";
const MAX_BAD: usize = 4;
pub(super) const MAX_REMOVING: usize = 8;

/// What one of the two places says.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct State {
    /// The version that starts.
    pub active: Option<String>,
    /// The last one that has played something. Confirmed is a version when both are the same.
    pub good: Option<String>,
    /// Versions that failed their self test here, the latest last.
    pub bad: Vec<String>,
    /// The folder a package is being unpacked into.
    pub staging: Option<String>,
    /// Versions and unpacking folders whose files are still to be deleted.
    pub removing: Vec<String>,
    #[serde(flatten)]
    pub channel: ChannelState,
}

impl State {
    fn read(raw: &[u8]) -> Result<State, Invalid> {
        let doc = Json::read(raw)?;
        let [active, good, bad, staging, removing, _, _, _] =
            doc.fields(["active", "good", "bad", "staging", "removing", "serial", "list_sha256", "revoked"])?;
        let version = |v: &Json| if *v == Json::Null { Ok(None) } else { v.sha256().map(Some) };
        let wrong = Invalid::Content(super::catalog::Rule::State);
        let state = State {
            active: version(active)?,
            good: version(good)?,
            bad: bad.list()?.iter().map(Json::sha256).collect::<Result<_, _>>()?,
            staging: if *staging == Json::Null { None } else { Some(staging.text()?.to_string()) },
            removing: removing.list()?.iter().map(|v| v.text().map(str::to_string)).collect::<Result<_, _>>()?,
            channel: ChannelState::read(raw)?,
        };
        let known = |name: &String| is_staging(name) || super::catalog::is_sha256(name);
        let fits = state.bad.len() <= MAX_BAD && state.removing.len() <= MAX_REMOVING
            && state.staging.as_ref().is_none_or(|s| is_staging(s)) && state.removing.iter().all(known);
        if fits { Ok(state) } else { Err(wrong) }
    }

    fn bytes(&self) -> Vec<u8> {
        serde_json::to_vec(self).expect("strings and numbers only")
    }

    pub(super) fn names(&self, sha256: &str) -> bool {
        [&self.active, &self.good].into_iter().flatten().any(|v| v == sha256)
    }

    /// Marks something for deletion. False: the list is full.
    pub(super) fn remove_later(&mut self, name: String) -> bool {
        if !self.removing.contains(&name) {
            if self.removing.len() == MAX_REMOVING {
                return false;
            }
            self.removing.push(name);
        }
        true
    }

    /// `active` becomes this version. What nothing names any more is marked for deletion.
    pub(super) fn activate(&mut self, sha256: &str) -> bool {
        let before = self.active.replace(sha256.to_string());
        self.removing.retain(|r| r != sha256);
        self.bad.retain(|b| b != sha256);
        before.filter(|b| !self.names(b)).is_none_or(|b| self.remove_later(b))
    }

    pub(super) fn failed_here(&mut self, sha256: &str) {
        self.bad.retain(|b| b != sha256);
        self.bad.push(sha256.to_string());
        let over = self.bad.len().saturating_sub(MAX_BAD);
        self.bad.drain(..over);
    }
}

/// An unpacking folder's name.
pub(super) fn is_staging(name: &str) -> bool {
    name.strip_prefix(NEW).is_some_and(is_token)
}

/// 32 small hex digits.
pub(super) fn is_token(text: &str) -> bool {
    text.len() == 32 && text.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

pub(super) fn token() -> io::Result<String> {
    let mut bytes = [0u8; 16];
    io::Read::read_exact(&mut std::fs::File::open("/dev/urandom")?, &mut bytes)?;
    Ok(durable::hex(&bytes))
}

pub(super) fn new_staging() -> io::Result<String> {
    Ok(format!("{NEW}{}", token()?))
}

/// The folder of a version. The short hash only helps to find it; the manifest inside says which one it is.
pub(super) fn folder_name(manifest: &Manifest) -> String {
    format!("{}-{}", manifest.version, &manifest.sha256[..16])
}

/// Whether a folder in `pocket-media/` has a version's name, and is this one's if a hash is given.
fn is_folder_name(name: &str, sha256: Option<&str>) -> bool {
    name.rsplit_once('-').is_some_and(|(version, short)| {
        super::catalog::Version::parse(version).is_some()
            && short.len() == 16
            && short.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
            && sha256.is_none_or(|sha256| sha256.starts_with(short))
    })
}

/// Why nothing can be started, installed or removed right now.
#[derive(Debug)]
pub enum Trouble {
    /// The pointer is lost or in doubt. Only [`Addons::repair`] goes on from here.
    Repair,
    /// An unpacking folder and a version nobody names look like the same folder under two names, as a power cut in a rename can
    /// leave it on FAT. Deleting one could take the other with it, so neither is touched.
    CheckCard,
    /// Another one of our programs is changing the add-ons.
    Busy,
    /// The card gave an error.
    Card(io::Error),
}

impl From<io::Error> for Trouble {
    fn from(e: io::Error) -> Trouble {
        if e.kind() == io::ErrorKind::WouldBlock { Trouble::Busy } else { Trouble::Card(e) }
    }
}

/// A version's folder, with the manifest that was checked when it was opened.
pub struct Generation {
    pub folder: DirFd,
    pub manifest: Manifest,
}

/// What the pointer says, read without changing anything.
pub struct View {
    pub state: State,
    pub known: Known,
}

/// The add-ons' folder on the card.
pub struct Addons {
    pub(super) path: PathBuf,
    pub(super) root: DirFd,
    slots: TwoSlots,
    pub(super) key: [u8; 32],
}

impl Addons {
    /// The folder below `data`. None: there never was one, so nothing is installed. Makes nothing.
    pub fn open(data: &Path) -> io::Result<Option<Addons>> {
        Addons::open_with(data, &crate::signed_data::PUBLIC_KEY)
    }

    pub(super) fn open_with(data: &Path, key: &[u8; 32]) -> io::Result<Option<Addons>> {
        let path = data.join(FOLDER);
        match DirFd::open_root_no_follow(&path) {
            Ok(root) => Addons::new(path, root, key).map(Some),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e),
        }
    }

    /// The folder with everything a first installation needs. All of it is on the card before anything is written into it.
    pub(super) fn create(data: &Path, key: &[u8; 32]) -> io::Result<Addons> {
        let path = data.join(FOLDER);
        let root = durable::ensure_path(&path, Some(&path.join(PLACES[0])))?;
        for name in [CHANNEL, DOWNLOADS, POCKET_MEDIA] {
            match durable::make_dir(&root, name) {
                Ok((_, synced)) => synced.proof()?,
                // Whoever made it may have been stopped before its name was on the card. The writer syncs the names here.
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
                Err(e) => return Err(e),
            }
        }
        Addons::new(path, root, key)
    }

    fn new(path: PathBuf, root: DirFd, key: &[u8; 32]) -> io::Result<Addons> {
        let slots = TwoSlots::new(root.try_clone()?, PLACES, PLACE_SIZE);
        Ok(Addons { path, root, slots, key: *key })
    }

    /// One writer at a time, in any process.
    pub(super) fn lock(&self) -> Result<FileLock, Trouble> {
        Ok(self.root.try_flock_exclusive(OsStr::new(LOCK))?)
    }

    pub(super) fn folder(&self, name: &str) -> io::Result<DirFd> {
        let folder = self.root.open_subdir(OsStr::new(name))?;
        // Another file system mounted there is none of our doing.
        if folder.dir_id()?.dev != self.root.dir_id()?.dev {
            return Err(io::Error::from_raw_os_error(libc::EXDEV));
        }
        Ok(folder)
    }

    /// [`Addons::folder`], or None when it isn't there.
    pub(super) fn folder_if_any(&self, name: &str) -> io::Result<Option<DirFd>> {
        match self.folder(name) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
            other => other.map(Some),
        }
    }

    pub(super) fn lists(&self) -> io::Result<Vec<SignedList>> {
        match self.folder_if_any(CHANNEL)? {
            Some(folder) => channel::saved_lists(&folder, &self.key),
            None => Ok(Vec::new()),
        }
    }

    /// What the pointer says. [`Trouble::Repair`] when that can't be told for sure.
    pub fn view(&self) -> Result<View, Trouble> {
        let read = |slot: &durable::Slot| match &slot.body {
            None => Ok((None, Slot::Empty)),
            Some(body) => State::read(body).map(|s| (Some(s.clone()), Slot::Good(s.channel))).map_err(|_| Trouble::Repair),
        };
        let (state, slots) = match self.slots.look() {
            Found::Unclear(_) => return Err(Trouble::Repair),
            Found::Blank => (None, [Slot::Empty, Slot::Empty]),
            Found::Both { newer, older } => {
                let ((state, a), (_, b)) = (read(&newer)?, read(&older)?);
                (state, [a, b])
            }
            Found::One(slot) => {
                let (state, slot) = read(&slot)?;
                (state, [slot, Slot::Damaged])
            }
        };
        let (state, slots) = match state {
            Some(state) => (state, slots),
            // Never written, and yet there is a version: that is a loss, not a beginning. A list alone may come from a first
            // installation that was stopped, and counts beside the places anyway. So may a damaged place beside one that was
            // never written: that was the first value of all.
            None if !self.version_folders()?.is_empty() => return Err(Trouble::Repair),
            None => (State::default(), [Slot::Empty, Slot::Empty]),
        };
        Ok(View { state, known: Known::new(slots, self.lists()) })
    }

    /// The names of all folders that look like a version's.
    fn version_folders(&self) -> io::Result<Vec<String>> {
        let Some(folder) = self.folder_if_any(POCKET_MEDIA)? else { return Ok(Vec::new()) };
        let dirs = folder.read_all_entries()?.into_iter().filter(|e| e.kind == EntryKind::Dir);
        Ok(dirs.filter_map(|e| e.name.into_string().ok()).filter(|n| is_folder_name(n, None)).collect())
    }

    /// The version with exactly this manifest, if its folder has it, signed by us. An error is one of the card.
    pub(super) fn generation(&self, sha256: &str) -> io::Result<Option<Generation>> {
        let Some(folder) = self.folder_if_any(POCKET_MEDIA)? else { return Ok(None) };
        let device = folder.dir_id()?.dev;
        for name in self.version_folders()?.iter().filter(|n| is_folder_name(n, Some(sha256))) {
            let folder = folder.open_subdir(OsStr::new(name))?;
            if folder.dir_id()?.dev != device {
                continue;
            }
            let Some((raw, sig)) = read_pair(&folder, MANIFEST_FILE, SIGNATURE_FILE)? else { continue };
            match Manifest::read(&raw, &sig, &self.key) {
                Ok(manifest) if manifest.sha256 == sha256 && *name == folder_name(&manifest) => {
                    return Ok(Some(Generation { folder, manifest }));
                }
                _ => {}
            }
        }
        Ok(None)
    }

    /// Versions on the card that no place names, left by an installation that was stopped before the switch. One whose manifest
    /// can't be read is passed over. And whether one of them looks like an unpacking folder ([`Trouble::CheckCard`]).
    fn unnamed(&self, places: &[State]) -> io::Result<(Vec<String>, bool)> {
        let (mut out, mut twin) = (Vec::new(), false);
        let Some(folder) = self.folder_if_any(POCKET_MEDIA)? else { return Ok((out, twin)) };
        let named = |sha256: &str| places.iter().any(|s| s.names(sha256) || s.removing.iter().any(|r| r == sha256));
        let staging: BTreeSet<&String> = places.iter().flat_map(|s| s.staging.iter().chain(&s.removing)).filter(|n| is_staging(n)).collect();
        let mut unpacking = Vec::new();
        for name in staging {
            unpacking.extend(self.folder_if_any(name)?);
        }
        for name in self.version_folders()? {
            let version = folder.open_subdir(OsStr::new(&name))?;
            let sha256 = match read_pair(&version, MANIFEST_FILE, SIGNATURE_FILE)? {
                Some((raw, sig)) => Manifest::read(&raw, &sig, &self.key).ok().filter(|m| folder_name(m) == name).map(|m| m.sha256),
                None => None,
            };
            if sha256.as_deref().is_some_and(named) {
                continue;
            }
            // Two names for one folder list the same files, whatever they are.
            for other in &unpacking {
                twin |= listing(&version)? == listing(other)?;
            }
            out.extend(sha256);
        }
        Ok((out, twin))
    }

    /// The one way to change the pointer, under the lock.
    pub(super) fn change<'l>(&'l self, lock: &'l FileLock) -> Result<Pointer<'l>, Trouble> {
        let pointer = self.change_only(lock)?;
        if pointer.twin { Err(Trouble::CheckCard) } else { Ok(pointer) }
    }

    /// [`Addons::change`] also while the card needs a check ([`Pointer::twin`]), for the pointer alone.
    pub(super) fn change_only<'l>(&'l self, lock: &'l FileLock) -> Result<Pointer<'l>, Trouble> {
        let View { state, known } = self.view()?;
        let mut places = vec![state.clone()];
        if let Found::Both { older, .. } = self.slots.look() {
            places.extend(older.body.and_then(|b| State::read(&b).ok()));
        }
        let (unnamed, twin) = self.unnamed(&places)?;
        let writer = self.slots.writer(lock).map_err(|e| match e {
            SlotError::Unclear(_) => Trouble::Repair,
            SlotError::Io(e) => Trouble::Card(e),
        })?;
        Ok(Pointer { addons: self, writer, state, known, unnamed, twin, not_saved: None })
    }

    /// A new beginning after [`Trouble::Repair`], because the player asked for it. Nothing is active any more. Every blocked
    /// version that any place or signed list still names stays blocked, and the old versions' files are marked for deletion.
    pub(super) fn repair(&self, lock: &FileLock) -> Result<(), Trouble> {
        let lists = self.lists()?;
        let places: Vec<State> = self.slots.readable().iter().filter_map(|s| State::read(s.body.as_deref()?).ok()).collect();
        let mut state = State::default();
        let seen = places.iter().map(|s| s.channel.clone()).chain(lists.iter().map(|l| ChannelState {
            serial: l.list.serial,
            list_sha256: l.list.sha256.clone(),
            revoked: l.list.revoked.clone(),
        }));
        for channel in seen {
            let revoked = &state.channel.revoked | &channel.revoked;
            if channel.serial > state.channel.serial {
                state.channel = channel;
            }
            state.channel.revoked = revoked;
        }
        for place in places {
            let old = place.active.into_iter().chain(place.good).chain(place.staging).chain(place.removing);
            // What doesn't fit is found again as a version nobody names.
            old.for_each(|name| { state.remove_later(name); });
        }
        self.slots.start_over(lock, &state.bytes()).map_err(|e| Trouble::Card(e.error))
    }
}

/// Two files that belong together. None: one is missing or far too long.
pub(super) fn read_pair(folder: &DirFd, manifest: &str, sig: &str) -> io::Result<Option<(Vec<u8>, Vec<u8>)>> {
    let read = |name, max| match durable::read(folder, name, max) {
        Ok(bytes) => Ok(Some(bytes)),
        // Not a plain file, or longer than any of ours.
        Err(e) if matches!(e.kind(), io::ErrorKind::NotFound | io::ErrorKind::InvalidData | io::ErrorKind::InvalidInput) => Ok(None),
        Err(e) if e.raw_os_error() == Some(libc::ELOOP) => Ok(None),
        Err(e) => Err(e),
    };
    Ok(read(manifest, MAX_MANIFEST)?.zip(read(sig, MAX_SIG)?))
}

fn listing(folder: &DirFd) -> io::Result<Vec<(std::ffi::OsString, u64)>> {
    let size = |e: &crate::fsutil::dirfd::DirEntryInfo| if e.kind == EntryKind::File { e.size } else { 0 };
    Ok(folder.read_all_entries()?.into_iter().map(|e| { let size = size(&e); (e.name, size) }).collect())
}

/// The pointer in the hand of its one writer. `state` is what counts, and changes only when the card has taken it.
pub(super) struct Pointer<'l> {
    addons: &'l Addons,
    writer: SlotWriter<'l>,
    pub state: State,
    pub known: Known,
    /// Versions on the card that no place names.
    pub unnamed: Vec<String>,
    /// See [`Trouble::CheckCard`].
    pub twin: bool,
    /// Why the card didn't take a list ([`Refusal::NotSaved`]).
    pub not_saved: Option<io::Error>,
}

impl Pointer<'_> {
    /// Writes the changed state into one place. After an error it is open which state counts, but both are whole, and this
    /// writer writes no more.
    pub fn write(&mut self, change: impl FnOnce(&mut State)) -> io::Result<()> {
        let mut state = self.state.clone();
        change(&mut state);
        if state != self.state {
            self.writer.write(&state.bytes())?;
            self.state = state;
        }
        Ok(())
    }

    /// Writes the changed state into both places. From then on no single damaged place brings back what was before, and the
    /// files of what they no longer name may go.
    pub fn hold(&mut self, change: impl FnOnce(&mut State)) -> Result<(), HoldError> {
        let mut state = self.state.clone();
        change(&mut state);
        self.writer.hold(&state.bytes())?;
        self.state = state;
        Ok(())
    }
}

impl Pointer<'_> {
    /// [`Keep`] has no room for the reason, and the player should hear of a full card.
    fn noted(&mut self, saved: io::Result<()>) -> io::Result<()> {
        saved.map_err(|e| { let kind = e.kind(); self.not_saved = Some(e); kind.into() })
    }
}

impl Keep for Pointer<'_> {
    fn save_list(&mut self, list: &SignedList) -> io::Result<()> {
        let stem = channel::stem(&list.list);
        let saved = self.addons.folder(CHANNEL).and_then(|folder| {
            keep(&folder, &format!("{stem}.json"), &list.raw)?;
            keep(&folder, &format!("{stem}.sig"), &list.sig)
        });
        self.noted(saved)
    }

    fn save_state(&mut self, channel: &ChannelState) -> io::Result<()> {
        let saved = self.hold(|s| s.channel = channel.clone()).map_err(|e| e.error);
        self.noted(saved)
    }
}

/// `bytes` under `name`, on the card for good. The names here say what is in the file, so one with other bytes is damaged.
pub(super) fn keep(folder: &DirFd, name: &str, bytes: &[u8]) -> io::Result<()> {
    match durable::read(folder, name, bytes.len() as u64) {
        // Whoever wrote it may have been stopped before it was on the card. Reading it back would not tell.
        Ok(_) => durable::replace(folder, name, bytes)?.proof(),
        Err(e) if e.kind() == io::ErrorKind::NotFound => durable::create_new(folder, name, bytes)?.1.proof(),
        Err(e) if e.kind() == io::ErrorKind::InvalidData => durable::replace(folder, name, bytes)?.proof(),
        Err(e) => Err(e),
    }
}

/// What a refused list or version means here.
pub(super) fn refused(refusal: Refusal) -> Option<Trouble> {
    (refusal == Refusal::Repair).then_some(Trouble::Repair)
}

/// The names in a folder on the card for good, after some were taken out.
pub(super) fn settled(folder: &DirFd) -> io::Result<()> {
    sync_dir(folder, Change::Same)?.proof()
}
