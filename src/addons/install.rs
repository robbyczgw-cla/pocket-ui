//! Installing, updating, starting and going back.
//!
//! The switch from one version to the next is a single write of the pointer ([`super::state`]), and it comes last: the package
//! is unpacked beside everything else, brought to the card, moved to its final name, read again there and has to play its
//! own clip in the jailed worker. Whatever stops that on the way leaves the version before untouched.
//!
//! A new version is on trial until it has really played something ([`Here::confirm`]). Until then the last one that did
//! stays on the card, however many updates come in between, and [`Here::check_again`] goes back to it.

use super::catalog::{Package, SignedList, Unfit, Version, POCKET_MEDIA};
use super::channel::{Admitted, Known, Refusal};
use super::loader::{self, Engine, NoStart, MANIFEST_FILE, SIGNATURE_FILE};
use super::proof::{Manifest, FILES, MAX_MANIFEST};
use super::remove;
use super::state::{self, Addons, Generation, Pointer, Trouble, CHANNEL, DOWNLOADS};
use super::transport::Failure;
use crate::durable::{self, sync_dir, sync_moved_dir, Change};
use crate::fsutil::dirfd::{drop_page_cache, DirFd};
use crate::pocket_media_worker::seal::{read_proof, SealError};
use crate::pocket_media_worker::selftest::{run_selftest, Expected, Failed};
use crate::pocket_media_worker::worker::Error as WorkerError;
use crate::pocket_media_worker::{jail, Role, Start};
use crate::signed_data::sha256_hex;
use crate::untar::package::{limit, Bad, Package as Unpacker};
use crate::web::files::{reserve_dir, reserved, Reservation, RESERVE};
use sha2::{Digest, Sha256};
use std::ffi::OsStr;
use std::fs::File;
use std::io::{self, Read};
use std::os::fd::AsFd;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

/// A session has to have played this long before its version counts as good.
pub const TRIAL: Duration = Duration::from_secs(10);

/// Files are written in pieces of this size, each on the card before the next.
const PIECE: usize = 1 << 20;

/// Why it didn't work. Except for [`Fail::Card`] at the switch itself, what was installed before is as it was.
#[derive(Debug)]
pub enum Fail {
    Trouble(Trouble),
    /// The list may not follow what this card has seen, or the version is blocked.
    Refused(Refusal),
    /// The list has nothing for this app on this system.
    Unfit(Unfit),
    /// Not begun: it takes `need` bytes, with what always stays free on the card, and there are `free`. None: that can't be told.
    NoSpace { need: u64, free: Option<u64> },
    /// The card got full on the way.
    Full,
    Download(Failure),
    /// The package isn't what the list says.
    Damaged,
    /// It is what we signed, but doesn't play its own clip here.
    SelfTest(String),
    /// The self test couldn't run. That says nothing about the add-on.
    NoSelfTest(String),
    /// This card or kernel can't say whether something has reached it.
    UnsafeCard,
    Card(io::Error),
    Stopped,
    NotInstalled,
}

impl From<Trouble> for Fail {
    fn from(trouble: Trouble) -> Fail {
        match trouble {
            Trouble::Card(e) => e.into(),
            other => Fail::Trouble(other),
        }
    }
}

impl From<io::Error> for Fail {
    fn from(e: io::Error) -> Fail {
        if matches!(e.raw_os_error(), Some(libc::ENOSPC | libc::EDQUOT)) {
            return Fail::Full;
        }
        match e.get_ref().and_then(|e| e.downcast_ref()) {
            Some(durable::Refused::ProvesNothing) => Fail::UnsafeCard,
            _ => Fail::Card(e),
        }
    }
}

impl From<Refusal> for Fail {
    fn from(refusal: Refusal) -> Fail {
        state::refused(refusal).map_or(Fail::Refused(refusal), Fail::Trouble)
    }
}

