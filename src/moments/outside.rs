//! A Continue that comes from elsewhere: RomM's, the copy in a folder of the phone, a backup, the web companion, the other
//! half of a sync conflict. Such a writer decides on what lies on the card, then fetches for minutes, and a game may have
//! been played meanwhile. So:
//!
//! * **Only while no game runs.** Every step needs an [`Exclusion`], and only a held game lock gives one. The player's own
//!   process holds that lock, so it is there also when the launcher has been started again since.
//! * **Only against what the decision saw.** A [`Glance`] is what the decision reads, and [`Glance::load`] turns that very
//!   look into a [`Seen`]. [`replace`] compares every name and the whole content of Auto and Previous quit with it before
//!   it makes or moves a single file, and uses it up. There is no other way to a `Seen`:
//!
//! ```compile_fail,E0451
//! let seen = pocket_ui::moments::outside::Seen { family: todo!(), names: vec![], whole: vec![], _private: () };
//! ```
//!
//! nor to an exclusion without the lock:
//!
//! ```compile_fail,E0451
//! let outside = pocket_ui::moments::outside::Exclusion { key: "0123456789abcdef", _private: () };
//! ```
//!
//! What is fetched meanwhile lies in pocket-ui's own folders, never beside the moments: it would be a change of its own.

use std::ffi::OsString;

use super::*;
use crate::resume_gate::Loaded;
use crate::save_copy::GameLock;

/// Nobody else of pocket-ui writes this game's files as long as it is there.
#[derive(Debug)]
pub struct Exclusion<'a> {
    key: &'a str,
    _private: (),
}

impl<'a> Exclusion<'a> {
    pub fn of(lock: &'a GameLock) -> Exclusion<'a> {
        Exclusion { key: lock.key(), _private: () }
    }

    /// Whether it is this game's.
    pub fn covers(&self, base: &Path) -> bool {
        lock_key(base) == self.key
    }
}

/// The folder of the Android player that `path` lies in: `states/<key>` with a game's moments or `saves/<key>` with what the
/// game saves itself.
fn player_folder(path: &Path) -> Option<&Path> {
    path.ancestors().find(|at| {
        let key = at.file_name().and_then(|n| n.to_str()).is_some_and(crate::save_transfer::is_key);
        key && at.parent().and_then(Path::file_name).is_some_and(|f| crate::save_transfer::FOLDERS.iter().any(|n| f == *n))
    })
}

/// A game's name without the key of a patch edition (`softpatch::patch_key`).
fn without_edition(name: &str) -> &str {
    let edition = |key: &str| key.len() == 8 && key.bytes().all(|b| b.is_ascii_hexdigit());
    name.rsplit_once(".patch-").filter(|(stem, key)| !stem.is_empty() && edition(key)).map_or(name, |(stem, _)| stem)
}

/// The name of the lock of the game whose moments lie at `base` (`save_copy::lock_game`). One game has one lock, whichever
/// core plays it and with whichever patch: every core reads the same battery save, and whoever deletes or moves the game
/// reaches all of its editions. Android keeps a game's files in `states/<key>/` and
/// `saves/<key>/`, and that key is the lock's. Anywhere else it is made of the console's folder and the game's name, the same
/// for every way that leads there and for every spelling, since a card that ignores case has one file for all of them.
pub fn lock_key(base: &Path) -> String {
    use sha2::{Digest, Sha256};
    if let Some(key) = player_folder(base).and_then(|at| at.file_name()?.to_str()) {
        return key.to_string();
    }
    let dir = base.parent().unwrap_or(Path::new("."));
    // `.cores/<core>/` lies in the console's folder.
    let dir = dir.parent().filter(|up| up.file_name().is_some_and(|n| n.eq_ignore_ascii_case(".cores"))).and_then(Path::parent).unwrap_or(dir);
    // The part of the way that is there already decides, so that the key is the same before and after a game's first save.
    let mut there = dir;
    let whole = loop {
        if let Ok(real) = there.canonicalize() {
            break real.join(dir.strip_prefix(there).unwrap_or(Path::new("")));
        }
        match there.parent() {
            Some(up) => there = up,
            None => break dir.to_path_buf(),
        }
    };
    let mut hash = Sha256::new();
    hash.update(whole.join("").as_os_str().to_string_lossy().to_lowercase());
    hash.update(without_edition(&base.file_name().unwrap_or_default().to_string_lossy().to_lowercase()));
    hash.finalize()[..8].iter().map(|b| format!("{b:02x}")).collect()
}

/// One name of the family as it was seen.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Name {
    name: OsString,
    file: bool,
    len: u64,
}

/// A file whose content the decision knows: Auto and Previous quit, in both forms.
#[derive(Debug)]
struct Whole {
    path: PathBuf,
    content: Content,
    /// None for anything that isn't one of our moments: it can be compared and moved, and is never emptied.
    known: Option<Known>,
}

impl Whole {
    fn read(path: &Path) -> io::Result<(Whole, Own, Vec<u8>)> {
        let own = own(path)?;
        // Another program's file may be larger than any moment. It is compared all the same.
        let (bytes, content) = if own.ident()?.len() > MAX_FILE as u64 { (Vec::new(), own.content()?) } else { own.read(MAX_FILE as u64)? };
        let known = is_packed(path).then(|| Known::of(&bytes).ok()).flatten();
        Ok((Whole { path: path.to_path_buf(), content, known }, own, bytes))
    }
}

/// Everything that lies under a name of this family, the numbered and the private ones too. A folder that can't be read is
/// no empty one.
fn names(family: &Family) -> io::Result<Vec<Name>> {
    let auto = family.auto();
    let own = family_of(auto.file_name().unwrap_or_default());
    let mut found = Vec::new();
    let entries = match std::fs::read_dir(family.dir()) {
        Ok(e) => e,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(found),
        Err(e) => return Err(e),
    };
    for e in entries {
        let path = e?.path();
        let name = path.file_name().unwrap_or_default().to_os_string();
        if !is_guarded(&path) || family_of(&name) != own {
            continue;
        }
        match look(&path) {
            Look::Free => return Err(io::Error::other("the folder changes")),
            Look::File(i) => found.push(Name { name, file: true, len: i.len() }),
            Look::Other => found.push(Name { name, file: false, len: 0 }),
            Look::Unknown(e) => return Err(e),
        }
    }
    found.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(found)
}

