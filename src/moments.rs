//! The one owner of a game's Continue and of everything that was one: Auto (`<game>.pstate.auto.z`), what a start took
//! (`.taken`, `.retry`), what was set aside (`.kept0` ...), Previous quit (`.prev`), the mark (`.held`), their raw forms of
//! old versions, and the private files made on the way (`fsutil::owned`). Nothing else in the players moves, writes or
//! empties a file under these names. Slots, their pictures and the notes beside a moment stay with `slots`.
//!
//! Another program (a sync tool, a file share, the player's own computer) may write into the folder at any time, and the
//! process may end between any two steps. What holds all the same:
//!
//! * **The mark comes first.** While an Auto may be one that no core has taken, `.held` lies beside it, on the card, before
//!   anything moves and before a core sees it. Without the mark there is no [`Loadable`], and `Core::resume` takes nothing
//!   else. A later program that finds the mark sets that Auto aside instead of pushing it out.
//! * **Auto is never replaced.** The new one is whole in a private file first; the old one steps aside; the name is free; the
//!   new one takes it. An older moment goes only once the content of the newer one is proven.
//! * **Uncertain is no.** What the card didn't confirm isn't called saved, and nothing is cleared away for it.
//! * **One permit per attempt** ([`desk`]), so that the exit watchdog and a writer that comes back late can't both write.

use std::io;
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread::JoinHandle;
use std::time::{Duration, SystemTime};

use crate::fsutil::owned::{
    confirm, discard, family_of, kind_of, look, make, move_own, own, placed, private_path, retire, Confirmed, Content, Durable, Ident, Kept, Kind, Known, Look, Made,
    Moved, Own, Retired, Settled, Stray, Volume, Why,
};
use crate::frozen_phone::Aside;
use crate::resume_gate::{Boot, BootState, Epochs, MomentSaved};
use crate::save_trouble::Trouble;
use crate::slots;
use crate::state_file::{MAX_FILE, MAX_STATE};

pub mod carry;
pub mod desk;
pub mod outside;
#[cfg(test)]
pub(crate) mod tests;

pub use desk::{Attempt, Captures, Desk, Permit};

/// What the mark holds, exactly. Anything else under its name is another program's file.
const MARK: &[u8] = b"pocket-ui held v1\n";

/// How long a start waits for Previous quit to be read, once everything else is ready.
pub const PREV_WAIT: Duration = Duration::from_secs(3);

/// After this many starts that didn't come back from a moment that can't be moved, it isn't loaded again.
const TRIES: u32 = 2;

/// More kept names than any folder has.
const KEPT_NAMES: u32 = 10_000;

// ---- Names ---------------------------------------------------------------------------------------------------------

/// The files of one game, by the common start of their names (`slots::base`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Family {
    base: PathBuf,
}

/// The names a moment may lie under, besides the numbered ones.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Place {
    Auto,
    Taken,
    Retry,
    Prev,
    /// Where older versions kept a second name of Auto.
    PrevNew,
}

const PLACES: [Place; 5] = [Place::Auto, Place::Taken, Place::Retry, Place::Prev, Place::PrevNew];

impl Place {
    fn suffix(self) -> &'static str {
        match self {
            Place::Auto => "",
            Place::Taken => ".taken",
            Place::Retry => ".taken.retry",
            Place::Prev => ".prev",
            Place::PrevNew => ".prev.new",
        }
    }
}

/// Whether `path` is a name only this module gives away: a write to one that goes any other way could replace a moment.
pub fn is_guarded(path: &Path) -> bool {
    use std::os::unix::ffi::OsStrExt;
    let Some(name) = path.file_name().map(OsStrExt::as_bytes) else { return false };
    if name.starts_with(b".pui-") {
        return true;
    }
    const AUTO: &[u8] = b".pstate.auto";
    let Some(at) = name.windows(AUTO.len()).rposition(|w| w == AUTO) else { return false };
    let rest = &name[at + AUTO.len()..];
    let rest = rest.strip_prefix(b".z").unwrap_or(rest);
    let kept = rest.strip_prefix(b".kept").is_some_and(|n| !n.is_empty() && n.iter().all(u8::is_ascii_digit));
    kept || rest == b".held" || PLACES.iter().any(|p| p.suffix().as_bytes() == rest)
}

/// Whether a file under this name holds the packed format. A raw one keeps to the raw names, so that a move is only a move.
fn is_packed(path: &Path) -> bool {
    use std::os::unix::ffi::OsStrExt;
    const AUTO: &[u8] = b".pstate.auto";
    let name = path.file_name().unwrap_or_default().as_bytes();
    name.windows(AUTO.len()).rposition(|w| w == AUTO).is_none_or(|at| name[at + AUTO.len()..].starts_with(b".z"))
}

/// Whether nothing at all has the name. An error is no answer.
fn is_free(path: &Path) -> io::Result<bool> {
    match look(path) {
        Look::Free => Ok(true),
        Look::File(_) | Look::Other => Ok(false),
        Look::Unknown(e) => Err(e),
    }
}

fn with(path: &Path, suffix: &str) -> PathBuf {
    let mut p = path.as_os_str().to_owned();
    p.push(suffix);
    p.into()
}

/// The picture that goes with the moment at `path`: a kept one and Previous quit have their own, the others share Auto's.
fn picture_of(path: &Path) -> Option<PathBuf> {
    if kind_of(path).is_some() {
        return None;
    }
    Some(slots::preview_path(&slots::auto_root(path)))
}

impl Family {
    pub fn of(base: &Path) -> Family {
        Family { base: base.to_path_buf() }
    }

    pub fn auto(&self) -> PathBuf {
        slots::auto_path(&self.base)
    }

    fn name(&self, packed: bool, place: Place) -> PathBuf {
        with(&self.base, &format!(".pstate.auto{}{}", if packed { ".z" } else { "" }, place.suffix()))
    }

    fn held(&self) -> PathBuf {
        with(&self.auto(), ".held")
    }

    fn dir(&self) -> &Path {
        self.base.parent().filter(|d| !d.as_os_str().is_empty()).unwrap_or(Path::new("."))
    }

    /// Every moment that lies under one of the names now. Strict: a name the card can't answer for ends it.
    fn files(&self) -> io::Result<Vec<Found>> {
        let mut found = Vec::new();
        for packed in [true, false] {
            for place in PLACES {
                let path = self.name(packed, place);
                match look(&path) {
                    Look::File(ident) => found.push(Found { packed, place, path, ident }),
                    // A link or a folder is nobody's moment, and nobody moves it.
                    Look::Free | Look::Other => {}
                    Look::Unknown(e) => return Err(e),
                }
            }
        }
        Ok(found)
    }

    /// This family's private files of these kinds.
    fn private(&self, kinds: &[Kind]) -> io::Result<Vec<PathBuf>> {
        let family = family_of(self.auto().file_name().unwrap_or_default());
        let entries = match std::fs::read_dir(self.dir()) {
            Ok(e) => e,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(e) => return Err(e),
        };
        let mut found = Vec::new();
        for e in entries {
            let path = e?.path();
            if kind_of(&path).is_some_and(|k| kinds.contains(&k)) && family_of(path.file_name().unwrap_or_default()) == family {
                found.push(path);
            }
        }
        found.sort();
        Ok(found)
    }

    /// The first free kept name. A picture that lies there without its moment shows another one: that name isn't free.
    fn free_kept(&self, packed: bool) -> io::Result<PathBuf> {
        self.free_kept_but(packed, &|_| false)
    }

    /// [`Family::free_kept`], without the names that are `given` away already.
    fn free_kept_but(&self, packed: bool, given: &dyn Fn(&Path) -> bool) -> io::Result<PathBuf> {
        let auto = self.name(packed, Place::Auto);
        for n in 0..KEPT_NAMES {
            let path = with(&auto, &format!(".kept{n}"));
            if !given(&path) && is_free(&path)? && is_free(&slots::preview_path(&path))? {
                return Ok(path);
            }
        }
        Err(io::Error::other("no free name for the moment"))
    }

    /// Another program's file that a rename of ours carried off gets a kept name. What comes back couldn't be moved, or not
    /// opened. One under a name of the family is looked after with that name.
    fn house(&self, stray: Stray) -> Option<Stray> {
        let packed = is_packed(&stray.path);
        if kind_of(&stray.path).is_none() && !stray.path.parent().is_some_and(|d| d.ends_with(".pui-empty")) {
            return None;
        }
        let Stray { path, file, why } = stray;
        let Some(mut file) = file.or_else(|| own(&path).ok()) else { return Some(Stray { path, file: None, why }) };
        for _ in 0..3 {
            let Ok(to) = self.free_kept(packed) else { break };
            match move_own(&mut file, &to) {
                Ok(()) => return None,
                Err(Moved::Not(e)) if e.kind() == io::ErrorKind::AlreadyExists => {}
                Err(_) => break,
            }
        }
        Some(Stray { path: file.path().to_path_buf(), file: Some(file), why })
    }

    // ---- The mark ---------------------------------------------------------------------------------------------------

    /// Puts the mark beside Auto and has the card confirm it. Nothing else moves, whatever comes of it.
    fn mark(&self) -> Result<Marked, Blocked> {
        let held = self.held();
        // Again when another program was there in between, with our mark or with something else.
        for _ in 0..3 {
            match look(&held) {
                Look::Free => match self.parked()? {
                    Some(mut parked) => match move_own(&mut parked, &held) {
                        Ok(()) => {}
                        Err(Moved::Not(e)) if e.kind() == io::ErrorKind::AlreadyExists => {}
                        Err(e) => return Err(e.into()),
                    },
                    None => self.new_mark(Some(&held))?,
                },
                // Also one that an earlier start left: that it can be seen doesn't mean that the card has it.
                Look::File(_) => {
                    let mark = own(&held)?;
                    if !is_mark(&mark)? {
                        return Err(Blocked::InTheWay(held));
                    }
                    // What the card has is what counts, so it is read after the syncs, through the same open file: another
                    // program may have written into it while they ran.
                    match confirm(&mark, &Content::of(MARK)) {
                        Confirmed::Settled(_) => return Ok(Marked { _private: () }),
                        Confirmed::Unproven(e) => return Err(e.into()),
                        Confirmed::Changed => {}
                    }
                }
                Look::Other => return Err(Blocked::InTheWay(held)),
                Look::Unknown(e) => return Err(e.into()),
            }
        }
        Err(Blocked::InTheWay(held))
    }