/// What a version showed when it was looked at in full.
enum Unproven {
    /// A file is missing or has other bytes than were signed.
    Damaged,
    /// Every byte is right, but the clip doesn't play.
    Failed(String),
    Refused(Refusal),
    Unfit(Unfit),
    /// It couldn't be tried.
    NotTried(String),
    Card(io::Error),
}

impl From<io::Error> for Unproven {
    fn from(e: io::Error) -> Unproven {
        Unproven::Card(e)
    }
}

impl From<NoStart> for Unproven {
    fn from(why: NoStart) -> Unproven {
        match why {
            NoStart::Card(e) | NoStart::File(_, SealError::Io(e)) => Unproven::Card(e),
            NoStart::Manifest(_) | NoStart::File(..) => Unproven::Damaged,
            NoStart::Channel(refusal) => Unproven::Refused(refusal),
            NoStart::Unfit(unfit) => Unproven::Unfit(unfit),
            NoStart::Program(e) => Unproven::NotTried(e.to_string()),
        }
    }
}

impl From<Failed> for Unproven {
    fn from(why: Failed) -> Unproven {
        let text = format!("{why:?}");
        match why {
            // The system didn't let the worker get as far as the engine.
            Failed::Worker(WorkerError::Start(_) | WorkerError::Open(_)) => Unproven::NotTried(text),
            Failed::Worker(WorkerError::Jail(failure))
                if !matches!(failure.step, jail::Step::Proof | jail::Step::Engine | jail::Step::Load | jail::Step::Warm | jail::Step::Interface) =>
            {
                Unproven::NotTried(text)
            }
            _ => Unproven::Failed(text),
        }
    }
}

impl From<Unproven> for Fail {
    fn from(why: Unproven) -> Fail {
        match why {
            Unproven::Damaged => Fail::Damaged,
            Unproven::Failed(text) => Fail::SelfTest(text),
            Unproven::Refused(refusal) => refusal.into(),
            Unproven::Unfit(unfit) => Fail::Unfit(unfit),
            Unproven::NotTried(text) => Fail::NoSelfTest(text),
            Unproven::Card(e) => e.into(),
        }
    }
}

/// Whether the version with this manifest hash may start, as the card says it now.
pub fn may_start(data: &Path, key: &[u8; 32], sha256: &str) -> Result<(), Fail> {
    let addons = Addons::open_with(data, key)?.ok_or(Fail::NotInstalled)?;
    Ok(addons.view()?.known.may_start(sha256)?)
}

/// The engine of the installed version for one session, and which version that is.
pub struct Session {
    engine: Engine,
    sha256: String,
    data: PathBuf,
    key: [u8; 32],
}

impl Session {
    /// A worker for `media`. The card is asked every time: a list that came during the session may have blocked its version.
    pub fn worker<'a>(&'a self, role: Role, media: &'a File) -> Result<Start<'a>, Fail> {
        may_start(&self.data, &self.key, &self.sha256)?;
        Ok(self.engine.worker(role, media))
    }

    /// The full hash of its manifest.
    pub fn version(&self) -> &str {
        &self.sha256
    }
}

/// What came of [`Here::install`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Installed {
    New,
    /// This version was there already, whole.
    Already,
}

/// What the pointer names, for the page that shows it. Nothing is hashed for this.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum There {
    Nothing,
    /// It was being removed, and some of it is still there.
    Unfinished,
    Installed(Own),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Own {
    /// None: its folder is gone or not the one that was signed, so only a repair helps.
    pub version: Option<Version>,
    /// The size of its files together.
    pub size: u64,
    /// The full hash of its manifest.
    pub sha256: String,
    /// It failed its own clip here, and there was no version to go back to.
    pub failed: bool,
    pub blocked: bool,
    /// It has not proven itself yet, and the last version that did is still there.
    pub before: bool,
}

impl Own {
    /// Whether it can only be installed again.
    pub fn broken(&self) -> bool {
        self.version.is_none() || self.failed
    }
}