/// The Continue as it lies there, for whoever decides.
#[derive(Debug)]
pub struct Here {
    pub path: PathBuf,
    /// The whole file, as on the card.
    pub file: Vec<u8>,
    pub at: Option<SystemTime>,
}

/// What a decision is made on, read under the game's lock.
#[derive(Debug)]
pub struct Glance<'a> {
    family: Family,
    names: Vec<Name>,
    whole: Vec<Whole>,
    auto: Option<Here>,
    unsettled: bool,
    _exclusion: std::marker::PhantomData<&'a ()>,
}

/// Looks at the moments of the game at `base`. An error is never "nothing there".
pub fn glance<'a>(base: &Path, exclusion: &'a Exclusion<'_>) -> io::Result<Glance<'a>> {
    if !exclusion.covers(base) {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "another game's lock"));
    }
    let family = Family::of(base);
    let names = names(&family)?;
    let mut whole = Vec::new();
    let mut auto = None;
    for path in [true, false].map(|packed| family.name(packed, Place::Auto)) {
        if let Some((w, own, file)) = read_if_there(&path)? {
            if auto.is_none() {
                auto = Some(Here { path, file, at: own.modified().ok() });
            }
            whole.push(w);
        }
    }
    let unsettled = family.unsettled();
    Ok(Glance { family, names, whole, auto, unsettled, _exclusion: std::marker::PhantomData })
}

fn read_if_there(path: &Path) -> io::Result<Option<(Whole, Own, Vec<u8>)>> {
    match look(path) {
        Look::Free | Look::Other => Ok(None),
        Look::File(_) => Whole::read(path).map(Some),
        Look::Unknown(e) => Err(e),
    }
}

impl Glance<'_> {
    pub fn auto(&self) -> Option<&Here> {
        self.auto.as_ref()
    }

    /// Whether a start or an exit left something undone here: the Continue may be one that no core has taken.
    pub fn unsettled(&self) -> bool {
        self.unsettled
    }

    /// The decision is that another moment comes. Previous quit is read as well now, under the same lock.
    pub fn load(mut self) -> io::Result<Seen> {
        for path in [true, false].map(|packed| self.family.name(packed, Place::Prev)) {
            if let Some((w, _, _)) = read_if_there(&path)? {
                self.whole.push(w);
            }
        }
        Ok(Seen { family: self.family, names: self.names, whole: self.whole, _private: () })
    }
}

/// What lay there when the decision was made. Not `Clone`: it is used up by one attempt.
#[derive(Debug)]
pub struct Seen {
    family: Family,
    names: Vec<Name>,
    whole: Vec<Whole>,
    _private: (),
}

/// What lay there when a player was shown a choice, for as long as it takes to answer: every name, and all of Auto and
/// Previous quit. Two are equal when nothing changed in between.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Shown {
    names: Vec<Name>,
    whole: Vec<(PathBuf, Content)>,
}

impl Seen {
    pub fn shown(&self) -> Shown {
        Shown { names: self.names.clone(), whole: self.whole.iter().map(|w| (w.path.clone(), w.content.clone())).collect() }
    }
}

/// Looks for a choice, under the game's lock. An error, also a game that plays, is no answer: such a choice can't be carried
/// out later.
pub fn show(base: &Path, exclusion: &Exclusion) -> io::Result<Shown> {
    Ok(glance(base, exclusion)?.load()?.shown())
}

/// [`Family::ready_to_continue`] for the launcher. The mark is a write like any other, so only with the game's lock. Whoever has
/// that now keeps the player waiting too, and the player asks by itself: nothing is said here.
pub fn ready_to_continue(data: &Path, base: &Path) -> Result<(), Blocked> {
    match lock_soon(data, base) {
        Ok(Some(_lock)) => Family::of(base).ready_to_continue(),
        Ok(None) | Err(_) => Ok(()),
    }
}

/// What lies at one place when somebody decides about it, for as long as the decision takes: a Continue with everything
/// beside it, or any other file (a slot, a battery save).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Lay {
    Moment(Shown),
    /// None: nothing has the name.
    File(Option<Content>),
}

impl Lay {
    pub fn is_empty(&self) -> bool {
        match self {
            Lay::Moment(shown) => shown.whole.is_empty(),
            Lay::File(content) => content.is_none(),
        }
    }
}

/// Looks at `path`, under the lock of its game. A memory card or another file that belongs to no single game has none.
pub fn lay(path: &Path, exclusion: Option<&Exclusion>) -> io::Result<Lay> {
    if let Some(base) = base_of(path).filter(|b| Family::of(b).auto() == path) {
        let exclusion = exclusion.ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "no lock for a moment"))?;
        return show(&base, exclusion).map(Lay::Moment);
    }
    match look(path) {
        Look::Free => Ok(Lay::File(None)),
        Look::File(_) => Ok(Lay::File(Some(own(path)?.content()?))),
        Look::Other => Err(io::Error::new(io::ErrorKind::InvalidInput, "not a regular file")),
        Look::Unknown(e) => Err(e),
    }
}

/// What the file at `path` holds, for a file that is nobody's moment yet: a copy that waits to be chosen.
pub fn content_of(path: &Path) -> io::Result<Content> {
    own(path)?.content()
}

/// What becomes of the Continue that lies there.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Way {
    /// It was played here and a later one of the same game comes: it becomes Previous quit, as a Quit would make it.
    Follows,
    /// The new one takes its place for another reason: it goes to a kept name, and Previous quit isn't touched.
    Replaces,
}

/// What came of it.
#[derive(Debug)]
pub enum Installed {
    /// Under Auto's name, confirmed.
    Done,
    /// What the decision saw isn't what lies there now, or can't be read. Nothing was changed; decide again.
    Late,
    /// It didn't go in. Nothing that was there is gone.
    Nothing(Blocked),
    /// It has the name and the card didn't confirm it: not saved. Nothing older was cleared away for it.
    Unconfirmed(Blocked),
}

impl Packed {
    /// A whole moment as another place kept it, in the card's format. An error for anything that doesn't unpack to its end.
    pub fn from_file(file: Vec<u8>, at: Option<SystemTime>) -> io::Result<Packed> {
        let known = Known::of(&file)?;
        Ok(Packed { file, known, at, picture: None, battery_unsaved: false })
    }