    /// The mark as it waits under a private name, for the next start: that way it needs no room on a full card.
    fn parked(&self) -> io::Result<Option<Own>> {
        for path in self.private(&[Kind::Mark])? {
            if let Ok(mark) = own(&path) {
                if is_mark(&mark).unwrap_or(false) {
                    return Ok(Some(mark));
                }
            }
        }
        Ok(None)
    }

    /// A new one, under its name or parked.
    fn new_mark(&self, held: Option<&Path>) -> io::Result<()> {
        let mut made = make(self.dir(), self.auto().file_name().unwrap_or_default(), Kind::Mark)?;
        if let Err(e) = made.append(MARK).and_then(|()| made.finish(MARK)) {
            if let Retired::Emptied(Some(s)) | Retired::Swapped(_, Some(s)) = discard(made, MARK) {
                if let Some(s) = self.house(s) {
                    eprintln!("moments: another program's file is at {}: {}", s.path.display(), s.why);
                }
            }
            return Err(e);
        }
        let Some(held) = held else { return Ok(()) };
        match made.publish(held) {
            // Whether the card has it is asked when it is looked at next.
            Ok(_) => Ok(()),
            Err((_, Moved::Not(e))) if e.kind() != io::ErrorKind::AlreadyExists => Err(e),
            // The finished one stays parked, and what has the name is looked at.
            Err(_) => Ok(()),
        }
    }

    /// The mark has done its work: back to a private name, as the last step. It is never emptied and never written.
    fn park(&self) {
        let held = self.held();
        if !matches!(look(&held), Look::File(_)) {
            return;
        }
        let Ok(mut mark) = own(&held) else { return };
        if is_mark(&mark).unwrap_or(false) {
            if let Ok(name) = private_path(&held, Kind::Mark) {
                let _ = move_own(&mut mark, &name);
            }
        }
    }

    /// Whether Auto may be one that no core has taken: a mark or a leftover lies beside it. Can't say is yes.
    pub fn unsettled(&self) -> bool {
        !matches!(look(&self.held()), Look::Free) || self.files().map_or(true, |f| f.iter().any(|f| f.place != Place::Prev && !(f.packed && f.place == Place::Auto)))
    }

    /// For the shelf, before a start: whether a Continue could be protected. The mark stays if so, the player finds it.
    /// Without an Auto there is nothing to ask about.
    pub fn ready_to_continue(&self) -> Result<(), Blocked> {
        match look(&self.auto()) {
            Look::Free | Look::Other => Ok(()),
            Look::File(_) => self.mark().map(|_| ()),
            Look::Unknown(e) => Err(e.into()),
        }
    }
}

fn is_mark(file: &Own) -> io::Result<bool> {
    Ok(file.ident()?.len() == MARK.len() as u64 && file.content()? == Content::of(MARK))
}

#[derive(Clone, Debug)]
struct Found {
    packed: bool,
    place: Place,
    path: PathBuf,
    ident: Ident,
}

/// The mark is on the card. Only [`Family::mark`] makes one.
#[derive(Debug)]
pub struct Marked {
    _private: (),
}

/// What says, on the card, that the moment a core is given may not be taken for an ordinary Continue.
#[derive(Debug)]
pub enum Proof {
    Marked(Marked),
    /// `.taken`, a kept name and the raw old name say it themselves.
    OwnName,
}

/// Why a moment can't be protected, or not be moved.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Blocked {
    /// Something that isn't ours has the name of the mark or of Auto.
    InTheWay(PathBuf),
    Card(Trouble, String),
}

impl Blocked {
    pub fn trouble(&self) -> Trouble {
        match self {
            Blocked::InTheWay(_) => Trouble::Unwritable,
            Blocked::Card(t, _) => *t,
        }
    }
}

impl std::fmt::Display for Blocked {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Blocked::InTheWay(p) => write!(f, "{} is in the way", p.display()),
            Blocked::Card(_, e) => f.write_str(e),
        }
    }
}

impl From<io::Error> for Blocked {
    fn from(e: io::Error) -> Blocked {
        Blocked::Card(Trouble::of(&e), e.to_string())
    }
}

impl From<Moved> for Blocked {
    fn from(m: Moved) -> Blocked {
        match m {
            Moved::Not(e) | Moved::Unconfirmed(e) => e.into(),
            Moved::Swapped(None) => io::Error::other("another program's file has the name").into(),
            Moved::Swapped(Some(s)) => io::Error::other(format!("another program's file is at {}: {}", s.path.display(), s.why)).into(),
        }
    }
}

// ---- What a session holds ------------------------------------------------------------------------------------------

/// A moment on the card with what it held when it was read or written.
#[derive(Debug)]
struct Moment {
    own: Own,
    content: Content,
    /// None for a raw one: it is never emptied.
    known: Option<Known>,
}

impl Moment {
    fn is(&self, ident: &Ident) -> bool {
        self.own.ident().is_ok_and(|i| i.same_file(ident))
    }
}

/// What lay under Previous quit's name before the core ran for the first time. What another program puts there later is not
/// this, so it is never emptied for a newer one.
#[derive(Debug)]
pub enum PrevBase {
    Absent,
    Whole { own: Own, content: Content, known: Option<Known> },
    Unread(&'static str),
}

impl PrevBase {
    fn read(family: &Family) -> PrevBase {
        let packed = family.name(true, Place::Prev);
        let raw = family.name(false, Place::Prev);
        let path = match (look(&packed), look(&raw)) {
            (Look::Free, Look::Free) => return PrevBase::Absent,
            (Look::File(_), _) => packed,
            (Look::Free, Look::File(_)) => raw,
            _ => return PrevBase::Unread("not a file, or the card doesn't say"),
        };
        let read = own(&path).and_then(|own| own.read(MAX_FILE as u64).map(|(bytes, content)| (own, bytes, content)));
        match read {
            Ok((own, bytes, content)) => PrevBase::Whole { known: is_packed(&path).then(|| Known::of(&bytes).ok()).flatten(), own, content },
            Err(e) => {
                eprintln!("previous quit: not read: {e}");
                PrevBase::Unread("read error")
            }
        }
    }
}

/// How the older moments went after a new Auto.
#[derive(Debug, Default)]
enum Rotation {
    #[default]
    NotMoved,
    /// The one before the new Auto has Previous quit's name and the card didn't confirm it. The Previous quit before stays
    /// whole until it does.
    MovedUnconfirmed { now_prev: Own, want: Content, old_prev: Option<Moment> },
    Done,
}

/// A moment the core may load: the only thing `Core::resume` takes.
#[derive(Debug)]
pub struct Loadable {
    /// As the core wrote it.
    pub bytes: Vec<u8>,
    /// When it was taken.
    pub at: Option<SystemTime>,
    /// The start before ended without a new moment: this one is tried once more.
    pub again: bool,
    /// A newer one was there and couldn't be read. The battery note belonged to that one.
    pub passed_over: bool,
    /// The Auto name whose notes go with it.
    pub root: PathBuf,
    _proof: Proof,
}

/// What a start finds.
#[derive(Debug)]
pub enum Claim {
    Ready(Loadable),
    /// This card can't move it. It is loaded where it lies, with the mark beside it, and no new Auto is written.
    InPlace(Loadable),
    Nothing,
    /// The core isn't ready, or never will be. Everything stays.
    NotNow,
    /// It couldn't be marked. No core gets it, and it lies there as before.
    Unprotected(Blocked),
    /// It couldn't be moved, though it was marked. The same for the player.
    Held(Blocked),
    /// Loaded in vain too often where it lies.
    GivenUp,
    /// Not loaded, and where it went: nothing in it could be read, or the core never said that it was ready.
    PutAside(Aside),
}

/// A moment to save, packed as the card gets it.
#[derive(Debug)]
pub struct Packed {
    file: Vec<u8>,
    known: Known,
    /// For a copy of an older one: when that was taken.
    at: Option<SystemTime>,
    picture: Option<Vec<u8>>,
    battery_unsaved: bool,
}

impl Packed {
    /// `state` as the core handed it over; `picture`: its preview, a PNG.
    pub fn new(state: &[u8], picture: Option<Vec<u8>>) -> io::Result<Packed> {
        let file = crate::state_file::pack(state)?;
        crate::trace::step("save: state compressed");
        let known = Known::of(&file)?;
        Ok(Packed { file, known, at: None, picture, battery_unsaved: false })
    }

    /// Whether this exit's battery save didn't reach the card, so that the moment holds the newer one. Noted as soon as it
    /// has Auto's name (`slots::battery_unsaved`).
    pub fn battery_unsaved(self, unsaved: bool) -> Packed {
        Packed { battery_unsaved: unsaved, ..self }
    }
}

/// What came of it, on the card.
#[derive(Debug)]
pub enum Published {
    /// Under Auto's name, with exactly the bytes that were to be written.
    Done,
    /// It has the name, and the card didn't confirm it. Nothing older was cleared away.
    Unconfirmed(Blocked),
    /// It didn't get the name. If the card took it, it waits under a private one and is set aside at the next start.
    Held(Blocked),
}

impl Published {
    pub fn saved(&self) -> MomentSaved {
        match self {
            Published::Done => MomentSaved::Written,
            Published::Unconfirmed(_) | Published::Held(_) => MomentSaved::Failed,
        }
    }

