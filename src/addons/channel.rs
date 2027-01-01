//! Which add-on list counts.
//!
//! The card keeps the newest list's serial and hash and every blocked version in two slots, and the signed lists
//! themselves beside them. An older list never replaces a newer one, two different lists never pass under one serial, and
//! a blocked version stays blocked as long as any of the three sources still names it. What can't be read is never
//! taken for empty.
//!
//! This module decides and defines the fields. Writing the two slots safely is the caller's part ([`Keep`]).

use super::catalog::{bad, Invalid, Json, List, Rule, SignedList, MAX_LIST, MAX_SERIAL, MAX_SIG};
use crate::fsutil::dirfd::{DirFd, EntryKind, FileId};
use serde::Serialize;
use std::collections::BTreeSet;
use std::io;
use std::path::Path;

/// What each of the two slots keeps about the channel.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct ChannelState {
    /// The newest list's serial, 0 before the first list.
    pub serial: u64,
    /// The SHA-256 of that list, empty before the first one.
    pub list_sha256: String,
    pub revoked: BTreeSet<String>,
}

impl ChannelState {
    fn of(list: &List) -> ChannelState {
        ChannelState { serial: list.serial, list_sha256: list.sha256.clone(), revoked: list.revoked.clone() }
    }

    /// Reads the three fields out of a slot's JSON object. Other fields there belong to somebody else; one of these three
    /// missing or broken makes the slot a damaged one.
    pub fn read(slot: &[u8]) -> Result<ChannelState, Invalid> {
        let slot = Json::read(slot)?;
        let field = |key: &str| slot.get(key).ok_or(Invalid::Content(Rule::Fields));
        let state = ChannelState {
            serial: field("serial")?.whole(0, MAX_SERIAL)?,
            list_sha256: field("list_sha256")?.text()?.to_string(),
            revoked: field("revoked")?.revoked()?,
        };
        let fits = if state.serial == 0 {
            state.list_sha256.is_empty() && state.revoked.is_empty()
        } else {
            super::catalog::is_sha256(&state.list_sha256)
        };
        if fits { Ok(state) } else { bad(Rule::State) }
    }
}

/// What was found in one of the two slots.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Slot {
    /// Never written.
    Empty,
    Good(ChannelState),
    /// Read, but half written or changed.
    Damaged,
    /// The card gave an error. Not the same as empty.
    Unreadable,
}

/// Why nothing new is installed, or the installed version isn't started.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refusal {
    /// What was seen before can't be told for sure from this card. The installed version may need a repair.
    Repair,
    /// Older than a list this card has already seen.
    Older,
    /// The serial of a list already seen, but other bytes.
    Changed,
    /// It leaves out a version that is blocked already. Nothing is ever unblocked.
    ForgetsBlocked,
    /// This version is blocked.
    Blocked,
    /// The card didn't take the new state.
    NotSaved,
}

/// Puts an accepted list on the card. The order is [`Known::admit`]'s: the signed list first, then both slots.
pub trait Keep {
    /// Keeps the list's bytes and signature under [`stem`]. Ok means they are on the card for good.
    fn save_list(&mut self, list: &SignedList) -> io::Result<()>;
    /// Writes this state into both slots, one after the other. Ok means both are on the card for good.
    fn save_state(&mut self, state: &ChannelState) -> io::Result<()>;
}

/// A list that may be installed from: newest, complete, and remembered on the card. Only [`Known::admit`] makes one.
#[derive(Debug, PartialEq, Eq)]
pub struct Admitted(List);

impl Admitted {
    pub fn list(&self) -> &List {
        &self.0
    }
}

/// Everything this card knows about the channel.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Known {
    slots: [Slot; 2],
    /// The signed lists kept beside the slots. None: the folder or a file in it can't be read.
    lists: Option<Vec<List>>,
}

impl Known {
    /// `lists` is what [`saved_lists`] gave; its error counts as "can't be told", never as "there are none".
    pub fn new(slots: [Slot; 2], lists: io::Result<Vec<SignedList>>) -> Known {
        Known { slots, lists: lists.ok().map(|l| l.into_iter().map(|l| l.list).collect()) }
    }

    fn states(&self) -> impl Iterator<Item = &ChannelState> {
        self.slots.iter().filter_map(|s| if let Slot::Good(state) = s { Some(state) } else { None })
    }

    fn lists(&self) -> &[List] {
        self.lists.as_deref().unwrap_or_default()
    }

    /// Every blocked version any source names. Holds whatever else is broken.
    pub fn revoked(&self) -> BTreeSet<String> {
        self.states().flat_map(|s| &s.revoked).chain(self.lists().iter().flat_map(|l| &l.revoked)).cloned().collect()
    }