    /// Its picture, a PNG.
    pub fn with_picture(self, picture: Option<Vec<u8>>) -> Packed {
        Packed { picture, ..self }
    }
}

/// Puts `new` in the place of the Continue that `seen` tells of.
pub fn replace(seen: Seen, exclusion: &Exclusion, new: Packed, way: Way) -> Installed {
    let Seen { family, names: before, whole, .. } = seen;
    if !exclusion.covers(&family.base) {
        return Installed::Nothing(io::Error::new(io::ErrorKind::InvalidInput, "another game's lock").into());
    }
    // Everything once more, before anything of ours is there. What can't be read may be anything.
    let now = (|| {
        if names(&family)? != before {
            return Ok(None);
        }
        let mut now = Vec::new();
        for w in &whole {
            let (again, own, _) = Whole::read(&w.path)?;
            if again.content != w.content {
                return Ok(None);
            }
            now.push((again, own));
        }
        io::Result::Ok(Some(now))
    })();
    let mut now = match now {
        Ok(Some(now)) => now,
        Ok(None) => return Installed::Late,
        Err(e) => {
            eprintln!("moment from elsewhere: {}: {e}", family.auto().display());
            return Installed::Late;
        }
    };
    if let Err(e) = std::fs::create_dir_all(family.dir()) {
        return Installed::Nothing(e.into());
    }
    let mut take = |path: PathBuf| now.iter().position(|(w, _)| w.path == path).map(|n| now.swap_remove(n));
    // A Continue under its mark, or beside something a start left, may be one that no core has taken. It is kept.
    let origin = (way == Way::Follows && !family.unsettled())
        .then(|| take(family.auto()))
        .flatten()
        .and_then(|(w, own)| Some(Moment { own, content: w.content, known: Some(w.known?) }));
    let prev = match (take(family.name(true, Place::Prev)), take(family.name(false, Place::Prev))) {
        (Some((w, own)), _) | (None, Some((w, own))) => PrevBase::Whole { own, content: w.content, known: w.known },
        (None, None) => PrevBase::Absent,
    };
    drop(now);
    let rotates = if origin.is_some() { Rotates::Yes } else { Rotates::No };
    let mut inner = Inner::new(family, PathBuf::new(), rotates, prev);
    inner.outside = true;
    if let Volume::Fixed(why) = inner.volume() {
        return Installed::Nothing(io::Error::new(io::ErrorKind::Unsupported, format!("{why:?}")).into());
    }
    let settled = origin.is_some();
    inner.origin = origin;
    let Some(attempt) = inner.desk.begin() else { return Installed::Nothing(io::Error::other("no attempt").into()) };
    let boot = Loaded::new(&inner.epochs);
    let done = inner.save(attempt, &boot, new);
    inner.leave_nothing_open(settled);
    match done {
        Published::Done => Installed::Done,
        Published::Unconfirmed(b) => Installed::Unconfirmed(b),
        Published::Held(b) => Installed::Nothing(b),
    }
}

impl Inner {
    /// No session comes after this one to go on with what it left. `settled`: the Continue that lay there was an ordinary one.
    fn leave_nothing_open(&mut self, settled: bool) {
        if let Rotation::MovedUnconfirmed { old_prev, .. } = std::mem::take(&mut self.rotation) {
            // The one before it waits under a private name. It is a moment like any other until its successor is proven.
            if let Some(p) = old_prev {
                let _ = self.keep(p.own);
            }
        }
        if let Some(m) = self.origin.take() {
            if m.own.path() == self.family.auto() {
                // Back where it was: the mark was only there for the move.
                if settled && self.mine.is_none() && self.unconfirmed.is_none() && m.own.in_place().unwrap_or(false) {
                    self.tidy();
                }
            } else if self.mine.is_some() {
                let _ = self.keep(m.own);
                self.tidy();
            }
        }
    }
}

// ---- A game's files under another name -----------------------------------------------------------------------------

/// How a family's move went.
#[derive(Debug, PartialEq, Eq)]
pub enum MovedTo {
    /// Everything is under the new name; how many moments that were.
    Done(usize),
    /// Moments lie under the new name already. Nothing was moved.
    Taken,
}

/// What happens when the new name has moments of its own.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IfTaken {
    Leave,
    /// Theirs stay where they are, and each of ours whose name isn't free gets a kept one beside them.
    KeepBeside,
}

impl Family {
    /// How many moments lie here, whatever they are called. The mark is none, and neither is what a move wrote down.
    fn count(&self, names: &[Name]) -> usize {
        names.iter().filter(|n| self.is_moment(&n.name)).count()
    }

    fn is_moment(&self, name: &std::ffi::OsStr) -> bool {
        Some(name) != self.held().file_name() && !matches!(kind_of(Path::new(name)), Some(Kind::Mark | Kind::Move))
    }

    /// Everything of this game that is a moment or belongs to one, under another name: also the mark, what was kept, and the
    /// private files. Before Auto moves the mark lies beside both names, so no end of the process leaves it without one.
    ///
    /// Where each file goes is written down first ([`Moving`]): a picture and the note about a battery save are as much part
    /// of it as the moment, and nothing else would tell of one that stayed behind. Nothing is ever replaced. `Err` when the
    /// card refused a step: what moved stays there, and the next call goes on with what is written down.
    pub fn move_to(&self, to: &Family, taken: IfTaken, here: &Exclusion, there: &Exclusion) -> Result<MovedTo, Blocked> {
        covers_both(self, to, here, there)?;
        let (mut count, mut begun) = (0, false);
        // Again for what came meanwhile: beside a move that is finished only now, or under a name that was free.
        for _ in 0..4 {
            let under_way = self.moving(to)?;
            let mine = names(self)?;
            if under_way.is_none() && self.count(&mine) == 0 {
                return Ok(MovedTo::Done(count));
            }
            std::fs::create_dir_all(to.dir())?;
            begun |= under_way.is_some();
            if !begun && taken == IfTaken::Leave && to.count(&names(to)?) > 0 {
                return Ok(MovedTo::Taken);
            }
            begun = true;
            if let Volume::Fixed(why) = Inner::new(to.clone(), PathBuf::new(), Rotates::No, PrevBase::Absent).volume() {
                return Err(io::Error::new(io::ErrorKind::Unsupported, format!("{why:?}")).into());
            }
            let (note, plan) = match under_way {
                Some(found) => found,
                None => {
                    let plan = self.plan(to, &mine)?;
                    (plan.write_down(self)?, plan)
                }
            };
            self.mark()?;
            to.mark()?;
            let all = self.carry_out(to, &plan, &mut count)?;
            if all {
                self.park();
                if !plan.keep_mark {
                    to.park();
                }
            }
            // Last: from here on nothing tells of the move any more, and nothing has to.
            crate::fsutil::owned::act("remove_note", &note, || std::fs::remove_file(&note))?;
        }
        Err(Blocked::InTheWay(to.auto()))
    }