    pub fn trouble(&self) -> Option<Trouble> {
        match self {
            Published::Done => None,
            Published::Unconfirmed(b) | Published::Held(b) => Some(b.trouble()),
        }
    }
}

// ---- Opening a session ---------------------------------------------------------------------------------------------

/// Whether this player keeps the Continue before the last one as Previous quit.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Rotates {
    Yes,
    No,
}

impl Rotates {
    /// Android's player keeps none (docs/PLATFORMS.md "Previous quit in Load"), pocket-core does.
    pub const fn in_player(android: bool) -> Rotates {
        if android { Rotates::No } else { Rotates::Yes }
    }
}

/// A session whose Previous quit is still being read, beside the loading of the core.
pub struct Opening {
    family: Family,
    data: PathBuf,
    prev: Option<mpsc::Receiver<PrevBase>>,
}

/// Starts to read what a session has to know before its core runs. `data`: pocket-ui's own folder.
pub fn open(base: &Path, data: &Path, rotates: Rotates) -> Opening {
    let family = Family::of(base);
    let prev = (rotates == Rotates::Yes).then(|| {
        let f = family.clone();
        read_beside(move || PrevBase::read(&f))
    });
    Opening { family, data: data.to_path_buf(), prev }
}

fn read_beside(read: impl FnOnce() -> PrevBase + Send + 'static) -> mpsc::Receiver<PrevBase> {
    let (tx, rx) = mpsc::channel();
    // Without a thread the sender is gone and nothing was read: nothing is emptied then.
    let _ = std::thread::Builder::new().name("previous-quit".into()).spawn(move || {
        let _ = tx.send(read());
    });
    rx
}

impl Opening {
    /// The session, once Previous quit is read or `wait` is over. What the reader brings after that is dropped with it:
    /// by then the game runs, and it may be what another program wrote meanwhile.
    pub fn begin(self, wait: Duration) -> Session {
        let rotates = if self.prev.is_some() { Rotates::Yes } else { Rotates::No };
        let prev = match self.prev {
            None => PrevBase::Unread("this player keeps no previous quit"),
            Some(rx) => rx.recv_timeout(wait).unwrap_or(PrevBase::Unread("not read in time")),
        };
        let inner = Inner::new(self.family, self.data, rotates, prev);
        let (epochs, captures, desk) = (inner.epochs.clone(), inner.captures.clone(), inner.desk.clone());
        Session { inner: Arc::new(Mutex::new(inner)), epochs, captures, desk, behind: None, aside: None, _lock: None }
    }
}

/// One run of a game, from before its core runs to its end. The only way to its Continue. A player can't be built without
/// one, so what has to be known before the first frame is.
pub struct Session {
    inner: Arc<Mutex<Inner>>,
    epochs: Epochs,
    captures: Captures,
    desk: Arc<Desk>,
    behind: Option<JoinHandle<()>>,
    aside: Option<Aside>,
    /// Let go last, after everything that still ran.
    _lock: Option<crate::save_copy::GameLock>,
}

impl Drop for Session {
    fn drop(&mut self) {
        self.settled_behind();
    }
}

/// The exit watchdog's end of a session, for its own thread.
#[derive(Clone)]
pub struct Rescue {
    inner: Arc<Mutex<Inner>>,
    desk: Arc<Desk>,
    captures: Captures,
    epochs: Epochs,
}

struct Inner {
    family: Family,
    data: PathBuf,
    rotates: Rotates,
    epochs: Epochs,
    desk: Arc<Desk>,
    captures: Captures,
    prev: PrevBase,
    /// The moment this session goes on from. A confirmed new Auto takes its place.
    origin: Option<Moment>,
    /// It was the second try.
    again: bool,
    /// Handed to the core, which hasn't answered yet.
    trying: Option<(Moment, bool)>,
    /// The Auto this session wrote.
    mine: Option<Moment>,
    /// The one it wrote before that, on its way out.
    replaced: Option<Moment>,
    /// Under Auto's name, not confirmed.
    unconfirmed: Option<Moment>,
    rotation: Rotation,
    /// Moments that are on their way to a kept name or a slot, not confirmed there.
    held: Vec<Own>,
    /// To be emptied, and the card gave no answer. They have a private name; the next start sets them aside.
    late: Vec<Moment>,
    /// The newest one that couldn't be given Auto's name.
    spare: Option<Moment>,
    /// Something lies there that has to be put aside before a new Auto.
    unsettled: bool,
    /// Why it couldn't be, for the attempt that runs.
    stuck: Option<Blocked>,
    /// Where other programs' files lie that a rename of ours carried off and that couldn't be opened there.
    strays: Vec<PathBuf>,
    /// Auto is on its way to the core from the menu (a [`Handover`]).
    handed: bool,
    /// Why this start has no Continue though one is there.
    blocked: Option<Blocked>,
    /// A writer from elsewhere ([`outside`]): no session, and no start that would find what it left under a private name.
    outside: bool,
}

/// What a step of [`Inner::save`] leads to.
enum Step {
    Done,
    /// The name or the file went to another program. That one is out of the way, once more.
    Again,
    Unconfirmed(Blocked),
    Held(Option<Made>, Blocked),
}

/// The new Auto isn't what was written any more.
#[derive(Debug)]
struct Changed;

/// How the new Auto stands after something was cleared away for it.
enum Still {
    Proven(Settled),
    Unproven(io::Error),
    Changed,
}

impl Session {
    /// The lock that keeps outside writers away as long as the game runs.
    pub fn locked(mut self, lock: crate::save_copy::GameLock) -> Session {
        self._lock = Some(lock);
        self
    }

