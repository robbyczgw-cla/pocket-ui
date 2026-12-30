//! The player's choice between two saves of one game ([`Conflict`]). [`open`] says what there is to choose, [`resolve`] does
//! it. Either way both saves are kept, nothing is written over a version of RomM's that wasn't shown, and an end at any
//! step leaves the choice open or finished, never half done:
//!
//! * [`Choice::Romms`] puts the shown version in place here, with RomM's head of that time as the version agreed on. When it
//!   isn't the head itself, the next sync sends it up over exactly that head; another one there by then is asked about.
//! * [`Choice::Ours`] sends the save here over exactly that head, both of RomM's versions kept here first.

use super::*;

/// What was shown to the player. [`resolve`] does nothing when any of it is different by then.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Seen {
    pub conflict: Conflict,
    /// The save here: its MD5, size and file time.
    pub md5: String,
    pub size: u64,
    pub time: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Choice {
    /// RomM's version ([`Conflict::remote`]) goes on here.
    Romms,
    /// The save here goes on, on RomM too.
    Ours,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Resolved {
    Done,
    /// The save here or RomM's changed since it was shown. The game's next sync knows whether there is still something to
    /// choose, and what ([`open`]).
    Changed,
    /// RomM couldn't be asked: nothing changed, the choice stays open.
    Offline(Failure),
    /// RomM's channel is in Hardcore mode, which takes no save from here.
    Hardcore,
    /// This Pocket has no id on RomM, so RomM couldn't refuse an upload over a newer save: pair again.
    NoDevice,
    /// A game runs or is about to start.
    Playing,
    /// The save went up without an answer. The next sync sees whether it arrived.
    Unknown,
    /// Nothing changed, or its end is made up for by the next start or sync.
    Failed(String),
    Cancelled,
}

/// What there is to choose for game `rom_id`; None when nothing is.
pub fn open(data_dir: &Path, rom_id: u64, place: &dyn Place) -> Option<Seen> {
    let conflict = Book::load(data_dir).conflict(rom_id)?.clone();
    let (bytes, time) = place.read().ok()?.filter(|(b, _)| !is_blank(b))?;
    Some(Seen { conflict, md5: crate::md5::hex(&bytes), size: bytes.len() as u64, time })
}

/// Does what the player chose for what was `seen`. Blocks: a worker's job. `stop`: the player went back.
pub fn resolve(ctx: &Ctx, rom_id: u64, rom_file: Option<&RomFileHint>, place: &dyn Place, seen: &Seen, choice: Choice, stop: &AtomicBool) -> Resolved {
    let one = loop {
        match ONE.try_lock() {
            Ok(one) => break one,
            Err(std::sync::TryLockError::Poisoned(e)) => break e.into_inner(),
            Err(_) if stop.load(Ordering::Acquire) => return Resolved::Cancelled,
            Err(_) => std::thread::sleep(std::time::Duration::from_millis(20)),
        }
    };
    ctx.gate.cancel_wake();
    let (mut run, _) = match begin(ctx, rom_id, rom_file, place, stop, None, &one) {
        Ok(begun) => begun,
        Err(o) => return said(o),
    };
    let shown = |run: &Run| run.book.conflict(rom_id) == Some(&seen.conflict) && run.local_md5() == Some(seen.md5.as_str());
    if !shown(&run) {
        return Resolved::Changed;
    }
    let state = match read_slot_state(ctx.net, ctx.server, ctx.token, rom_id, rom_file, None, seen.conflict.head.channel_id.is_some(), stop) {
        Ok(state) => state,
        Err(Failure::Stopped) => return Resolved::Cancelled,
        Err(f) => return Resolved::Offline(f),
    };
    if let Some(SlotProblem::UnusableCurrent(why)) = state.problem {
        return Resolved::Failed(why);
    }
    run.target = state.target;
    let Some(head) = state.save.filter(|s| seen.conflict.head.is(&Remote::of(s, &run.target))) else { return Resolved::Changed };
    if run.entry().is_none() {
        return Resolved::Changed;
    }
    let remote = &seen.conflict.remote;
    match choice {
        Choice::Romms => match run.replace(&remote.save(), Remote::of(&head, &run.target), true) {
            Ok(()) => Resolved::Done,
            Err(o) => said(o),
        },
        Choice::Ours => {
            if run.channel_is_hardcore() {
                return Resolved::Hardcore;
            }
            if !run.is_channel_target() && ctx.device_id.is_none() {
                return Resolved::NoDevice;
            }
            // RomM's head last: RomM 5.4 takes the version read last for the one this Pocket knows.
            let mut theirs = vec![head];
            if remote.save_id != theirs[0].id {
                theirs.insert(0, remote.save());
            }
            for s in &theirs {
                let kept = download(ctx, s, stop).and_then(|bytes| run.write(|| place.keep(&bytes))?.map_err(Outcome::Failed));
                if let Err(o) = kept {
                    return said(o);
                }
            }
            if let Err(why) = run.unchanged() {
                return if why == CHANGED { Resolved::Changed } else { Resolved::Failed(why) };
            }
            match run.send() {
                Sent::Kept(id) => {
                    run.agreed(seen.md5.clone(), id);
                    Resolved::Done
                }
                Sent::Behind => Resolved::Changed,
                Sent::HardcoreProtected => Resolved::Hardcore,
                Sent::Late if stop.load(Ordering::Acquire) => Resolved::Cancelled,
                Sent::Late => Resolved::Playing,
                Sent::NotOnTop => Resolved::Failed(NOT_ON_TOP.into()),
                Sent::Failed(Failure::Stopped) => Resolved::Cancelled,
                Sent::Failed(Failure::CantWrite) => Resolved::Failed(Failure::CantWrite.words()),
                Sent::Failed(_) => Resolved::Unknown,
            }
        }
    }
}

fn said(o: Outcome) -> Resolved {
    match o {
        Outcome::Waiting(Failure::Stopped) | Outcome::Same => Resolved::Cancelled,
        Outcome::Waiting(f) | Outcome::NotFetched(f) => Resolved::Offline(f),
        Outcome::Late => Resolved::Playing,
        Outcome::Failed(why) => Resolved::Failed(why),
        _ => Resolved::Changed,
    }
}