    /// Ends a move to `to` that an earlier call began, and begins none: for who can't say any more whose the files here are.
    /// What was written down then says it, for those very files. Whatever came under one of their names since stays here.
    pub fn end_move_to(&self, to: &Family, here: &Exclusion, there: &Exclusion) -> Result<MovedTo, Blocked> {
        covers_both(self, to, here, there)?;
        let mut count = 0;
        for _ in 0..4 {
            let Some((note, plan)) = self.notes()?.into_iter().find(|(_, m)| m.is_to(to)) else { return Ok(MovedTo::Done(count)) };
            let was_marked = !is_free(&self.held())?;
            if !self.left_of(&plan)?.is_empty() {
                self.mark()?;
                to.mark()?;
            }
            if self.carry_out(to, &plan, &mut count)? {
                // A mark that was here before may be for the Continue that came since.
                if !was_marked || self.count(&names(self)?) == 0 {
                    self.park();
                }
                if !plan.keep_mark {
                    to.park();
                }
            } else {
                // The rest under other names, written down before the note that tells of it goes.
                self.plan(to, &self.left_of(&plan)?)?.write_down(self)?;
            }
            crate::fsutil::owned::act("remove_note", &note, || std::fs::remove_file(&note))?;
        }
        Err(Blocked::InTheWay(to.auto()))
    }

    /// The moments of `plan` that still lie here, each the very file that was written down.
    fn left_of(&self, plan: &Moving) -> io::Result<Vec<Name>> {
        let mut left = Vec::new();
        for name in names(self)?.into_iter().filter(|n| n.file) {
            let path = self.dir().join(&name.name);
            if let Some(step) = plan.steps.iter().find(|s| s.moment && !s.aside && s.from == name_bytes(&path)) {
                if step.was == Was::at(&path)? {
                    left.push(name);
                }
            }
        }
        Ok(left)
    }

    /// The steps that aren't done yet, one after the other. False: a moment's new name is taken by now, and it, like all that
    /// comes after it, needs another plan.
    fn carry_out(&self, to: &Family, plan: &Moving, count: &mut usize) -> Result<bool, Blocked> {
        let mut moment = None;
        for step in &plan.steps {
            if step.moment {
                moment = Some(step);
            }
            let (from, target) = (if step.aside { to.dir() } else { self.dir() }.join(name_of(&step.from)), to.dir().join(name_of(&step.to)));
            match look(&from) {
                Look::File(_) => {}
                // Done, by an earlier call.
                Look::Free | Look::Other => continue,
                Look::Unknown(e) => return Err(e.into()),
            }
            // Written down was another file, which has moved: this one came after it and is no part of the move.
            if Was::at(&from)? != step.was {
                continue;
            }
            // A picture or a note goes only to its own moment, which may not have come, or may have made way since.
            if let Some(moment) = moment.filter(|_| !step.moment && !step.aside) {
                let its = to.dir().join(name_of(&moment.to));
                if is_free(&its)? || Was::at(&its)? != moment.was {
                    continue;
                }
            }
            let free = is_free(&target)?;
            if !free && step.moment {
                return Ok(false);
            }
            if !free {
                // Its moment is there with another picture by now. This one belongs to nobody any more, and stays.
                continue;
            }
            match move_own(&mut own(&from)?, &target) {
                Ok(()) => *count += usize::from(step.moment),
                Err(Moved::Not(e)) if e.kind() == io::ErrorKind::AlreadyExists && step.moment => return Ok(false),
                Err(e) => return Err(e.into()),
            }
        }
        Ok(true)
    }

    /// A name for every file, none of them taken. Auto first: from then on the new name has what a start goes on from.
    fn plan(&self, to: &Family, mine: &[Name]) -> Result<Moving, Blocked> {
        // An ordinary Continue needs its mark only on the way.
        let keep_mark = self.unsettled() || !is_free(&to.held())?;
        let mut plan = Moving { to: bytes_of(to.base.as_os_str()), keep_mark, steps: Vec::new() };
        let mut order: Vec<PathBuf> = mine.iter().filter(|n| self.is_moment(&n.name)).map(|n| self.dir().join(&n.name)).collect();
        order.sort_by_key(|p| *p != self.auto());
        for from in order {
            if !matches!(look(&from), Look::File(_)) {
                if let Look::Unknown(e) = look(&from) {
                    return Err(e.into());
                }
                continue;
            }
            if let Some(kind) = kind_of(&from) {
                let target = private_path(&to.auto(), kind)?;
                plan.add(&from, &target, true, false)?;
                continue;
            }
            let named = to.dir().join(self.renamed(&from, to));
            let mut target = named.clone();
            // The name goes with everything that belongs to one. Where another moment of theirs has part of it, a kept one is
            // free of all.
            let mut theirs = plan.gives(&named);
            for p in moments_of(&named) {
                theirs |= !is_free(&p)?;
            }
            if theirs {
                target = to.free_kept_but(is_packed(&from), &|p| plan.gives_any(p))?;
            }
            for left in companions(&target) {
                // Of a moment that isn't there any more. It says nothing true about the one that comes.
                if !is_free(&left)? && !plan.steps.iter().any(|s| s.aside && s.from == name_bytes(&left)) {
                    let kept = to.free_kept_but(is_packed(&from), &|p| p == target || plan.gives_any(p))?;
                    let ending = left.extension().unwrap_or_default().to_string_lossy().into_owned();
                    plan.add(&left, &with(&kept, &format!(".{ending}")), false, true)?;
                }
            }
            plan.add(&from, &target, true, false)?;
            for (a, b) in companions(&from).into_iter().zip(companions(&target)) {
                if matches!(look(&a), Look::File(_)) && !plan.takes(&a) {
                    plan.add(&a, &b, false, false)?;
                }
            }
        }
        Ok(plan)
    }