    fn inner(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn epochs(&self) -> &Epochs {
        &self.epochs
    }

    /// Where the writers of slots, Before load and Earlier enter what the core handed over.
    pub fn captures(&self) -> &Captures {
        &self.captures
    }

    pub fn rescue(&self) -> Rescue {
        Rescue { inner: self.inner.clone(), desk: self.desk.clone(), captures: self.captures.clone(), epochs: self.epochs.clone() }
    }

    /// What earlier sessions left: whole moments under private names get a kept one, and kept moments move into free slots.
    pub fn arrive(&mut self) {
        let mut i = self.inner();
        if i.may_tidy_up() {
            i.recover();
            i.fill_slots();
        }
    }

    /// The Continue for the core, once `boot` says that it may have it.
    pub fn claim(&mut self, boot: &dyn Boot) -> Claim {
        let claim = self.inner().claim(boot);
        self.aside = match &claim {
            Claim::PutAside(a) => Some(*a),
            Claim::GivenUp | Claim::Unprotected(_) | Claim::Held(_) => Some(Aside::Stuck),
            Claim::Ready(_) | Claim::InPlace(_) | Claim::Nothing | Claim::NotNow => None,
        };
        claim
    }

    /// Why this start has no Continue though one lies there: the player is asked before the game goes on (`frozen::ask`).
    pub fn blocked(&self) -> Option<Blocked> {
        self.inner().blocked.clone()
    }

    /// Where the moment is that this start found and doesn't go on from.
    pub fn put_aside(&self) -> Option<Aside> {
        self.aside
    }

    /// The core took it and it stays.
    pub fn accepted(&mut self) {
        {
            let mut i = self.inner();
            if let Some((moment, again)) = i.trying.take() {
                (i.origin, i.again) = (Some(moment), again);
            }
        }
        // The moment's own name tells of it now. The mark goes back while the game runs already.
        self.settled_behind();
        #[cfg(test)]
        if crate::fsutil::owned::steps::recording() {
            return self.inner().tidy();
        }
        let inner = self.inner.clone();
        self.behind = std::thread::Builder::new().name("moment-mark".into()).spawn(move || inner.lock().unwrap_or_else(|e| e.into_inner()).tidy()).ok();
    }

    /// The core refused it, or must not go on from it. Where it is now: no Quit of this session touches it.
    pub fn refuse(&mut self) -> Aside {
        let aside = self.inner().refuse();
        self.aside = Some(aside);
        aside
    }

    /// A start that isn't this moment's (another file's, another emulator's): every moment it could go on from goes aside.
    /// Where the first went.
    pub fn set_all_aside(&mut self) -> Option<Aside> {
        let aside = self.inner().all_aside();
        self.aside = aside;
        aside
    }

    /// The game starts afresh and the Continue stays until the next Quit replaces it (From the start, Hardcore).
    pub fn leave(&mut self) {
        self.inner().leave();
    }

    /// The player starts without a Continue that can't be protected: it stays where it is, and goes to a kept name before
    /// anything takes its place.
    pub fn without(&mut self) {
        let mut i = self.inner();
        i.unsettled = true;
        i.note_held();
    }

    /// Before the player loads the file at `path` from the menu. A Continue needs its mark for that as well, and it stays
    /// until the [`Handover`] says what came of it.
    pub fn before_load(&mut self, path: &Path) -> Result<Handover, Blocked> {
        let mut i = self.inner();
        let auto = path == i.family.auto();
        if auto {
            // The start's own clearing up may still be waiting for its turn: it finds this, and leaves the mark.
            i.family.mark()?;
            i.handed = true;
        }
        drop(i);
        Ok(Handover { inner: self.inner.clone(), auto })
    }

    /// Whether a new Auto may be written, asked before the core hands over its state: in some boot states asking it for one
    /// is what must not happen. What waits to be put aside is tried once more first. If it still can't be, what was played
    /// is saved all the same, under a private name that the next start finds: no older moment is touched for it.
    pub fn attempt(&mut self, boot: &dyn Boot) -> Result<Attempt, (MomentSaved, Option<Blocked>)> {
        let (cleared, in_time) = match boot.state() {
            BootState::Waiting => return Err((MomentSaved::Untouched, None)),
            BootState::Dead | BootState::TimedOut(None) => return Err((MomentSaved::Failed, None)),
            BootState::TimedOut(Some(c)) => (c, false),
            BootState::Ready(c) => (c, true),
        };
        debug_assert!(cleared.holds(&self.epochs));
        let mut i = self.inner();
        // The core got this far: a moment that was loaded where it lies did no harm.
        i.tried(None);
        let _ = std::fs::create_dir_all(i.family.dir());
        if let Volume::Fixed(Why::Cant(what)) = i.volume() {
            // Nothing gets a name here, at the next start neither: files that nobody would ever find again.
            return Err((MomentSaved::Failed, Some(io::Error::new(io::ErrorKind::Unsupported, what).into())));
        }
        i.stuck = i.settle().err();
        if i.stuck.is_some() {
            i.unsettled = true;
            i.note_held();
            // A core that never said it is ready is asked for nothing until its moment is out of the way.
            if !in_time {
                return Err((MomentSaved::Failed, i.stuck.take()));
            }
        }
        drop(i);
        self.desk.begin().ok_or((MomentSaved::Failed, None))
    }

    /// Puts `new` under Auto's name.
    pub fn save(&mut self, attempt: Attempt, boot: &dyn Boot, new: Packed) -> Published {
        self.settled_behind();
        self.inner().save(attempt, boot, new)
    }

    /// Where the moment this session goes on from lies.
    pub fn origin(&self) -> Option<PathBuf> {
        self.inner().origin.as_ref().map(|m| m.own.path().to_path_buf())
    }

    /// Whether the start after this one would have something to go on from, or this session has.
    pub fn has_continue(&self) -> bool {
        let i = self.inner();
        i.origin.is_some() || slots::auto_candidates(&i.family.auto(), false).iter().any(|p| p.is_file())
    }

    /// Whether the moment before the last new Auto is Previous quit, confirmed.
    pub fn previous_kept(&self) -> bool {
        matches!(self.inner().rotation, Rotation::Done)
    }

    /// A stuck game's Quit keeps the Continue it had (`freeze_guard`): the moment this session went on from has Auto's name
    /// again, with the time it had. Nothing changes when an Auto is there.
    pub fn give_back(&mut self) {
        self.settled_behind();
        self.inner().give_back();
    }

    /// Quit without saving: the older moment is not the next start's, but Load lists it. Nothing moves when a newer one was
    /// written meanwhile. If it can't be moved the next start may go on from it: an inconvenience, never a loss.
    pub fn park_for_load(&mut self) {
        self.settled_behind();
        let mut i = self.inner();
        i.tried(None);
        if i.mine.is_some() || i.unconfirmed.is_some() {
            return;
        }
        let Some(mut m) = i.origin.take() else { return };
        let retry = i.family.name(is_packed(m.own.path()), Place::Retry);
        if m.own.path() != retry && !matches!(move_own(&mut m.own, &retry), Ok(()) | Err(Moved::Unconfirmed(_))) {
            eprintln!("quit without saving: {} stays where it is", m.own.path().display());
        }
    }

    pub(crate) fn settled_behind(&mut self) {
        if let Some(t) = self.behind.take() {
            let _ = t.join();
        }
    }
}

/// The moment the player chose is on its way to the core. As long as this is there, nobody puts the mark back.
#[must_use]
pub struct Handover {
    inner: Arc<Mutex<Inner>>,
    auto: bool,
}

impl Handover {
    /// What came of it. An Auto the core refused is no Continue any more: the next save sets it aside.
    pub fn done(self, taken: bool) {
        if !self.auto || taken {
            return;
        }
        let mut i = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let auto = i.family.auto();
        let at_auto = |m: &Option<Moment>| m.as_ref().is_some_and(|m| m.own.path() == auto);
        if at_auto(&i.origin) {
            i.origin = None;
        }
        if at_auto(&i.mine) {
            i.mine = None;
        }
        i.unsettled = true;
        i.note_held();
    }
}

impl Drop for Handover {
    /// Also when the file couldn't be read and no core got anything.
    fn drop(&mut self) {
        if self.auto {
            let mut i = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            i.handed = false;
            i.tidy();
        }
    }
}

impl Rescue {
    /// The core hangs while it should hand over its state: the newest moment of this session that is on the card becomes
    /// Continue, a copy with the time it was taken. Which file it was. None when there is none, or nothing may be written.
    pub fn promote(&self, boot: &dyn Boot) -> Option<PathBuf> {
        let attempt = self.desk.running()?;
        let found = self.captures.newest()?;
        let picture = std::fs::read(slots::preview_path(&found.from)).ok();
        let mut new = Packed::new(&found.bytes, picture).ok()?;
        new.at = found.at;
        let mut i = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        // It holds the battery save of its own time, so the one on the card counts as the newer one: no note.
        matches!(i.save(attempt, boot, new), Published::Done).then_some(found.from)
    }

    /// The process stands still though the core had taken its moment on the second try: that doesn't prove anything against
    /// the moment, so the next start may have it again. Never in place of a newer one, and never waited for.
    pub fn offer_again(&self) {
        let Ok(mut i) = self.inner.try_lock() else { return };
        if !i.again || i.mine.is_some() || i.unconfirmed.is_some() {
            return;
        }
        let Some(mut m) = i.origin.take() else { return };
        let taken = i.family.name(is_packed(m.own.path()), Place::Taken);
        let _ = move_own(&mut m.own, &taken);
    }

    pub fn epochs(&self) -> &Epochs {
        &self.epochs
    }
}

// ---- The steps -----------------------------------------------------------------------------------------------------

impl Inner {
    fn new(family: Family, data: PathBuf, rotates: Rotates, prev: PrevBase) -> Inner {
        let epochs = Epochs::default();
        Inner {
            family,
            data,
            rotates,
            desk: Desk::new(&epochs),
            epochs,
            captures: Captures::default(),
            prev,
            origin: None,
            again: false,
            trying: None,
            mine: None,
            replaced: None,
            unconfirmed: None,
            rotation: Rotation::NotMoved,
            held: Vec::new(),
            late: Vec::new(),
            spare: None,
            unsettled: false,
            stuck: None,
            strays: Vec::new(),
            handed: false,
            blocked: None,
            outside: false,
        }
    }

    fn ours(&self, ident: &Ident) -> bool {
        [&self.origin, &self.mine, &self.replaced].into_iter().flatten().any(|m| m.is(ident)) || self.trying.as_ref().is_some_and(|(m, _)| m.is(ident))
    }

    fn note_held(&self) {
        self.desk.hold(self.unsettled || !self.held.is_empty());
    }

    fn hold(&mut self, own: Own) {
        self.held.push(own);
        self.note_held();
    }

    /// Another program's file that a rename of ours carried off gets a name where the player finds it.
    fn see_to(&mut self, stray: Option<Stray>) {
        match stray.and_then(|s| self.family.house(s)) {
            Some(Stray { file: Some(file), .. }) => self.hold(file),
            // It is asked for again by its place.
            Some(Stray { path, why, .. }) => {
                eprintln!("moments: another program's file is at {}: {why}", path.display());
                if !self.strays.contains(&path) {
                    self.strays.push(path);
                }
            }
            None => {}
        }
    }

    /// The ones that couldn't be opened, once more. They keep nothing else from happening.
    fn see_to_strays(&mut self) {
        for path in std::mem::take(&mut self.strays) {
            match (look(&path), own(&path)) {
                (Look::Free, _) => {}
                (_, Ok(file)) => self.see_to(Some(Stray { path, file: Some(file), why: io::Error::other("carried off") })),
                _ => self.strays.push(path),
            }
        }
    }

    /// An attempt of ours that came to nothing is cleared away. What another program made of it stays where it is.
    fn drop_made(&mut self, made: Made, written: &[u8]) {
        if let Retired::Emptied(stray) | Retired::Swapped(_, stray) = discard(made, written) {
            self.see_to(stray);
        }
    }

    /// All of them are asked to go before an error ends it: the next one's file would be closed unseen.
    fn keep_all(&mut self, files: Vec<Own>) -> Result<(), Blocked> {
        let kept: Vec<_> = files.into_iter().map(|own| self.keep(own)).collect();
        kept.into_iter().collect::<Result<Vec<_>, _>>().map(drop)
    }

    /// `own` to a free kept name, confirmed, with its picture. Only a rename: it needs no room and doesn't read it.
    fn keep(&mut self, mut own: Own) -> Result<PathBuf, Blocked> {
        let from = own.path().to_path_buf();
        let packed = is_packed(&from);
        for _ in 0..3 {
            let to = match self.family.free_kept(packed) {
                Ok(to) => to,
                Err(e) => {
                    self.hold(own);
                    return Err(e.into());
                }
            };
            match move_own(&mut own, &to) {
                Ok(()) => {
                    follow(&from, &to);
                    return Ok(to);
                }
                Err(Moved::Not(e)) if e.kind() == io::ErrorKind::AlreadyExists => {}
                Err(Moved::Unconfirmed(e)) => {
                    follow(&from, &to);
                    self.hold(own);
                    return Err(e.into());
                }
                Err(Moved::Not(e)) => {
                    self.hold(own);
                    return Err(e.into());
                }
                // The name is another file's now, and ours is where that program put it.
                Err(Moved::Swapped(stray)) => {
                    let e = Moved::Swapped(None).into();
                    self.see_to(stray);
                    return Err(e);
                }
            }
        }
        self.hold(own);
        Err(io::Error::other("no free name for the moment").into())
    }