/// What came of [`Here::check_again`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Checked {
    /// The add-on is all right, so what went wrong is open.
    Fine,
    /// It isn't. The last good version is active again.
    WentBack,
}

/// Fetches a package into the folder and gives it back checked, at its first byte: [`super::transport::download`] or
/// [`super::transport::copy_from_card`].
pub type Fetch<'a> = dyn FnMut(&Package, &Path) -> Result<File, Failure> + 'a;
type Load<'a> = Box<dyn Fn(&DirFd, &Known) -> Result<Engine, NoStart> + 'a>;
type Play<'a> = Box<dyn Fn(&Engine) -> Result<(), Failed> + 'a>;

/// The add-on on this handheld, in this app.
pub struct Here<'a> {
    data: &'a Path,
    key: [u8; 32],
    app: &'a str,
    host: &'a str,
    load: Load<'a>,
    play: Play<'a>,
    room: fn(&DirFd, u64) -> Option<Reservation>,
    free: fn(&DirFd) -> Option<u64>,
}

fn room(card: &DirFd, bytes: u64) -> Option<Reservation> {
    reserve_dir(card, bytes, u64::MAX).ok()
}

/// What nobody else has been promised yet.
fn free(card: &DirFd) -> Option<u64> {
    card.fs_space().ok().map(|s| s.free_bytes.saturating_sub(reserved()))
}