    /// The move to `to` that was begun and not ended.
    fn moving(&self, to: &Family) -> io::Result<Option<(PathBuf, Moving)>> {
        for path in self.private(&[Kind::Move])? {
            let (bytes, _) = own(&path)?.read(MAX_FILE as u64)?;
            match serde_json::from_slice::<Moving>(&bytes) {
                Ok(m) if m.is_to(to) => return Ok(Some((path, m))),
                // To somewhere else: what isn't there yet goes to the new place instead.
                Ok(_) => std::fs::remove_file(&path)?,
                // Half of one, as we write it. Nothing moved for it.
                Err(_) if bytes.is_empty() || bytes.starts_with(b"{\"to\":[") => std::fs::remove_file(&path)?,
                Err(_) => {}
            }
        }
        Ok(None)
    }

    /// Every move that was written down here, whole.
    fn notes(&self) -> io::Result<Vec<(PathBuf, Moving)>> {
        let mut all = Vec::new();
        for path in self.private(&[Kind::Move])? {
            let (bytes, _) = own(&path)?.read(MAX_FILE as u64)?;
            if let Ok(m) = serde_json::from_slice(&bytes) {
                all.push((path, m));
            }
        }
        Ok(all)
    }

    /// `path`'s name with the common start of `to`'s names.
    fn renamed(&self, path: &Path, to: &Family) -> OsString {
        use std::os::unix::ffi::{OsStrExt, OsStringExt};
        let stem = self.base.file_name().unwrap_or_default().as_bytes().len();
        let mut name = to.base.file_name().unwrap_or_default().as_bytes().to_vec();
        name.extend_from_slice(&path.file_name().unwrap_or_default().as_bytes()[stem..]);
        OsString::from_vec(name)
    }
}

/// What a move of a game's files has to do, on the card before the first one moves. Names, not paths, but for the target.
#[derive(Debug, PartialEq, serde::Serialize, serde::Deserialize)]
struct Moving {
    to: Vec<u8>,
    /// The new name keeps its mark at the end.
    keep_mark: bool,
    steps: Vec<Step>,
}

#[derive(Debug, PartialEq, serde::Serialize, serde::Deserialize)]
struct Step {
    from: Vec<u8>,
    to: Vec<u8>,
    /// Not a picture or a note.
    moment: bool,
    /// It lies at the new place already, and only makes way there.
    aside: bool,
    /// What the file held when this was written down. Only that very file goes: another one may have its name by the time the
    /// move goes on.
    was: Was,
}

#[derive(Debug, PartialEq, serde::Serialize, serde::Deserialize)]
struct Was {
    len: u64,
    sha256: String,
}

impl Was {
    fn at(path: &Path) -> io::Result<Was> {
        let content = own(path)?.content()?;
        Ok(Was { len: content.len(), sha256: content.hex() })
    }
}

fn covers_both(from: &Family, to: &Family, here: &Exclusion, there: &Exclusion) -> io::Result<()> {
    match here.covers(&from.base) && there.covers(&to.base) {
        true => Ok(()),
        false => Err(io::Error::new(io::ErrorKind::InvalidInput, "another game's lock")),
    }
}

impl Moving {
    fn is_to(&self, to: &Family) -> bool {
        self.to == bytes_of(to.base.as_os_str())
    }

    fn add(&mut self, from: &Path, to: &Path, moment: bool, aside: bool) -> io::Result<()> {
        self.steps.push(Step { from: name_bytes(from), to: name_bytes(to), moment, aside, was: Was::at(from)? });
        Ok(())
    }

    /// Whether a step brings something to `path`.
    fn gives(&self, path: &Path) -> bool {
        self.steps.iter().any(|s| s.to == name_bytes(path))
    }

    /// Or something that belongs to a moment there.
    fn gives_any(&self, path: &Path) -> bool {
        self.gives(path) || companions(path).iter().any(|c| self.gives(c))
    }

    fn takes(&self, path: &Path) -> bool {
        self.steps.iter().any(|s| !s.aside && s.from == name_bytes(path))
    }

    fn write_down(&self, family: &Family) -> io::Result<PathBuf> {
        let bytes = serde_json::to_vec(self).map_err(io::Error::other)?;
        let mut made = make(family.dir(), family.auto().file_name().unwrap_or_default(), Kind::Move)?;
        if let Err(e) = made.append(&bytes).and_then(|()| made.finish(&bytes)) {
            clear_attempt(family, made, &bytes);
            return Err(e);
        }
        Ok(made.path().to_path_buf())
    }
}

fn bytes_of(name: &std::ffi::OsStr) -> Vec<u8> {
    use std::os::unix::ffi::OsStrExt;
    name.as_bytes().to_vec()
}

fn name_bytes(path: &Path) -> Vec<u8> {
    bytes_of(path.file_name().unwrap_or_default())
}

fn name_of(bytes: &[u8]) -> OsString {
    use std::os::unix::ffi::OsStringExt;
    OsString::from_vec(bytes.to_vec())
}

/// What belongs to the moment at `path` without being one: its picture, and the note that its battery save isn't on the card.
/// Auto and what a start took of it have both together.
fn companions(path: &Path) -> Vec<PathBuf> {
    let root = slots::auto_root(path);
    vec![slots::preview_path(&root), with(&root, ".battery-unsaved")]
}

/// The names that have the companions of `path` together with it, itself among them.
fn moments_of(path: &Path) -> Vec<PathBuf> {
    let root = slots::auto_root(path);
    let mut all = vec![with(&root, Place::Taken.suffix()), with(&root, Place::Retry.suffix()), root];
    if !all.iter().any(|p| p == path) {
        all.push(path.to_path_buf());
    }
    all
}

/// A game's moments ready to lie under a second name as well (`multidisc`): copies on the card, under private names, so that
/// nothing shows before what they are for is there.
pub struct Copies {
    to: Family,
    marked: bool,
    ready: Vec<(Made, PathBuf, PathBuf)>,
}