    /// Whatever lies at `path` goes to a kept name. Nothing there is fine.
    fn clear_name(&mut self, path: &Path) -> Result<(), Blocked> {
        // Again when the file was swapped on the way: the one that is there now goes the same way.
        for _ in 0..3 {
            match look(path) {
                Look::Free => return Ok(()),
                Look::Other => return Err(Blocked::InTheWay(path.to_path_buf())),
                Look::Unknown(e) => return Err(e.into()),
                Look::File(_) => {}
            }
            let own = match own(path) {
                Ok(o) => o,
                Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
                Err(e) => return Err(e.into()),
            };
            let swapped = own.in_place().is_ok_and(|there| !there);
            match self.keep(own) {
                Ok(_) => {}
                Err(_) if swapped => {}
                Err(e) => return Err(e),
            }
        }
        match look(path) {
            Look::Free => Ok(()),
            _ => Err(Blocked::InTheWay(path.to_path_buf())),
        }
    }

    /// Everything a new Auto would push out goes to a kept name: Auto first, under its mark, then the leftovers, which are
    /// the other sign that Auto isn't settled. Not what this session goes on from or wrote itself.
    fn protect(&mut self) -> Result<(), Blocked> {
        let files = self.family.files()?;
        if files.iter().any(|f| f.packed && f.place == Place::Auto && !self.ours(&f.ident)) {
            self.family.mark()?;
        }
        for f in files.iter().filter(|f| f.place != Place::Prev) {
            if !self.ours(&f.ident) {
                self.clear_name(&f.path)?;
            }
        }
        Ok(())
    }

    /// What couldn't be put away before is tried again. Ok: nothing waits any more.
    fn settle(&mut self) -> Result<(), Blocked> {
        // Before anything moves: on a card that can't do it nothing would come back.
        if let Volume::Fixed(why) = self.volume() {
            return Err(io::Error::other(format!("{why:?}")).into());
        }
        self.see_to_strays();
        // Every one of them gets its turn: one that still can't be moved takes none of the others with it.
        let mut first = None;
        for own in std::mem::take(&mut self.held) {
            match own.in_place() {
                // It was taken away since, by the player or another program: not ours to look after.
                Ok(false) => continue,
                Err(e) => {
                    self.held.push(own);
                    first.get_or_insert(e.into());
                    continue;
                }
                Ok(true) => {}
            }
            let settled = !PLACES.iter().any(|p| [true, false].iter().any(|z| self.family.name(*z, *p) == own.path())) && kind_of(own.path()).is_none();
            if settled {
                if let Durable::Unproven(e) = placed(&own) {
                    self.held.push(own);
                    first.get_or_insert(e.into());
                }
            } else if let Err(e) = self.keep(own) {
                first.get_or_insert(e);
            }
        }
        self.note_held();
        if let Some(e) = first {
            return Err(e);
        }
        if self.unsettled {
            self.protect()?;
            self.unsettled = false;
        }
        self.note_held();
        Ok(())
    }

    /// The mark goes once nothing needs it. One waits for the next start from then on.
    fn tidy(&mut self) {
        if self.handed || self.unsettled || !self.held.is_empty() || self.unconfirmed.is_some() || self.trying.is_some() || matches!(self.rotation, Rotation::MovedUnconfirmed { .. }) {
            return;
        }
        self.family.park();
        if matches!(look(&self.family.held()), Look::Free) && self.family.parked().is_ok_and(|p| p.is_none()) {
            let _ = self.family.new_mark(None);
        }
    }

    fn refuse(&mut self) -> Aside {
        self.epochs.raise();
        let Some((moment, _)) = self.trying.take() else { return Aside::Stuck };
        let aside = self.set_aside(moment.own);
        if aside != Aside::Stuck {
            self.tidy();
        }
        aside
    }

    fn volume(&self) -> Volume {
        #[cfg(test)]
        if let Some(v) = tests::fixed() {
            return v;
        }
        crate::fsutil::owned::volume(self.family.dir())
    }

    // ---- The start --------------------------------------------------------------------------------------------------

    /// Whether what earlier sessions left may be moved now: only once everything here is known, and a Continue that lies
    /// there has its mark. Without that nothing moves, also not what has nothing to do with it.
    fn may_tidy_up(&self) -> bool {
        let Ok(private) = self.family.private(&[Kind::New, Kind::Out]) else { return false };
        if private.is_empty() && crate::frozen_phone::kept(&self.family.base).is_empty() {
            return false;
        }
        if matches!(self.volume(), Volume::Fixed(_)) {
            return false;
        }
        match self.family.files() {
            Ok(files) if files.iter().any(|f| f.packed && f.place == Place::Auto) => self.family.mark().is_ok(),
            Ok(_) => true,
            Err(_) => false,
        }
    }

    /// A whole moment under a private name was on its way when the process ended. Everything else under one stays as it is:
    /// nothing says whose it is.
    fn recover(&mut self) {
        if matches!(self.volume(), Volume::Fixed(_)) {
            return;
        }
        for path in self.family.private(&[Kind::New, Kind::Out]).unwrap_or_default() {
            let Ok(own) = own(&path) else { continue };
            if own.read(MAX_FILE as u64).is_ok_and(|(bytes, _)| Known::of(&bytes).is_ok()) {
                let _ = self.keep(own);
            }
        }
    }

    fn fill_slots(&mut self) {
        for path in crate::frozen_phone::kept(&self.family.base) {
            if !(0..slots::SLOTS).any(|i| matches!(look(&slots::state_path(&self.family.base, i)), Look::Free)) {
                return;
            }
            if let Ok(own) = own(&path) {
                let _ = self.into_slot(own);
            }
        }
    }

    fn claim(&mut self, boot: &dyn Boot) -> Claim {
        let cleared = match boot.state() {
            BootState::Waiting | BootState::Dead => return Claim::NotNow,
            BootState::TimedOut(_) => return self.all_aside().map_or(Claim::Nothing, Claim::PutAside),
            BootState::Ready(c) => c,
        };
        let files = match self.family.files() {
            Ok(f) => f,
            Err(e) => return self.blocked(Claim::Held, e.into()),
        };
        // The newest quit first, then what a start took that never wrote a new one. Not what was given up on.
        let mut order: Vec<Found> = Vec::new();
        for place in [Place::Auto, Place::Taken] {
            let mut same: Vec<Found> = files.iter().filter(|f| f.place == place).cloned().collect();
            same.sort_by_key(|f| std::cmp::Reverse(std::fs::symlink_metadata(&f.path).and_then(|m| m.modified()).ok()));
            order.append(&mut same);
        }
        if order.is_empty() {
            return Claim::Nothing;
        }
        let mut proof = Proof::OwnName;
        if order.iter().any(|f| f.packed && f.place == Place::Auto) {
            match self.family.mark() {
                Ok(m) => proof = Proof::Marked(m),
                Err(b) => return self.blocked(Claim::Unprotected, b),
            }
        }
        let mut chosen = None;
        for (n, f) in order.iter().enumerate() {
            match read_moment(f) {
                Ok((moment, bytes)) => {
                    chosen = Some((n, moment, bytes));
                    break;
                }
                Err(e) => eprintln!("resume from {}: {e}", f.path.display()),
            }
        }
        let Some((n, mut moment, bytes)) = chosen else {
            return self.all_aside().map_or(Claim::Nothing, Claim::PutAside);
        };
        let from = order[n].clone();
        let mut loadable = Loadable {
            bytes,
            at: moment.own.modified().ok(),
            again: from.place == Place::Taken,
            passed_over: n > 0,
            root: self.family.name(from.packed, Place::Auto),
            _proof: proof,
        };
        if !cleared.holds(&self.epochs) {
            return Claim::NotNow;
        }
        if let Volume::Fixed(why) = self.volume() {
            // It can only stay. A start that never comes back from it is counted beforehand, or it would end like this
            // every time; the count protects nothing.
            if !matches!(loadable._proof, Proof::Marked(_)) {
                match self.family.mark() {
                    Ok(m) => loadable._proof = Proof::Marked(m),
                    Err(b) => return self.blocked(Claim::Unprotected, b),
                }
            }
            if self.tries(&moment.content) >= TRIES {
                self.unsettled = true;
                self.note_held();
                return Claim::GivenUp;
            }
            if !self.tried(Some(&moment.content)) {
                return self.blocked(Claim::Unprotected, io::Error::other(format!("{why:?}")).into());
            }
            // The last thing before the core gets it: the mark is still ours, and what was read still has the name.
            if !own(&self.family.held()).and_then(|m| Ok(is_mark(&m)? && m.in_place()?)).unwrap_or(false) {
                return self.blocked(Claim::Unprotected, Blocked::InTheWay(self.family.held()));
            }
            self.trying = Some((moment, loadable.again));
            return Claim::InPlace(loadable);
        }
        // Everything else first. While Auto lies there its mark does too, and a leftover alone tells of itself.
        self.trying = Some((moment, loadable.again));
        for f in files.iter().filter(|f| f.place != Place::Prev) {
            if self.trying.as_ref().is_some_and(|(m, _)| m.is(&f.ident)) && f.path == from.path {
                continue;
            }
            if let Err(b) = self.clear_name(&f.path) {
                self.trying = None;
                return self.blocked(Claim::Held, b);
            }
        }
        let Some((m, _)) = self.trying.take() else { return Claim::Nothing };
        moment = m;
        // A second try gets a name that no Quit clears and no start loads from: if the process ends, it isn't tried again.
        let to = if loadable.again {
            match self.family.free_kept(from.packed) {
                Ok(p) => p,
                Err(e) => return self.blocked(Claim::Held, e.into()),
            }
        } else {
            self.family.name(from.packed, Place::Taken)
        };
        let old = moment.own.path().to_path_buf();
        match move_own(&mut moment.own, &to) {
            Ok(()) => {}
            Err(Moved::Unconfirmed(e)) => {
                self.held.push(moment.own);
                return self.blocked(Claim::Held, e.into());
            }
            Err(Moved::Swapped(stray)) => {
                self.see_to(stray);
                return self.blocked(Claim::Held, Moved::Swapped(None).into());
            }
            Err(e) => return self.blocked(Claim::Held, e.into()),
        }
        if loadable.again {
            follow(&old, &to);
        }
        self.trying = Some((moment, loadable.again));
        Claim::Ready(loadable)
    }