impl<'a> Here<'a> {
    /// `data` is the app's data folder, `program` the installed pocket-core.
    pub fn new(data: &'a Path, program: &'a Path) -> Here<'a> {
        Here {
            data,
            key: crate::signed_data::PUBLIC_KEY,
            app: crate::update::app_version(),
            host: loader::this_host(),
            load: Box::new(|folder, known| loader::load(folder, program, known)),
            play: Box::new(|engine| run_selftest(&engine.self_test(), &Expected::ADDON_1_0_CLIP).map(|_| ())),
            room,
            free,
        }
    }

    /// For a test, which signs with a key of its own, says which app and system it stands for and how the clip is played.
    #[doc(hidden)]
    pub fn for_test(
        data: &'a Path, program: &'a Path, key: [u8; 32], app: &'a str, host: &'a str,
        play: impl Fn(&Engine) -> Result<(), Failed> + 'a,
    ) -> Here<'a> {
        let load = move |folder: &DirFd, known: &Known| loader::load_for_test(folder, program, known, &key, app, host);
        Here { data, key, app, host, load: Box::new(load), play: Box::new(play), room, free }
    }

    fn addons(&self) -> Result<Addons, Fail> {
        Addons::open_with(self.data, &self.key)?.ok_or(Fail::NotInstalled)
    }

    /// The list's package for this app and system.
    fn fitting<'l>(&self, packages: &'l [Package]) -> Result<&'l Package, Fail> {
        let mut why = Unfit::Host;
        for package in packages.iter().filter(|p| p.id == POCKET_MEDIA) {
            match package.needs.check(self.app, self.host) {
                Ok(()) => return Ok(package),
                Err(unfit) => why = unfit,
            }
        }
        Err(Fail::Unfit(why))
    }

    /// What `list` has for this app on this system, without a look at the card.
    pub fn offered(&self, list: &SignedList) -> Result<Package, Fail> {
        self.fitting(&list.list.packages).cloned()
    }

    /// The list counts from here on, and what it blocks stays blocked.
    fn admit(&self, list: &SignedList, pointer: &mut Pointer) -> Result<Admitted, Fail> {
        let mut known = pointer.known.clone();
        let admitted = known.admit(list, pointer).map_err(|why| pointer.not_saved.take().map_or_else(|| why.into(), Fail::from))?;
        pointer.known = known;
        Ok(admitted)
    }

    /// Takes a list that was just fetched and says what it offers. The card remembers it, also when nothing is installed after.
    pub fn look(&self, list: &SignedList) -> Result<Package, Fail> {
        let addons = Addons::create(self.data, &self.key)?;
        let lock = addons.lock()?;
        let mut pointer = addons.change(&lock)?;
        let admitted = self.admit(list, &mut pointer)?;
        self.fitting(&admitted.list().packages).cloned()
    }

    /// What is installed. Only reads.
    pub fn there(&self) -> Result<There, Fail> {
        let Some(addons) = Addons::open_with(self.data, &self.key)? else { return Ok(There::Nothing) };
        let state::View { state, known } = addons.view()?;
        let Some(sha256) = state.active else {
            return Ok(if state.removing.is_empty() { There::Nothing } else { There::Unfinished });
        };
        let manifest = addons.generation(&sha256)?.map(|g| g.manifest);
        Ok(There::Installed(Own {
            version: manifest.as_ref().map(|m| m.version),
            size: manifest.as_ref().map_or(0, Manifest::payload),
            failed: state.bad.contains(&sha256),
            blocked: known.may_start(&sha256) == Err(Refusal::Blocked),
            before: state.good.as_ref().is_some_and(|good| *good != sha256),
            sha256,
        }))
    }

    /// Installs what `list` offers for this handheld, or repairs what is there. With `repair` it also goes on from a pointer
    /// that is lost or in doubt ([`Trouble::Repair`]); that is for a player who pressed the button for it.
    pub fn install(&self, list: &SignedList, repair: bool, fetch: &mut Fetch, stop: &AtomicBool) -> Result<Installed, Fail> {
        let addons = Addons::create(self.data, &self.key)?;
        let lock = addons.lock()?;
        if repair && matches!(addons.view(), Err(Trouble::Repair)) {
            addons.repair(&lock)?;
        }
        let mut pointer = addons.change(&lock)?;
        let admitted = self.admit(list, &mut pointer)?;
        let package = self.fitting(&admitted.list().packages)?;
        let sha256 = package.manifest_sha256.as_str();

        remove::tidy(&addons, &mut pointer)?;
        if self.is_named_and_whole(&addons, &pointer, sha256)? {
            self.prove(&addons, sha256, &pointer.known)?;
            if pointer.state.active.as_deref() != Some(sha256) || pointer.state.bad.iter().any(|b| b == sha256) {
                switch(&mut pointer, sha256)?;
            }
            return Ok(Installed::Already);
        }
        let _room = self.reserve(&addons, &mut pointer, package)?;
        let downloads = addons.path.join(DOWNLOADS);
        let file = fetch(package, &downloads).map_err(|why| if why == Failure::Stopped { Fail::Stopped } else { Fail::Download(why) })?;
        let done = self.put_in_place(&addons, &mut pointer, package, file, stop);
        // What a failed try left is taken away right now if it can be. If not, the next one does it.
        let tidied = remove::tidy(&addons, &mut pointer);
        done?;
        if tidied.is_ok() {
            let _ = remove::downloads(&addons);
        }
        Ok(Installed::New)
    }

    fn is_named_and_whole(&self, addons: &Addons, pointer: &Pointer, sha256: &str) -> Result<bool, Fail> {
        // Only of a version the pointer names is it certain that all of it was on the card.
        if ![&pointer.state.active, &pointer.state.good].into_iter().flatten().any(|v| v == sha256) {
            return Ok(false);
        }
        match addons.generation(sha256)? {
            Some(generation) => Ok(whole(&generation)?),
            None => Ok(false),
        }
    }

    /// Room for the download and all its files. When only a version on trial stands in the way, it goes and the last good one
    /// is active again: a correction for it must always fit. It stays if the room wouldn't do even then.
    fn reserve(&self, addons: &Addons, pointer: &mut Pointer, package: &Package) -> Result<Reservation, Fail> {
        let space = addons.root.fs_space()?;
        // The payload is known, its files' sizes are not yet: a cluster more for each, and for each folder.
        let need = space.round_up(package.size) + space.round_up(package.payload) + (FILES.len() as u64 + 6) * space.round_up(1);
        if let Some(room) = (self.room)(&addons.root, need) {
            return Ok(room);
        }
        let (need_free, free) = (need.saturating_add(RESERVE), (self.free)(&addons.root));
        let on_trial = pointer.state.active.clone().filter(|_| pointer.state.good.is_some() && pointer.state.good != pointer.state.active);
        let brings = match on_trial {
            Some(sha256) => addons.generation(&sha256)?.map_or(0, |g| g.manifest.payload()),
            None => 0,
        };
        if brings > 0 && free.is_some_and(|free| free.saturating_add(brings) >= need_free) {
            match self.to_good(addons, pointer, false) {
                Ok(()) => {
                    remove::tidy(addons, pointer)?;
                    if let Some(room) = (self.room)(&addons.root, need) {
                        return Ok(room);
                    }
                }
                // The good one is no way back, so the one on trial stays.
                Err(Fail::Trouble(Trouble::Repair) | Fail::NoSelfTest(_)) => {}
                Err(why) => return Err(why),
            }
        }
        Err(Fail::NoSpace { need: need_free, free: (self.free)(&addons.root) })
    }

    fn put_in_place(&self, addons: &Addons, pointer: &mut Pointer, package: &Package, file: File, stop: &AtomicBool) -> Result<(), Fail> {
        let sha256 = package.manifest_sha256.as_str();
        // The name is in the pointer before the folder exists, so nothing is ever left that nobody knows of.
        let staging = state::new_staging()?;
        pointer.write(|s| s.staging = Some(staging.clone()))?;
        let (folder, made) = durable::make_dir(&addons.root, &staging)?;
        made.proof()?;
        let (manifest, raw, sig) = unpack(file, &folder, package, &self.key, stop)?;

        // The second copy of the manifest: with it the files can still be told from foreign ones when the first is damaged.
        let channel = addons.folder(CHANNEL)?;
        state::keep(&channel, &format!("{}.manifest", &sha256[..16]), &raw)?;
        state::keep(&channel, &format!("{}.sig", &sha256[..16]), &sig)?;

        let versions = addons.folder(POCKET_MEDIA)?;
        let name = state::folder_name(&manifest);
        match versions.stat_entry(OsStr::new(&name)) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(e.into()),
            // The same version, damaged, or what tidying up had to leave of it.
            Ok(_) => {
                let aside = state::new_staging()?;
                pointer.write(|s| { s.remove_later(aside.clone()); })?;
                move_folder(&versions, &name, &addons.root, &aside)?;
            }
        }
        move_folder(&addons.root, &staging, &versions, &name)?;

        match self.prove(addons, sha256, &pointer.known) {
            Ok(()) => {}
            Err(Unproven::Failed(why)) => {
                pointer.write(|s| {
                    s.staging = None;
                    s.failed_here(sha256);
                    if !s.names(sha256) {
                        s.remove_later(sha256.to_string());
                    }
                })?;
                return Err(Fail::SelfTest(why));
            }
            Err(why) => return Err(why.into()),
        }
        if stop.load(Ordering::Relaxed) {
            return Err(Fail::Stopped);
        }
        Ok(switch(pointer, sha256)?)
    }

    /// Everything that can be asked of a version: every byte under its final name, whether it may start here, and its clip.
    fn prove(&self, addons: &Addons, sha256: &str, known: &Known) -> Result<(), Unproven> {
        let generation = addons.generation(sha256)?.ok_or(Unproven::Damaged)?;
        if !whole(&generation)? {
            return Err(Unproven::Damaged);
        }
        let engine = self.engine(&generation, known)?;
        Ok((self.play)(&engine)?)
    }

    /// Loads a version whose manifest was compared with the pointer, and looks once more at the one that was really loaded.
    fn engine(&self, generation: &Generation, known: &Known) -> Result<Engine, Unproven> {
        let engine = (self.load)(&generation.folder, known)?;
        let (manifest, _) = read_proof(engine.self_test().proof.as_fd()).map_err(|_| Unproven::Damaged)?;
        if sha256_hex(&manifest) != generation.manifest.sha256 {
            return Err(Unproven::Damaged);
        }
        Ok(engine)
    }

    /// The engine of the active version, for a session. Only exactly the version the pointer names, and never one that failed
    /// its self test and had nothing to go back to.
    pub fn start(&self) -> Result<Session, Fail> {
        let addons = self.addons()?;
        let state::View { state, known } = addons.view()?;
        let sha256 = state.active.ok_or(Fail::NotInstalled)?;
        if state.bad.contains(&sha256) {
            return Err(Fail::Trouble(Trouble::Repair));
        }
        // A blocked version says so, whatever else is wrong with it.
        known.may_start(&sha256)?;
        let generation = addons.generation(&sha256)?.ok_or(Fail::Trouble(Trouble::Repair))?;
        match self.engine(&generation, &known) {
            Ok(engine) => Ok(Session { engine, sha256, data: self.data.to_path_buf(), key: self.key }),
            Err(Unproven::Damaged) => Err(Fail::Trouble(Trouble::Repair)),
            Err(why) => Err(why.into()),
        }
    }

    /// Tells that `session` has played for so long, heard or seen. Its version is good from then on, if it still is the active
    /// one. False: it isn't, or that was too short. A version that was blocked in the meantime is refused, and the last good one
    /// stays.
    pub fn confirm(&self, session: &Session, played: Duration) -> Result<bool, Fail> {
        let addons = self.addons()?;
        let is = |v: &Option<String>| v.as_ref() == Some(&session.sha256);
        let state::View { state: now, known } = addons.view()?;
        if played < TRIAL || !is(&now.active) {
            return Ok(false);
        }
        if is(&now.good) {
            known.may_start(&session.sha256)?;
            return Ok(true);
        }
        let lock = addons.lock()?;
        let mut pointer = addons.change(&lock)?;
        if !is(&pointer.state.active) {
            return Ok(false);
        }
        // Under the lock, so no list can come in between.
        pointer.known.may_start(&session.sha256)?;
        let _changing = crate::store::change_guard();
        let mut room = true;
        pointer.hold(|s| {
            let before = s.good.replace(session.sha256.clone()).filter(|b| *b != session.sha256);
            room = before.is_none_or(|b| s.remove_later(b));
        }).map_err(|e| Fail::from(e.error))?;
        if !room {
            eprintln!("addons: too much to tidy up, the version before is found again later");
        }
        Ok(true)
    }

    /// After a worker died over a file: does the add-on itself still work? If its self test fails, the last good version is
    /// checked in full and becomes active. If that isn't possible, nothing changes and only a repair helps.
    pub fn check_again(&self) -> Result<Checked, Fail> {
        let addons = self.addons()?;
        let lock = addons.lock()?;
        let mut pointer = addons.change(&lock)?;
        let active = pointer.state.active.clone().ok_or(Fail::NotInstalled)?;
        match self.prove(&addons, &active, &pointer.known) {
            Ok(()) => Ok(Checked::Fine),
            Err(why @ (Unproven::Failed(_) | Unproven::Damaged)) => {
                let failed = matches!(why, Unproven::Failed(_));
                match self.to_good(&addons, &mut pointer, failed) {
                    Ok(()) => Ok(Checked::WentBack),
                    Err(e) => {
                        if failed && matches!(e, Fail::Trouble(Trouble::Repair)) {
                            pointer.write(|s| s.failed_here(&active))?;
                        }
                        Err(e)
                    }
                }
            }
            Err(why) => Err(why.into()),
        }
    }

    /// Back to the last good version, because the player wants to.
    pub fn go_back(&self) -> Result<(), Fail> {
        let addons = self.addons()?;
        let lock = addons.lock()?;
        let mut pointer = addons.change(&lock)?;
        self.to_good(&addons, &mut pointer, false)
    }

    fn to_good(&self, addons: &Addons, pointer: &mut Pointer, failed: bool) -> Result<(), Fail> {
        let (active, good) = (pointer.state.active.clone(), pointer.state.good.clone());
        let good = good.filter(|_| pointer.state.good != active).ok_or(Fail::Trouble(Trouble::Repair))?;
        match self.prove(addons, &good, &pointer.known) {
            Ok(()) => {}
            Err(Unproven::NotTried(why)) => return Err(Fail::NoSelfTest(why)),
            Err(_) => return Err(Fail::Trouble(Trouble::Repair)),
        }
        let _changing = crate::store::change_guard();
        pointer.write(|s| {
            s.activate(&good);
            if let Some(active) = active.filter(|_| failed) {
                s.failed_here(&active);
            }
        })?;
        Ok(())
    }

    /// When the page opens: deletes what an update or a stopped installation left behind. Counts the files it had to leave.
    pub fn tidy(&self) -> Result<usize, Fail> {
        let Some(addons) = Addons::open_with(self.data, &self.key)? else { return Ok(0) };
        let lock = addons.lock()?;
        let mut pointer = addons.change(&lock)?;
        Ok(remove::tidy(&addons, &mut pointer)?)
    }

    /// Takes the add-on away ([`remove`]).
    pub fn remove(&self) -> Result<remove::Removed, remove::NotRemoved> {
        match Addons::open_with(self.data, &self.key) {
            Ok(Some(addons)) => remove::remove(&addons),
            Ok(None) => Ok(remove::Removed::default()),
            Err(e) => Err(remove::NotRemoved::Nothing(Trouble::Card(e))),
        }
    }
}