impl Family {
    /// Copies every moment that lies under a name here for `to`, which has to be free of any. The originals stay as they are.
    pub fn copy_for(&self, to: &Family, here: &Exclusion, there: &Exclusion) -> Result<Copies, Blocked> {
        if !here.covers(&self.base) || !there.covers(&to.base) {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "another game's lock").into());
        }
        std::fs::create_dir_all(to.dir())?;
        if to.count(&names(to)?) > 0 {
            return Err(Blocked::InTheWay(to.auto()));
        }
        if let Volume::Fixed(why) = Inner::new(to.clone(), PathBuf::new(), Rotates::No, PrevBase::Absent).volume() {
            return Err(io::Error::new(io::ErrorKind::Unsupported, format!("{why:?}")).into());
        }
        let mut copies = Copies { to: to.clone(), marked: self.unsettled(), ready: Vec::new() };
        for n in names(self)? {
            let from = self.dir().join(&n.name);
            if !n.file || kind_of(&from).is_some() || from == self.held() {
                continue;
            }
            let target = to.dir().join(self.renamed(&from, to));
            match copy_one(to, &from) {
                Ok(made) => copies.ready.push((made, from, target)),
                Err(e) => {
                    copies.drop_them();
                    return Err(e.into());
                }
            }
        }
        Ok(copies)
    }
}

fn copy_one(to: &Family, from: &Path) -> io::Result<Made> {
    let own = own(from)?;
    let (bytes, _) = own.read(MAX_STATE.max(MAX_FILE) as u64)?;
    let mut made = make(to.dir(), to.auto().file_name().unwrap_or_default(), Kind::New)?;
    let done = made.append(&bytes).and_then(|()| own.modified().map_or(Ok(()), |at| made.set_modified(at))).and_then(|()| made.finish(&bytes));
    match done {
        Ok(()) => Ok(made),
        Err(e) => {
            clear_attempt(to, made, &bytes);
            Err(e)
        }
    }
}

fn clear_attempt(family: &Family, made: Made, bytes: &[u8]) {
    if let Retired::Emptied(Some(s)) | Retired::Swapped(_, Some(s)) = discard(made, bytes) {
        if let Some(s) = family.house(s) {
            eprintln!("moments: another program's file is at {}: {}", s.path.display(), s.why);
        }
    }
}

impl Copies {
    pub fn is_empty(&self) -> bool {
        self.ready.is_empty()
    }

    /// Gives them their names, the mark first. An error leaves what isn't out yet under its private name; the originals are
    /// all there.
    pub fn publish(self) -> Result<usize, Blocked> {
        if self.ready.is_empty() {
            return Ok(0);
        }
        self.to.mark()?;
        let mut count = 0;
        for (made, _, target) in self.ready {
            let (own, want) = made.publish(&target).map_err(|(_, e)| Blocked::from(e))?;
            match confirm(&own, &want) {
                Confirmed::Settled(_) => count += 1,
                Confirmed::Unproven(e) => return Err(e.into()),
                Confirmed::Changed => return Err(Blocked::InTheWay(target)),
            }
        }
        if !self.marked {
            self.to.park();
        }
        Ok(count)
    }

    /// They aren't wanted after all.
    pub fn drop_them(self) {
        for (made, from, _) in self.ready {
            // What was written is what the original holds; if that changed since, the copy stays under its private name.
            if let Ok((bytes, _)) = own(&from).and_then(|o| o.read(MAX_STATE.max(MAX_FILE) as u64)) {
                clear_attempt(&self.to, made, &bytes);
            }
        }
    }
}

/// Moves the Continue at `path` to the free name `to` for the save history, which keeps it there for the player. The mark
/// lies beside it first, so that an end in between leaves a Continue nobody pushes out.
pub fn park_at(base: &Path, path: &Path, to: &Path, exclusion: &Exclusion) -> Result<(), Blocked> {
    if !exclusion.covers(base) {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "another game's lock").into());
    }
    let family = Family::of(base);
    let was_marked = !matches!(look(&family.held()), Look::Free);
    family.mark()?;
    let mut file = own(path)?;
    match move_own(&mut file, to) {
        Ok(()) => {}
        Err(e) => return Err(e.into()),
    }
    if !was_marked && matches!(look(&family.auto()), Look::Free) {
        family.park();
    }
    Ok(())
}

/// pocket-ui's own folder, for the writers that aren't told: the same one the launcher and pocket-core use.
pub fn data_dir() -> PathBuf {
    #[cfg(test)]
    return std::env::temp_dir().join("pocketui-test-locks");
    #[cfg(not(test))]
    std::env::var_os("POCKETUI_DATA").map_or_else(|| "/storage/.config/pocket-ui".into(), PathBuf::from)
}

/// Whether nothing outside of the game's own folder may ever get this file, by its name: the private files, whose names say
/// nothing to anybody else, and the mark, which is only true for the file it lies beside. In any case: on a card that ignores
/// it another spelling is the same file.
pub fn stays_here(name: &std::ffi::OsStr) -> bool {
    use std::os::unix::ffi::OsStrExt;
    let name = name.as_bytes().to_ascii_lowercase();
    name.starts_with(b".pui-") || name.ends_with(b".pstate.auto.z.held")
}

/// Takes the lock of the game whose moments lie at `base`, if nobody has it now. `data`: pocket-ui's own folder; a base in
/// the Android player's folder has its locks there.
pub fn lock(data: &Path, base: &Path) -> io::Result<Option<GameLock>> {
    crate::save_copy::try_lock_game(&lock_folder(data, base), &lock_key(base))
}

/// How long a writer waits for one that is only looking, or just ending. A game that plays holds its lock for longer.
const BRIEFLY: Duration = Duration::from_secs(2);

/// [`lock`], waiting a moment for somebody who is about to let go.
pub fn lock_soon(data: &Path, base: &Path) -> io::Result<Option<GameLock>> {
    crate::save_copy::lock_game(&lock_folder(data, base), &lock_key(base), BRIEFLY)
}