    /// Something lies there that no core got: it is put aside before anything takes its place.
    fn blocked(&mut self, claim: fn(Blocked) -> Claim, why: Blocked) -> Claim {
        eprintln!("resume: not continued, the moment stays: {why}");
        self.blocked = Some(why.clone());
        self.unsettled = true;
        self.note_held();
        claim(why)
    }

    fn all_aside(&mut self) -> Option<Aside> {
        let mut first = None;
        let files = match self.family.files() {
            Ok(f) => f,
            Err(_) => {
                self.unsettled = true;
                self.note_held();
                return Some(Aside::Stuck);
            }
        };
        let wanted = |f: &&Found| matches!(f.place, Place::Auto | Place::Taken);
        if files.iter().any(|f| f.packed && f.place == Place::Auto) && self.family.mark().is_err() {
            self.unsettled = true;
            self.note_held();
            return Some(Aside::Stuck);
        }
        for f in files.iter().filter(wanted) {
            let aside = match own(&f.path) {
                Ok(own) => self.set_aside(own),
                Err(_) => Aside::Stuck,
            };
            if aside == Aside::Stuck {
                self.unsettled = true;
                self.note_held();
                return Some(Aside::Stuck);
            }
            first.get_or_insert(aside);
        }
        if first.is_some() {
            self.tidy();
        }
        first
    }

    /// Into a free slot, where Load has it, else to a kept name. On a card that can't move it, it stays where it is.
    fn set_aside(&mut self, own: Own) -> Aside {
        if matches!(self.volume(), Volume::Fixed(_)) {
            self.unsettled = true;
            self.note_held();
            return Aside::Stuck;
        }
        let own = match self.into_slot(own) {
            Ok(n) => return Aside::Slot(n),
            Err(Some(own)) => own,
            Err(None) => return Aside::Stuck,
        };
        if own.path().as_os_str().is_empty() {
            return Aside::Stuck;
        }
        // A second try lies there already.
        let kept = !PLACES.iter().any(|p| [true, false].iter().any(|z| self.family.name(*z, *p) == own.path())) && kind_of(own.path()).is_none();
        if kept || self.keep(own).is_ok() {
            Aside::Kept
        } else {
            self.unsettled = true;
            self.note_held();
            Aside::Stuck
        }
    }

    /// Err: it didn't work, with the file as it was (None: it is looked after elsewhere).
    fn into_slot(&mut self, mut own: Own) -> Result<usize, Option<Own>> {
        // Every try would leave an empty file there.
        if matches!(self.volume(), Volume::Fixed(_)) {
            return Err(Some(own));
        }
        let from = own.path().to_path_buf();
        let packed = is_packed(&from);
        // An older version gave it a second name: it can't be cleared after the copy, and each start would make another one.
        if packed && !own.names().is_ok_and(|n| n == 1) {
            return Err(Some(own));
        }
        // Slots are raw, so that older versions can load them.
        let unpacked = if packed {
            match own.read(MAX_FILE as u64).ok().and_then(|(file, _)| Known::unpack(&file).ok()) {
                Some(u) => Some(u),
                None => return Err(Some(own)),
            }
        } else {
            None
        };
        for n in 0..slots::SLOTS {
            let to = slots::state_path(&self.family.base, n);
            if !matches!(look(&to), Look::Free) {
                continue;
            }
            let Some((known, raw)) = &unpacked else {
                match move_own(&mut own, &to) {
                    Ok(()) => {
                        follow(&from, &to);
                        return Ok(n);
                    }
                    Err(Moved::Not(e)) if e.kind() == io::ErrorKind::AlreadyExists => continue,
                    Err(Moved::Unconfirmed(_)) => {
                        follow(&from, &to);
                        self.hold(own);
                        return Err(None);
                    }
                    Err(Moved::Swapped(stray)) => {
                        self.see_to(stray);
                        return Err(None);
                    }
                    Err(Moved::Not(_)) => return Err(Some(own)),
                }
            };
            let made = match self.write_private(raw, own.modified().ok()) {
                Ok(m) => m,
                Err(_) => return Err(Some(own)),
            };
            let (slot, want) = match made.publish(&to) {
                Ok(p) => p,
                Err((made, e)) => {
                    self.drop_made(made, raw);
                    match e {
                        Moved::Not(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
                        Moved::Swapped(stray) => self.see_to(stray),
                        _ => {}
                    }
                    return Err(Some(own));
                }
            };
            // Only once the copy is proven does the packed one go. Else both stay.
            let Confirmed::Settled(after) = confirm(&slot, &want) else { return Err(Some(own)) };
            follow(&from, &to);
            match retire(own, known, after) {
                Retired::SuccessorChanged(own, back) => {
                    if let Err(Moved::Swapped(stray)) = back {
                        self.see_to(stray);
                    }
                    return Err(Some(own));
                }
                done => self.after_retire(done),
            }
            return Ok(n);
        }
        Err(Some(own))
    }

    fn leave(&mut self) {
        let Ok(files) = self.family.files() else {
            self.unsettled = true;
            self.note_held();
            return;
        };
        let newest = files.iter().filter(|f| f.place == Place::Auto).max_by_key(|f| std::fs::symlink_metadata(&f.path).and_then(|m| m.modified()).ok());
        let newest = newest.or_else(|| files.iter().find(|f| f.place == Place::Taken));
        match newest.map(read_moment) {
            Some(Ok((moment, _))) => self.origin = Some(moment),
            // Not a moment, or not readable now: it is put aside before a new one.
            Some(Err(_)) => {
                self.unsettled = true;
                self.note_held();
            }
            None => {}
        }
    }

    // ---- Saving -----------------------------------------------------------------------------------------------------

    fn write_private(&mut self, bytes: &[u8], at: Option<SystemTime>) -> io::Result<Made> {
        let mut made = make(self.family.dir(), self.family.auto().file_name().unwrap_or_default(), Kind::New)?;
        let done = made.append(bytes).and_then(|()| at.map_or(Ok(()), |at| made.set_modified(at))).and_then(|()| made.finish(bytes));
        match done {
            Ok(()) => Ok(made),
            Err(e) => {
                self.drop_made(made, bytes);
                Err(e)
            }
        }
    }

    fn save(&mut self, attempt: Attempt, boot: &dyn Boot, new: Packed) -> Published {
        let mut attempt = attempt;
        let done = 'tries: {
            for round in 0..2 {
                let made = match self.write_private(&new.file, new.at) {
                    Ok(m) => m,
                    Err(e) => break 'tries Published::Held(e.into()),
                };
                crate::trace::step("save: state synced to the SD card and read back");
                let permit = match boot.state() {
                    BootState::Ready(c) | BootState::TimedOut(Some(c)) => self.desk.take(&c, &attempt),
                    _ => Err(desk::Refused::Stale),
                };
                let permit = match permit {
                    Ok(p) => p,
                    Err(why) => {
                        self.spare(made, &new);
                        break 'tries Published::Held(self.stuck.take().unwrap_or_else(|| io::Error::other(format!("no permit: {why:?}")).into()));
                    }
                };
                match self.publish(made, &permit, &new) {
                    Step::Done => break 'tries Published::Done,
                    Step::Unconfirmed(b) => break 'tries Published::Unconfirmed(b),
                    Step::Held(made, b) => {
                        if let Some(made) = made {
                            self.spare(made, &new);
                        }
                        break 'tries Published::Held(b);
                    }
                    Step::Again if round == 0 => {
                        drop(permit);
                        match self.desk.begin() {
                            Some(a) => attempt = a,
                            None => break,
                        }
                    }
                    Step::Again => {}
                }
            }
            // What another program made of the new one is no Continue of ours.
            self.unsettled = true;
            Published::Held(io::Error::other("another program keeps changing the saved moment").into())
        };
        self.note_held();
        match &done {
            Published::Done => {
                self.captures.superseded();
                self.tidy();
            }
            Published::Unconfirmed(b) | Published::Held(b) => eprintln!("exit save: {}: {b}", self.family.auto().display()),
        }
        done
    }