/// The one write that makes a version the active one.
fn switch(pointer: &mut Pointer, sha256: &str) -> io::Result<()> {
    let _changing = crate::store::change_guard();
    pointer.write(|s| {
        s.staging = None;
        s.activate(sha256);
    })
}

/// Moves a folder to another parent, never over anything, and brings all three folders to the card.
fn move_folder(out_of: &DirFd, from: &str, into: &DirFd, to: &str) -> io::Result<()> {
    let _changing = crate::store::change_guard();
    #[cfg(test)]
    durable::sim::entry(into, to)?;
    let moved = out_of.open_subdir(OsStr::new(from))?;
    if !out_of.publish_dir_within(OsStr::new(from), into, OsStr::new(to))? {
        return Err(io::ErrorKind::AlreadyExists.into());
    }
    sync_moved_dir(&moved, into, out_of)?.proof()
}

/// Whether every file of a version is there with the bytes that were signed. An error is one of the card.
fn whole(generation: &Generation) -> io::Result<bool> {
    for signed in &generation.manifest.files {
        let file = match generation.folder.open_rel_file_read(Path::new(signed.name)) {
            Ok((file, id)) if id.size == signed.size => file,
            Ok(_) => return Ok(false),
            Err(e) if matches!(e.kind(), io::ErrorKind::NotFound | io::ErrorKind::InvalidInput | io::ErrorKind::NotADirectory) => return Ok(false),
            Err(e) if e.raw_os_error() == Some(libc::ELOOP) => return Ok(false),
            Err(e) => return Err(e),
        };
        drop_page_cache(&file);
        if hash_of(file)? != signed.sha256 {
            return Ok(false);
        }
    }
    Ok(true)
}