    /// Whether what was seen before is certain: both slots say the same, or one slot can be read and a signed list is
    /// at least as new. A slot that gave a read error may hold anything, so then only a repair helps.
    fn certain(&self) -> bool {
        let Some(lists) = &self.lists else { return false };
        match &self.slots {
            [Slot::Unreadable, _] | [_, Slot::Unreadable] => false,
            [Slot::Empty, Slot::Empty] => true,
            [Slot::Good(a), Slot::Good(b)] if a == b => true,
            _ => {
                let newest = self.states().map(|s| s.serial).max();
                newest.is_some_and(|newest| lists.iter().any(|l| l.serial >= newest))
            }
        }
    }

    /// Whether the installed version with this full manifest hash may start. Asked before every start.
    pub fn may_start(&self, manifest_sha256: &str) -> Result<(), Refusal> {
        if self.revoked().contains(manifest_sha256) {
            return Err(Refusal::Blocked);
        }
        // Something is installed, so two slots that were never written are a loss, not a beginning.
        if !self.certain() || self.states().next().is_none() {
            return Err(Refusal::Repair);
        }
        Ok(())
    }

    /// Whether `list` may follow what this card has seen. The way it came doesn't matter: network, card or kept copy.
    fn check(&self, list: &List) -> Result<(), Refusal> {
        if !self.certain() {
            return Err(Refusal::Repair);
        }
        let seen = self.states().map(|s| (s.serial, s.list_sha256.as_str())).chain(self.lists().iter().map(|l| (l.serial, l.sha256.as_str())));
        for (serial, sha256) in seen {
            if list.serial < serial {
                return Err(Refusal::Older);
            }
            if list.serial == serial && list.sha256 != sha256 {
                return Err(Refusal::Changed);
            }
        }
        if !self.revoked().is_subset(&list.revoked) {
            return Err(Refusal::ForgetsBlocked);
        }
        Ok(())
    }

    /// Accepts a list and has it remembered. Without both on the card there is nothing to install from: an app that
    /// forgot this list could be handed an older one the next time. What the list blocks counts from here on, also when
    /// the card didn't take it.
    pub fn admit(&mut self, new: &SignedList, keep: &mut dyn Keep) -> Result<Admitted, Refusal> {
        self.check(&new.list)?;
        let state = ChannelState::of(&new.list);
        let remembered = self.slots.iter().all(|s| matches!(s, Slot::Good(s) if *s == state));
        let kept = self.lists().contains(&new.list);
        if !remembered && !kept {
            self.lists.iter_mut().for_each(|lists| lists.push(new.list.clone()));
        }
        if !(remembered && kept) {
            keep.save_list(new).map_err(|_| Refusal::NotSaved)?;
        }
        if !remembered {
            keep.save_state(&state).map_err(|_| Refusal::NotSaved)?;
            self.slots = [Slot::Good(state.clone()), Slot::Good(state)];
        }
        Ok(Admitted(new.list.clone()))
    }
}

/// The name a list is kept under, without `.json` and `.sig`.
pub fn stem(list: &List) -> String {
    format!("{}-{}", list.serial, &list.sha256[..16])
}

/// More files than this in the folder is not our doing.
const MAX_ENTRIES: usize = 4096;

/// A list in the folder, and the two files it was read from.
pub(super) struct Saved {
    pub list: SignedList,
    pub json: (String, FileId),
    pub sig: (String, FileId),
}

/// Every list in the folder that is signed by us, whatever its file is called. A list that isn't is passed over: it says
/// nothing. An error is one of reading, and means that a blocked version may have gone unseen.
pub fn saved_lists(folder: &DirFd, key: &[u8; 32]) -> io::Result<Vec<SignedList>> {
    Ok(saved_files(folder, key)?.into_iter().map(|s| s.list).collect())
}

/// [`saved_lists`], with the files. Whoever deletes a list takes these, not the ones [`stem`] would name.
pub(super) fn saved_files(folder: &DirFd, key: &[u8; 32]) -> io::Result<Vec<Saved>> {
    let entries = folder.read_all_entries()?;
    if entries.len() > MAX_ENTRIES {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let mut lists = Vec::new();
    for entry in entries.iter().filter(|e| e.kind == EntryKind::File && e.size <= MAX_LIST) {
        let Some(stem) = entry.name.to_str().and_then(|n| n.strip_suffix(".json")) else { continue };
        let (json_name, sig_name) = (format!("{stem}.json"), format!("{stem}.sig"));
        let (raw, json) = folder.read_rel_file_bounded(Path::new(&json_name), MAX_LIST)?;
        let (sig, sig_id) = match folder.read_rel_file_bounded(Path::new(&sig_name), MAX_SIG) {
            Ok(sig) => sig,
            // Half a pair: the power went between the two files, or it is no signature at all.
            Err(e) if matches!(e.kind(), io::ErrorKind::NotFound | io::ErrorKind::InvalidData) => continue,
            Err(e) => return Err(e),
        };
        if let Ok(list) = SignedList::read(&raw, &sig, key) {
            lists.push(Saved { list, json: (json_name, json), sig: (sig_name, sig_id) });
        }
    }
    Ok(lists)
}

#[cfg(test)]
#[path = "channel_tests.rs"]
mod tests;