/// The start of the state names of the game that saved `save` itself: what its lock is made of ([`lock_key`]), also when it
/// has no state yet. `saves`: the folder with the consoles' folders in it; the Android player's says whose it is by itself.
/// None for a file outside of both.
pub fn base_of_save(states: &Path, saves: &Path, save: &Path) -> Option<PathBuf> {
    let stem = save.file_stem()?;
    if player_folder(save).is_some() {
        return Some(save.with_file_name(stem));
    }
    let mut below = save.strip_prefix(saves).ok()?.components();
    let system = below.next()?.as_os_str();
    below.next()?;
    // The states lie under the console's own name, whatever its games' folder is called.
    let system = system.to_str().and_then(crate::region_pairs::folder_system).map_or(system, std::ffi::OsStr::new);
    Some(states.join(system).join(without_card(save, stem)))
}

/// A PlayStation memory card is the game's too: `Game_1.mcd`.
fn without_card<'a>(save: &Path, stem: &'a std::ffi::OsStr) -> &'a std::ffi::OsStr {
    let card = save.extension().is_some_and(|e| ["mcd", "mcr"].iter().any(|c| e.eq_ignore_ascii_case(c)));
    let name = stem.to_str().filter(|_| card).and_then(|s| s.strip_suffix("_1").or_else(|| s.strip_suffix("_2")));
    name.filter(|s| !s.is_empty()).map_or(stem, std::ffi::OsStr::new)
}

/// The folder the lock of `base` lies in (`save_copy::BUSY` below it).
fn lock_folder(data: &Path, base: &Path) -> PathBuf {
    player_folder(base).and_then(|at| at.parent()?.parent()).unwrap_or(data).to_path_buf()
}

/// Locks for several games at once, each one once. None when somebody has one of them; then none is held.
pub fn lock_all(data: &Path, bases: &[&Path]) -> io::Result<Option<Vec<GameLock>>> {
    lock_each(data, bases, &lock)
}

/// [`lock_all`], waiting a moment as [`lock_soon`] does.
pub fn lock_all_soon(data: &Path, bases: &[&Path]) -> io::Result<Option<Vec<GameLock>>> {
    lock_each(data, bases, &lock_soon)
}

fn lock_each(data: &Path, bases: &[&Path], lock: &dyn Fn(&Path, &Path) -> io::Result<Option<GameLock>>) -> io::Result<Option<Vec<GameLock>>> {
    let mut bases: Vec<(String, &Path)> = bases.iter().map(|b| (lock_key(b), *b)).collect();
    // Always in the same order, so that two that want the same ones don't each hold half of them.
    bases.sort();
    bases.dedup_by(|a, b| a.0 == b.0);
    let mut held = Vec::new();
    for (_, base) in bases {
        match lock(data, base)? {
            Some(l) => held.push(l),
            None => return Ok(None),
        }
    }
    Ok(Some(held))
}

/// The common start of the names of the game that `path`, one of the names this module gives away, belongs to.
pub fn base_of(path: &Path) -> Option<PathBuf> {
    use std::os::unix::ffi::{OsStrExt, OsStringExt};
    const AUTO: &[u8] = b".pstate.auto";
    let name = path.file_name()?.as_bytes();
    if !is_guarded(path) || kind_of(path).is_some() {
        return None;
    }
    let at = name.windows(AUTO.len()).rposition(|w| w == AUTO)?;
    (at > 0).then(|| path.with_file_name(OsString::from_vec(name[..at].to_vec())))
}

// ---- One file at a time ---------------------------------------------------------------------------------------------

/// The common start of the names of the game that the state at `path` belongs to: a slot, Before load, Earlier, or one of
/// the names this module gives away.
pub fn game_of(path: &Path) -> Option<PathBuf> {
    use std::os::unix::ffi::{OsStrExt, OsStringExt};
    const STATE: &[u8] = b".pstate";
    let name = path.file_name()?.as_bytes();
    let at = name.windows(STATE.len()).rposition(|w| w == STATE)?;
    (at > 0).then(|| path.with_file_name(OsString::from_vec(name[..at].to_vec())))
}

/// A file that a writer is about to bring under one of a game's guarded names, and what lay there when that was decided.
#[derive(Debug)]
pub struct Ticket {
    base: PathBuf,
    target: PathBuf,
    /// For Continue itself, the only name whose moment makes way.
    seen: Option<Seen>,
}

/// Whether a file may come under a guarded name.
#[derive(Debug)]
pub enum Decided {
    Go(Ticket),
    /// The caller said no to what lies there.
    No,
    /// A game plays, or somebody else is at its files. Nothing was read.
    Busy,
}

impl Ticket {
    /// Whether the Continue that makes way, and everything beside it, is what the player was shown. True for any other name:
    /// nothing makes way there.
    pub fn is_as(&self, shown: &Shown) -> bool {
        self.seen.as_ref().is_none_or(|seen| seen.shown() == *shown)
    }
}

/// Decides under the game's lock whether a file may come to `target`. `may` gets the Continue that lies there when that is
/// what would make way. `data`: pocket-ui's own folder.
pub fn decide(data: &Path, target: &Path, may: impl FnOnce(Option<&Here>) -> bool) -> io::Result<Decided> {
    let Some(base) = base_of(target) else { return Err(io::Error::new(io::ErrorKind::InvalidInput, "not a moment's name")) };
    let Some(lock) = lock(data, &base)? else { return Ok(Decided::Busy) };
    decide_holding(&Exclusion::of(&lock), target, may)
}

/// [`decide`] for a caller that holds the game's lock.
pub fn decide_holding(exclusion: &Exclusion, target: &Path, may: impl FnOnce(Option<&Here>) -> bool) -> io::Result<Decided> {
    let base = base_of(target).filter(|b| *target != Family::of(b).held());
    let Some(base) = base else { return Err(io::Error::new(io::ErrorKind::InvalidInput, "not a moment's name")) };
    if target != Family::of(&base).auto() {
        return Ok(if may(None) { Decided::Go(Ticket { base, target: target.to_path_buf(), seen: None }) } else { Decided::No });
    }
    let glance = glance(&base, exclusion)?;
    if !may(glance.auto()) {
        return Ok(Decided::No);
    }
    let seen = Some(glance.load()?);
    Ok(Decided::Go(Ticket { base, target: target.to_path_buf(), seen }))
}

/// [`stays_here`] for any part of a way and in any spelling: a card that ignores case takes `.PUI-…` for the private name.
/// What comes from elsewhere is asked this before anything of it is written.
pub fn is_private(path: &Path) -> bool {
    path.components().any(|c| stays_here(c.as_os_str()))
}