pub(super) fn hash_of(mut file: impl Read) -> io::Result<String> {
    let (mut hash, mut buf) = (Sha256::new(), vec![0; 256 << 10]);
    loop {
        match file.read(&mut buf) {
            Ok(0) => return Ok(durable::hex(&hash.finalize())),
            Ok(n) => hash.update(&buf[..n]),
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
}

impl From<Bad> for Fail {
    fn from(bad: Bad) -> Fail {
        match bad {
            Bad::Package => Fail::Damaged,
            Bad::Io(e) => Fail::Card(e),
        }
    }
}

/// How large the package may get unpacked. The list's payload doesn't count the manifest and its signature.
pub(super) fn unpacked_limit(package: &Package) -> u64 {
    limit(package.payload + MAX_MANIFEST + super::catalog::MAX_SIG, FILES.len() as u64 + 2)
}

/// Unpacks a package into its new, empty folder: first the manifest and its signature, which have to be the ones the list
/// names, then exactly the files that manifest names, in its order. A file gets its name only when its hash is right. When
/// this returns, everything is on the card.
fn unpack(file: File, folder: &DirFd, package: &Package, key: &[u8; 32], stop: &AtomicBool) -> Result<(Manifest, Vec<u8>, Vec<u8>), Fail> {
    let mut from = Unpacker::open(file, unpacked_limit(package))?;
    let raw = small(&mut from, MANIFEST_FILE, MAX_MANIFEST)?;
    let sig = small(&mut from, SIGNATURE_FILE, super::catalog::MAX_SIG)?;
    let manifest = Manifest::read(&raw, &sig, key).map_err(|_| Fail::Damaged)?;
    manifest.belongs_to(package).map_err(|_| Fail::Damaged)?;
    let token = state::token()?;
    for (name, bytes) in [(MANIFEST_FILE, &raw), (SIGNATURE_FILE, &sig)] {
        let part = format!("{name}.{token}.part");
        durable::create_new(folder, &part, bytes)?.1.proof()?;
        durable::rename(folder, &part, name)?;
    }
    let mut texts: Option<DirFd> = None;
    for signed in &manifest.files {
        if from.next()? != Some((signed.name.to_string(), signed.size)) {
            return Err(Fail::Damaged);
        }
        let (into, name) = match signed.name.split_once('/') {
            None => (folder, signed.name),
            Some((sub, name)) => {
                if texts.is_none() {
                    let (made, synced) = durable::make_dir(folder, sub)?;
                    synced.proof()?;
                    texts = Some(made);
                }
                (texts.as_ref().expect("just made"), name)
            }
        };
        let part = format!("{name}.{token}.part");
        let (out, synced) = durable::create_new(into, &part, b"")?;
        synced.proof()?;
        let (mut hash, mut done, mut piece) = (Sha256::new(), 0, vec![0; PIECE]);
        while done < signed.size {
            if stop.load(Ordering::Relaxed) {
                return Err(Fail::Stopped);
            }
            let mut n = 0;
            while n < PIECE && done + (n as u64) < signed.size {
                match from.read(&mut piece[n..])? {
                    0 => return Err(Fail::Damaged),
                    more => n += more,
                }
            }
            hash.update(&piece[..n]);
            durable::append(&out, done, &piece[..n])?.proof()?;
            done += n as u64;
        }
        if durable::hex(&hash.finalize()) != signed.sha256 {
            return Err(Fail::Damaged);
        }
        durable::rename(into, &part, name)?;
    }
    if from.next()?.is_some() {
        return Err(Fail::Damaged);
    }
    if let Some(texts) = &texts {
        sync_dir(texts, Change::Grew)?.proof()?;
    }
    sync_dir(folder, Change::Grew)?.proof()?;
    Ok((manifest, raw, sig))
}

/// The next file, which has to have this name and may not be longer than `most`.
fn small(from: &mut Unpacker<File>, name: &str, most: u64) -> Result<Vec<u8>, Fail> {
    let size = match from.next()? {
        Some((found, size)) if found == name && size <= most => size as usize,
        _ => return Err(Fail::Damaged),
    };
    let (mut out, mut at) = (vec![0; size], 0);
    while at < size {
        at += from.read(&mut out[at..])?;
    }
    Ok(out)
}

#[cfg(test)]
#[path = "install_tests.rs"]
mod tests;