    /// The steps that change names, under a permit.
    fn publish(&mut self, made: Made, permit: &Permit, new: &Packed) -> Step {
        let auto = self.family.auto();
        // The last one first, if the card hadn't confirmed it: the same file against what was written then.
        if let Some(m) = self.unconfirmed.take() {
            match confirm(&m.own, &m.content) {
                Confirmed::Settled(after) => {
                    self.mine = Some(m);
                    if self.go_on(after).is_err() {
                        self.mine = None;
                    }
                }
                Confirmed::Unproven(e) => {
                    self.unconfirmed = Some(m);
                    return Step::Held(Some(made), e.into());
                }
                // Not ours any more: it is put aside with whatever else lies there.
                Confirmed::Changed => {}
            }
        }
        self.finish_rotation();
        let pictured = std::fs::read(slots::preview_path(&auto)).ok();
        let moved = match self.vacate() {
            Ok(moved) => moved,
            Err(b) => return Step::Held(Some(made), b),
        };
        let mut made = made;
        for last in [false, true] {
            // Before every one of them: putting another program's file aside takes its time.
            if !permit.holds() {
                self.back_to_auto(moved);
                return Step::Held(Some(made), io::Error::other("the permit is void").into());
            }
            match made.publish(&auto) {
                Ok((own, content)) => {
                    slots::battery_unsaved(&auto, new.battery_unsaved);
                    let m = Moment { own, content, known: Some(new.known.clone()) };
                    return match confirm(&m.own, &m.content) {
                        Confirmed::Settled(after) => {
                            self.mine = Some(m);
                            // The moment that waited under a private name goes first. Whatever that shows about the new one
                            // is known before anything older moves.
                            let after = match self.clear_spare(after) {
                                Still::Proven(after) => after,
                                Still::Unproven(e) => {
                                    self.unconfirmed = self.mine.take();
                                    return Step::Unconfirmed(e.into());
                                }
                                Still::Changed => {
                                    self.mine = None;
                                    return Step::Again;
                                }
                            };
                            self.pictures(new, pictured.as_deref());
                            match self.go_on(after) {
                                Ok(()) => Step::Done,
                                Err(Changed) => {
                                    self.mine = None;
                                    Step::Again
                                }
                            }
                        }
                        Confirmed::Unproven(e) => {
                            self.unconfirmed = Some(m);
                            Step::Unconfirmed(e.into())
                        }
                        Confirmed::Changed => match self.family.mark().and_then(|_| self.clear_name(&auto)) {
                            Ok(()) => Step::Again,
                            Err(b) => Step::Held(None, b),
                        },
                    };
                }
                Err((m, Moved::Not(e))) if e.kind() == io::ErrorKind::AlreadyExists && !last => {
                    // Another program was quicker. Its file goes to a kept name, and then once more.
                    made = m;
                    if let Err(b) = self.family.mark().and_then(|_| self.clear_name(&auto)) {
                        self.back_to_auto(moved);
                        return Step::Held(Some(made), b);
                    }
                }
                Err((m, e)) => {
                    let e = match e {
                        Moved::Swapped(stray) => {
                            self.see_to(stray);
                            Moved::Swapped(None)
                        }
                        e => e,
                    };
                    self.back_to_auto(moved);
                    return Step::Held(Some(m), e.into());
                }
            }
        }
        Step::Again
    }

    /// Makes Auto's name free, and every other name that would count as a sign that the new one isn't settled. True: what
    /// this session wrote or went on from lay there and is under `.taken` now.
    fn vacate(&mut self) -> Result<bool, Blocked> {
        let mut moved = false;
        for _ in 0..3 {
            match self.free_auto(&mut moved).and_then(|()| self.clear_leftovers()) {
                Ok(true) => return Ok(moved),
                // Another program put an Auto there in between. It needs its mark like any other.
                Ok(false) => {}
                Err(b) => {
                    self.back_to_auto(moved);
                    return Err(b);
                }
            }
        }
        self.back_to_auto(moved);
        Err(Blocked::InTheWay(self.family.auto()))
    }

    /// Whatever isn't ours goes to a kept name. False, with nothing moved: there is an Auto again.
    fn clear_leftovers(&mut self) -> Result<bool, Blocked> {
        let files = self.family.files()?;
        if files.iter().any(|f| f.packed && f.place == Place::Auto) {
            return Ok(false);
        }
        for f in files.iter().filter(|f| f.place != Place::Prev) {
            if !self.ours(&f.ident) {
                self.clear_name(&f.path)?;
            }
        }
        Ok(true)
    }

    fn free_auto(&mut self, moved: &mut bool) -> Result<(), Blocked> {
        let (auto, taken) = (self.family.auto(), self.family.name(true, Place::Taken));
        for _ in 0..3 {
            let ident = match look(&auto) {
                Look::Free => break,
                Look::Other => return Err(Blocked::InTheWay(auto)),
                Look::Unknown(e) => return Err(e.into()),
                Look::File(i) => i,
            };
            // Whosever it is, and before what a start left makes way for it: with an Auto there nothing moves unmarked.
            self.family.mark()?;
            let mine = self.mine.as_ref().is_some_and(|m| m.is(&ident));
            if !mine && !self.origin.as_ref().is_some_and(|m| m.is(&ident)) {
                self.clear_name(&auto)?;
                continue;
            }
            if !matches!(look(&taken), Look::Free) {
                // What the last save left undone comes first.
                if let Some(m) = self.mine.as_ref().filter(|_| mine) {
                    match confirm(&m.own, &m.content) {
                        Confirmed::Settled(after) => {
                            if self.go_on(after).is_err() {
                                self.mine = None;
                                continue;
                            }
                        }
                        Confirmed::Unproven(e) => return Err(e.into()),
                        Confirmed::Changed => {
                            self.mine = None;
                            continue;
                        }
                    }
                }
                if let Look::File(i) = look(&taken) {
                    let ours = [self.replaced.take_if(|m| m.is(&i)), self.origin.take_if(|m| m.is(&i))];
                    self.keep_all(ours.into_iter().flatten().map(|m| m.own).collect())?;
                }
                self.clear_name(&taken)?;
                // That took its time, and Auto moves next.
                self.family.mark()?;
            }
            let slot = if mine { &mut self.mine } else { &mut self.origin };
            let Some(m) = slot.as_mut() else { continue };
            match move_own(&mut m.own, &taken) {
                Ok(()) => {}
                // It lies there, and its own name says what it is. The next attempt goes on from it.
                Err(Moved::Unconfirmed(e)) => {
                    if mine {
                        self.replaced = self.mine.take();
                    }
                    return Err(e.into());
                }
                Err(Moved::Swapped(stray)) => {
                    if mine {
                        self.mine = None;
                    } else {
                        self.origin = None;
                    }
                    self.see_to(stray);
                    continue;
                }
                Err(e) => return Err(e.into()),
            }
            if mine {
                self.replaced = self.mine.take();
            }
            *moved = true;
        }
        match look(&auto) {
            Look::Free => Ok(()),
            Look::Unknown(e) => Err(e.into()),
            Look::File(_) | Look::Other => Err(Blocked::InTheWay(auto)),
        }
    }

    /// The session's last moment that waited under a private name goes: the new Auto is newer, and proven once more after.
    fn clear_spare(&mut self, after: Settled) -> Still {
        let Some(spare) = self.spare.take() else { return Still::Proven(after) };
        if let Err(old) = self.release(spare, after) {
            self.spare = Some(old);
            return Still::Changed;
        }
        let Some(m) = &self.mine else { return Still::Changed };
        match confirm(&m.own, &m.content) {
            Confirmed::Settled(after) => Still::Proven(after),
            Confirmed::Unproven(e) => Still::Unproven(e),
            Confirmed::Changed => Still::Changed,
        }
    }

    /// The new Auto didn't come: the one before has the name again, if that is free. Else `.taken` tells of it.
    fn back_to_auto(&mut self, moved: bool) {
        if !moved {
            return;
        }
        let auto = self.family.auto();
        let Some(m) = self.replaced.as_mut().or(self.origin.as_mut()) else { return };
        if matches!(move_own(&mut m.own, &auto), Ok(()) | Err(Moved::Unconfirmed(_))) && self.replaced.is_some() {
            self.mine = self.replaced.take();
        }
    }

    /// The new Auto is proven: what it stands for now goes.
    fn go_on(&mut self, after: Settled) -> Result<(), Changed> {
        let mut after = Some(after);
        if let Some(old) = self.replaced.take() {
            let Some(settled) = after.take() else { return Ok(()) };
            if let Err(old) = self.release(old, settled) {
                self.replaced = Some(old);
                return Err(Changed);
            }
        }
        if self.origin.is_some() {
            if self.rotates == Rotates::Yes {
                self.rotate();
            } else if let Some(origin) = self.origin.take() {
                let settled = match (after.take(), &self.mine) {
                    (Some(s), _) => s,
                    (None, Some(m)) => match confirm(&m.own, &m.content) {
                        Confirmed::Settled(s) => s,
                        Confirmed::Unproven(_) => {
                            self.origin = Some(origin);
                            return Ok(());
                        }
                        Confirmed::Changed => {
                            self.origin = Some(origin);
                            return Err(Changed);
                        }
                    },
                    (None, None) => return Ok(()),
                };
                if let Err(origin) = self.release(origin, settled) {
                    self.origin = Some(origin);
                    return Err(Changed);
                }
            }
        }
        Ok(())
    }

    /// Empties an older moment of this session, or keeps it when it isn't one that may be. Err: its successor changed.
    fn release(&mut self, old: Moment, after: Settled) -> Result<(), Moment> {
        let Moment { own, content, known } = old;
        let Some(known) = known else {
            let _ = self.keep(own);
            return Ok(());
        };
        let from = own.path().to_path_buf();
        match retire(own, &known, after) {
            Retired::SuccessorChanged(own, back) => {
                if let Err(Moved::Swapped(stray)) = back {
                    self.see_to(stray);
                }
                Err(Moment { own, content, known: Some(known) })
            }
            Retired::Pending(own, _) => {
                self.late.push(Moment { own, content, known: Some(known) });
                Ok(())
            }
            done => {
                if matches!(done, Retired::Emptied(_)) && slots::auto_root(&from) == from {
                    let _ = std::fs::remove_file(slots::preview_path(&from));
                }
                self.after_retire(done);
                Ok(())
            }
        }
    }

    fn after_retire(&mut self, done: Retired) {
        match done {
            Retired::Emptied(stray) | Retired::Swapped(_, stray) => self.see_to(stray),
            // Two names of one file, or a file that is its own successor: both names stay whole under one of them.
            Retired::Kept(own, Kept::Successor) => drop(own),
            Retired::Kept(own, _) => {
                let _ = self.keep(own);
            }
            Retired::SuccessorChanged(own, back) => {
                if let Err(Moved::Swapped(stray)) = back {
                    self.see_to(stray);
                }
                let _ = self.keep(own);
            }
            Retired::Pending(own, e) => {
                eprintln!("moments: {} is cleared away later: {e}", own.path().display());
            }
        }
    }

    // ---- Previous quit ------------------------------------------------------------------------------------------------