/// `rel` with a state's ending as this module spells it: `Game.PSTATE.AUTO.Z` is the Continue of `Game` on a card that ignores
/// case, and a write to it would reach that very file past all of this. The game's own name stays as it is.
pub fn own_spelling(rel: &str) -> String {
    const STATE: &str = ".pstate";
    let name = rel.rfind('/').map_or(0, |i| i + 1);
    match rel.to_ascii_lowercase().rfind(STATE).filter(|at| *at > name) {
        Some(at) => format!("{}{}", &rel[..at], rel[at..].to_ascii_lowercase()),
        None => rel.to_string(),
    }
}

/// Brings `file`, whole and checked by the caller, to where `ticket` was given for. A Continue that lies there goes to a kept
/// name, and Previous quit stays. Under any other name nothing makes way: what comes gets a kept name when its own is taken,
/// and none when the same moment lies there already.
pub fn bring(data: &Path, ticket: Ticket, file: Vec<u8>, at: Option<SystemTime>) -> Installed {
    match lock(data, &ticket.base) {
        Ok(Some(lock)) => bring_holding(&Exclusion::of(&lock), ticket, file, at),
        Ok(None) => Installed::Late,
        Err(e) => Installed::Nothing(e.into()),
    }
}

/// What belongs to a moment that comes: it shares its fate, and never comes without it.
#[derive(Debug, Default)]
pub struct Beside {
    /// Its picture, a PNG.
    pub picture: Option<Vec<u8>>,
    /// The battery save of the exit that wrote it couldn't be written (`slots::battery_unsaved`).
    pub battery_unsaved: bool,
}

/// [`bring`] for a caller that holds the game's lock.
pub fn bring_holding(exclusion: &Exclusion, ticket: Ticket, file: Vec<u8>, at: Option<SystemTime>) -> Installed {
    bring_with(exclusion, ticket, file, at, Beside::default())
}

/// [`bring_holding`] for a moment with what belongs to it.
pub fn bring_with(exclusion: &Exclusion, ticket: Ticket, file: Vec<u8>, at: Option<SystemTime>, beside: Beside) -> Installed {
    let Ticket { base, target, seen } = ticket;
    if !exclusion.covers(&base) {
        return Installed::Nothing(io::Error::new(io::ErrorKind::InvalidInput, "another game's lock").into());
    }
    match seen {
        Some(seen) => match Packed::from_file(file, at) {
            Ok(new) => replace(seen, exclusion, new.with_picture(beside.picture).battery_unsaved(beside.battery_unsaved), Way::Replaces),
            Err(e) => Installed::Nothing(e.into()),
        },
        None => add(&Family::of(&base), &target, &file, at, beside.picture).unwrap_or_else(|e| Installed::Nothing(e.into())),
    }
}

fn add(family: &Family, target: &Path, file: &[u8], at: Option<SystemTime>, picture: Option<Vec<u8>>) -> io::Result<Installed> {
    if is_packed(target) {
        Known::of(file)?;
    } else if file.is_empty() {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "empty"));
    }
    let want = Content::of(file);
    for n in names(family)?.iter().filter(|n| n.file && n.len == want.len()) {
        let path = family.dir().join(&n.name);
        if kind_of(&path).is_none() && own(&path)?.content()? == want {
            return Ok(Installed::Done);
        }
    }
    std::fs::create_dir_all(family.dir())?;
    if let Volume::Fixed(why) = Inner::new(family.clone(), PathBuf::new(), Rotates::No, PrevBase::Absent).volume() {
        return Err(io::Error::new(io::ErrorKind::Unsupported, format!("{why:?}")));
    }
    // A raw Continue beside a packed one would only be found by a start that can't read the packed one.
    let beside = target == family.name(false, Place::Auto) && !matches!(look(&family.auto()), Look::Free);
    let mut made = make(family.dir(), family.auto().file_name().unwrap_or_default(), Kind::New)?;
    let done = made.append(file).and_then(|()| at.map_or(Ok(()), |at| made.set_modified(at))).and_then(|()| made.finish(file));
    if let Err(e) = done {
        clear_attempt(family, made, file);
        return Err(e);
    }
    let mut to = target.to_path_buf();
    for _ in 0..3 {
        if beside || !matches!(look(&to), Look::Free) {
            to = family.free_kept(is_packed(target))?;
        }
        match made.publish(&to) {
            Ok((own, want)) => {
                // A name that shares Auto's picture says nothing about this moment, and one that has a picture keeps it.
                let place = picture_of(&to).filter(|p| *p == slots::preview_path(&to));
                if let (Some(png), Some(place)) = (&picture, place) {
                    if is_free(&place)? {
                        let _ = crate::fsutil::write_atomic(&place, png);
                    }
                }
                return Ok(match confirm(&own, &want) {
                    Confirmed::Settled(_) => Installed::Done,
                    Confirmed::Unproven(e) => Installed::Unconfirmed(e.into()),
                    Confirmed::Changed => Installed::Unconfirmed(Blocked::InTheWay(to)),
                })
            }
            Err((m, Moved::Not(e))) if e.kind() == io::ErrorKind::AlreadyExists => made = m,
            Err((m, e)) => {
                clear_attempt(family, m, file);
                return Ok(Installed::Nothing(e.into()));
            }
        }
    }
    clear_attempt(family, made, file);
    Ok(Installed::Nothing(Blocked::InTheWay(to)))
}

/// Continue's own name in the game that the guarded name `path` belongs to.
pub fn auto_of(path: &Path) -> Option<PathBuf> {
    Some(Family::of(&base_of(path)?).auto())
}

/// A file that lies somewhere else, whole, with its time: what a writer brings. Nothing larger than any moment is read.
pub fn read_whole(path: &Path) -> io::Result<(Vec<u8>, Option<SystemTime>)> {
    let own = own(path)?;
    let (bytes, _) = own.read(MAX_STATE.max(MAX_FILE) as u64)?;
    Ok((bytes, own.modified().ok()))
}

/// Whether `file` can't be the moment that the name `path` promises.
pub fn damaged(path: &Path, file: &[u8]) -> bool {
    file.is_empty() || (is_packed(path) && Known::of(file).is_err())
}