    /// The moment this session went on from becomes Previous quit, and only then does the one before that go.
    fn rotate(&mut self) {
        let Some(origin) = self.origin.take() else { return };
        self.rotation = Rotation::NotMoved;
        let to = self.family.name(is_packed(origin.own.path()), Place::Prev);
        // a: the Previous quit until now steps aside, under a private name, if it is the one this session found.
        let mut old = None;
        for path in [true, false].map(|packed| self.family.name(packed, Place::Prev)) {
            let ident = match look(&path) {
                Look::Free => continue,
                Look::Other if path != to => continue,
                Look::File(i) => i,
                Look::Other | Look::Unknown(_) => {
                    self.origin = Some(origin);
                    return;
                }
            };
            match self.prev_until_now(&ident) {
                Some(mut p) if old.is_none() => {
                    let out = private_path(&path, Kind::Out);
                    match out.map_err(Moved::Not).and_then(|out| move_own(&mut p.own, &out)) {
                        Ok(()) => old = Some(p),
                        Err(e) => {
                            match e {
                                Moved::Swapped(stray) => self.see_to(stray),
                                Moved::Unconfirmed(_) => {
                                    let _ = move_own(&mut p.own, &path);
                                }
                                Moved::Not(_) => {}
                            }
                            self.remember_prev(p);
                            self.origin = Some(origin);
                            return;
                        }
                    }
                }
                _ => {
                    if self.clear_name(&path).is_err() {
                        self.origin = Some(origin);
                        if let Some(p) = old {
                            self.prev_back(p);
                        }
                        return;
                    }
                }
            }
        }
        // b: the name is free.
        let Moment { mut own, content, known } = origin;
        let from = own.path().to_path_buf();
        match move_own(&mut own, &to) {
            Ok(()) => {}
            Err(Moved::Unconfirmed(e)) => {
                eprintln!("previous quit: {} not confirmed: {e}", to.display());
                self.rotation = Rotation::MovedUnconfirmed { now_prev: own, want: content, old_prev: old };
                self.prev_picture(&from, &to);
                return;
            }
            Err(e) => {
                let taken = matches!(&e, Moved::Not(e) if e.kind() == io::ErrorKind::AlreadyExists);
                if let Moved::Swapped(stray) = e {
                    self.see_to(stray);
                } else {
                    self.origin = Some(Moment { own, content, known });
                }
                match old {
                    // Another program's file has the name: the one it stood for is kept.
                    Some(p) if taken => {
                        let _ = self.keep(p.own);
                    }
                    Some(p) => self.prev_back(p),
                    None => {}
                }
                return;
            }
        }
        self.prev_picture(&from, &to);
        self.rotation = Rotation::MovedUnconfirmed { now_prev: own, want: content, old_prev: old };
        // c and d.
        self.finish_rotation();
    }

    /// Previous quit as it was before the core ran, if that is what lies there and it is one of our moments.
    fn prev_until_now(&mut self, ident: &Ident) -> Option<Moment> {
        match std::mem::replace(&mut self.prev, PrevBase::Unread("used")) {
            PrevBase::Whole { own, content, known: Some(known) } if own.ident().is_ok_and(|i| i.same_file(ident)) => Some(Moment { own, content, known: Some(known) }),
            other => {
                self.prev = other;
                None
            }
        }
    }

    fn remember_prev(&mut self, p: Moment) {
        self.prev = PrevBase::Whole { own: p.own, content: p.content, known: p.known };
    }

    /// The Previous quit until now gets its name back, or a kept one.
    fn prev_back(&mut self, mut p: Moment) {
        let to = self.family.name(true, Place::Prev);
        match move_own(&mut p.own, &to) {
            Ok(()) | Err(Moved::Unconfirmed(_)) => self.remember_prev(p),
            Err(Moved::Swapped(stray)) => self.see_to(stray),
            Err(Moved::Not(_)) => {
                let _ = self.keep(p.own);
            }
        }
    }

    /// Previous quit has to hold what the older Continue held. Then, and only then, the one before it goes.
    fn finish_rotation(&mut self) {
        let (now_prev, want, old_prev) = match std::mem::take(&mut self.rotation) {
            Rotation::MovedUnconfirmed { now_prev, want, old_prev } => (now_prev, want, old_prev),
            other => {
                self.rotation = other;
                return;
            }
        };
        let after = match confirm(&now_prev, &want) {
            Confirmed::Settled(s) => s,
            Confirmed::Unproven(_) => {
                self.rotation = Rotation::MovedUnconfirmed { now_prev, want, old_prev };
                return;
            }
            Confirmed::Changed => {
                // Another program wrote into it, or put another file there: both that and the one before it stay.
                let to = now_prev.path().to_path_buf();
                let _ = self.clear_name(&to);
                if let Some(p) = old_prev {
                    self.prev_back(p);
                }
                return;
            }
        };
        self.rotation = Rotation::Done;
        let Some(p) = old_prev else { return };
        if let Err(p) = self.release(p, after) {
            self.rotation = Rotation::NotMoved;
            let to = now_prev.path().to_path_buf();
            let _ = self.clear_name(&to);
            self.prev_back(p);
        }
    }

    // ---- The rest -----------------------------------------------------------------------------------------------------

    fn give_back(&mut self) {
        let free = [true, false].iter().all(|z| matches!(look(&self.family.name(*z, Place::Auto)), Look::Free));
        let Some(m) = self.origin.as_mut().filter(|_| free && self.mine.is_none() && self.unconfirmed.is_none()) else { return };
        let from = m.own.path().to_path_buf();
        let to = self.family.name(is_packed(&from), Place::Auto);
        match move_own(&mut m.own, &to) {
            Ok(()) | Err(Moved::Unconfirmed(_)) => {
                if slots::auto_root(&from) == from {
                    follow(&from, &to);
                }
            }
            Err(e) => {
                eprintln!("kept Continue: couldn't put {} back: {e:?}", from.display());
                if let Moved::Swapped(stray) = e {
                    self.see_to(stray);
                }
            }
        }
    }

    /// The new moment under its private name, for the next start. An older one of this session that waited the same way goes
    /// once this one is proven.
    fn spare(&mut self, made: Made, new: &Packed) {
        // It is still where it came from, and can be fetched again.
        if self.outside {
            return self.drop_made(made, &new.file);
        }
        let Some((own, content)) = made.leave() else { return };
        let m = Moment { own, content, known: Some(new.known.clone()) };
        if let Some(old) = self.spare.take() {
            match confirm(&m.own, &m.content) {
                Confirmed::Settled(after) => {
                    if let Err(old) = self.release(old, after) {
                        self.late.push(old);
                    }
                }
                _ => self.late.push(old),
            }
        }
        self.spare = Some(m);
    }

    /// The new Auto's picture under Auto's name. `before`: the one that lay there, which goes with Previous quit.
    fn pictures(&mut self, new: &Packed, before: Option<&[u8]>) {
        if let Some(o) = self.origin.as_ref().filter(|_| self.rotates == Rotates::Yes) {
            let from = o.own.path();
            // One that was tried again has its own already.
            if slots::auto_root(from) != from || o.own.path() == self.family.auto() {
                let aside = slots::preview_path(from);
                let _ = match before {
                    Some(png) => crate::fsutil::replace_file(&aside, png),
                    None => std::fs::remove_file(&aside),
                };
            }
        }
        let auto = slots::preview_path(&self.family.auto());
        let _ = match &new.picture {
            Some(png) => crate::fsutil::replace_file(&auto, png),
            None => std::fs::remove_file(&auto),
        };
        crate::trace::step("save: preview written");
    }

    /// Previous quit's picture is the one that lay beside the moment, not one that was there before.
    fn prev_picture(&self, from: &Path, to: &Path) {
        let _ = std::fs::remove_file(slots::preview_path(&self.family.name(true, Place::Prev)));
        let _ = std::fs::rename(slots::preview_path(from), slots::preview_path(to));
    }

    // ---- Starts that never came back ------------------------------------------------------------------------------------

    fn try_files(&self) -> [PathBuf; 2] {
        let name = format!("{}-{}", family_of(self.family.auto().file_name().unwrap_or_default()), &family_of(self.family.dir().as_os_str()));
        [self.data.join("moments-tried").join(&name), std::env::temp_dir().join("pocketui-moments-tried").join(name)]
    }

    fn tries(&self, content: &Content) -> u32 {
        let id = content.hex();
        let count = |p: &PathBuf| std::fs::read_to_string(p).ok().and_then(|s| s.strip_prefix(&id)?.trim().parse().ok()).unwrap_or(0);
        self.try_files().iter().map(count).max().unwrap_or(0)
    }

    /// Counts a start with this moment before the core gets it; None: the session came to its end. Whether it is noted.
    fn tried(&self, content: Option<&Content>) -> bool {
        let files = self.try_files();
        let Some(content) = content else {
            for f in files {
                let _ = std::fs::remove_file(f);
            }
            return true;
        };
        let line = format!("{} {}\n", content.hex(), self.tries(content) + 1);
        let mut noted = false;
        for f in files {
            let _ = f.parent().map(std::fs::create_dir_all);
            noted |= crate::fsutil::write_atomic(&f, line.as_bytes()).is_ok();
        }
        noted
    }
}

/// A moment as the core gets it, with everything that is known of its file.
fn read_moment(f: &Found) -> io::Result<(Moment, Vec<u8>)> {
    let own = own(&f.path)?;
    let (file, content) = own.read(if f.packed { MAX_FILE } else { MAX_STATE } as u64)?;
    if f.packed {
        let (known, bytes) = Known::unpack(&file)?;
        return Ok((Moment { own, content, known: Some(known) }, bytes));
    }
    // No sums to check in a raw one. The core judges it.
    if file.is_empty() {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "empty"));
    }
    Ok((Moment { own, content, known: None }, file))
}

/// A moment's picture goes with it.
fn follow(from: &Path, to: &Path) {
    if let Some(picture) = picture_of(from) {
        let _ = std::fs::rename(picture, slots::preview_path(to));
    }
}
