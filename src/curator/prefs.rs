//! Settings → Curator and the smart shelves, in `curator.json` in the data directory. Shelves that exclude something are in a
//! file of their own (`store`); `Prefs::shelves` has them all.

use std::path::Path;

use serde::{Deserialize, Serialize};

use super::lens::Lens;
use super::sort::Order;
use super::store::{CuratorStore, Lenses};
use crate::list_guard::{Reading, Replaced};

pub const FILE: &str = "curator.json";

fn yes() -> bool {
    true
}

fn is_off(on: &bool) -> bool {
    !on
}

/// A Lens saved under a name. It updates itself: what it lists is worked out from the index each time.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SmartShelf {
    pub name: String,
    pub lens: Lens,
    /// Shown as a row on Home (a new shelf is).
    #[serde(default = "yes")]
    pub pinned: bool,
    /// The order of its games (by name unless the player chose another); written only when it isn't by name.
    #[serde(default, skip_serializing_if = "Order::is_name")]
    pub order: Order,
    /// The marks of its versions in `smart-shelves.json` (`store`); none: a shelf of `curator.json`. A save sets them.
    #[serde(skip)]
    pub tags: Vec<String>,
}

impl SmartShelf {
    /// Whether `curator.json` has it, which every version of pocket-ui reads.
    pub fn is_plain(&self) -> bool {
        self.tags.is_empty() && !self.lens.excludes()
    }
}

/// `curator.json` never gets a shelf that older versions would show without its exclusions.
fn plain_only<S: serde::Serializer>(shelves: &[SmartShelf], s: S) -> Result<S::Ok, S::Error> {
    s.collect_seq(shelves.iter().filter(|s| s.is_plain()))
}

/// The switches of Settings → Curator (defaults from docs/CURATOR.md) and the smart shelves.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Prefs {
    /// Lens & smart shelves on Home: as the Curator row with the pinned shelves, or as the Lens alone (`lens_row`).
    #[serde(default = "yes")]
    pub lens: bool,
    /// Home has the Lens as a row of its own beside Just Play instead of the Curator row, until there is a smart shelf
    /// for Curator's list (`Prefs::lens_alone`). What a new Pocket starts with; a file without the key keeps its Curator row.
    #[serde(default, skip_serializing_if = "is_off")]
    pub lens_row: bool,
    /// Just Play on Home (A starts a suitable game, X shows it first). Its own switch since the Lens one stopped being the
    /// way to find a game to play; a `curator.json` from before it has no key and follows the Lens it had (`Prefs::load`).
    #[serde(default = "yes")]
    pub just_play: bool,
    /// Echoes on the game card.
    #[serde(default = "yes")]
    pub echoes: bool,
    /// Lists that mix systems show a game owned on several systems once.
    #[serde(default = "yes")]
    pub merge_versions: bool,
    /// Echoes also names games that are not on this device.
    #[serde(default)]
    pub not_on_device: bool,
    /// Pixel Path in the pause menu (`app_pixel_path.rs`); pocket-ui keeps a copy in `App::pixel_path`.
    #[serde(default)]
    pub pixel_path: bool,
    /// "Pixel Path over every game" until 2026-10-25, now Settings → Playing → Over the game (`over_game`): read so
    /// pocket-ui's start can move it there once (`over_game::adopt_curator`). Written only until that has worked, so a
    /// shelf saved in between doesn't lose it.
    #[serde(default, skip_serializing_if = "is_off")]
    pub pixel_live: bool,
    #[serde(default, serialize_with = "plain_only")]
    pub shelves: Vec<SmartShelf>,
    /// Play history (`play_log`, Curator → History, the Year in review): on by default. Off records nothing new.
    #[serde(default = "yes")]
    pub history: bool,
    /// `history` is off because nobody knows what the player had: the file couldn't be read, and its last good copy may be
    /// from before the switch. Kept with a save, so the next start doesn't take that for the player's choice either. It
    /// goes when the file can be read again before such a save, or when the player sets the switch.
    #[serde(default, skip_serializing_if = "is_off")]
    pub history_unknown: bool,
    /// How the file was read, and what its first save has to keep. It goes with every copy of these switches.
    #[serde(skip)]
    pub guard: crate::list_guard::Guard,
    /// What `smart-shelves.json` says beside its shelves.
    #[serde(skip)]
    pub store: CuratorStore,
}

impl Default for Prefs {
    /// A new Pocket: the Lens is one quiet row beside Just Play; the Curator row, Echoes and Merge versions are Enthusiast's.
    /// A Pocket that was set up before (`Prefs::load`) keeps them on without a file.
    fn default() -> Prefs {
        Prefs { lens: true, lens_row: true, just_play: true, echoes: false, merge_versions: false, not_on_device: false, pixel_path: false, pixel_live: false, shelves: Vec::new(), history: true, history_unknown: false, guard: Default::default(), store: Default::default() }
    }
}

/// Whether the play history of `data_dir` may be carried to another device or added to: on by default, and off when the
/// player switched it off or a `curator.json` that is there can't be read (its backup may be from before the switch).
pub fn shares_history(data_dir: &Path) -> bool {
    let path = data_dir.join(FILE);
    // The entry itself: a link that leads nowhere is there and can't be read.
    match std::fs::symlink_metadata(&path) {
        Ok(_) => std::fs::read(&path).is_ok_and(|bytes| history_in(&bytes)),
        // Gone, and only its last good copy left: `Prefs::load` takes that, and nobody knows what the file said last.
        Err(e) => e.kind() == std::io::ErrorKind::NotFound && std::fs::symlink_metadata(crate::fsutil::backup_path(&path)).is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound),
    }
}

/// [`shares_history`] for the contents of a `curator.json`.
pub fn history_in(bytes: &[u8]) -> bool {
    serde_json::from_slice::<Prefs>(bytes).is_ok_and(|p| p.history)
}

/// Whether the first start of `data_dir` was finished. The welcome saves `settings.json` on the way too (language, text
/// size) with `onboarded` still off; one that can't be read is from a Pocket in use (`Settings::load` skips the welcome),
/// something else with its name is not (`fsutil::never_saved`).
fn first_start_ran(data_dir: &Path) -> bool {
    let path = data_dir.join("settings.json");
    // No answer from the card is no missing file.
    !crate::fsutil::certainly_missing(&path).unwrap_or(false)
        && !crate::fsutil::never_saved(&path)
        && crate::fsutil::read_json_or_backup::<serde_json::Value>(&path)
            .and_then(|v| v.get("onboarded").and_then(serde_json::Value::as_bool))
            .unwrap_or(true)
}

/// Whether what has the name of `curator.json` is certainly no choice of the player's: something that is no file, without a
/// copy beside it (`fsutil::never_saved`), on a Pocket whose first start is still open. It only kept that from ending. After
/// the first start the same is a lost file, and nobody knows what it said.
fn nothing_chosen_yet(data_dir: &Path) -> bool {
    crate::fsutil::never_saved(&data_dir.join(FILE)) && !first_start_ran(data_dir)
}

/// Where each shelf of `before` is in `after`, None when it is gone: the shelf of its name, else the one its filters were
/// renamed to. For what holds a shelf by its place while the list changes from elsewhere (`App::curator_follow_shelves`).
pub fn shelves_moved(before: &[SmartShelf], after: &[SmartShelf]) -> Vec<Option<usize>> {
    let mut taken = vec![false; after.len()];
    let mut moved: Vec<Option<usize>> = before
        .iter()
        .map(|b| {
            let at = (0..after.len()).find(|&i| !taken[i] && after[i].name == b.name)?;
            taken[at] = true;
            Some(at)
        })
        .collect();
    // A new name for the same filters, only where there is no doubt which one it is.
    let lost: Vec<usize> = (0..before.len()).filter(|&i| moved[i].is_none()).collect();
    for &i in &lost {
        let mut same = (0..after.len()).filter(|&k| !taken[k] && after[k].lens == before[i].lens);
        if let (Some(at), None) = (same.next(), same.next()) {
            if lost.iter().filter(|&&k| before[k].lens == before[i].lens).count() == 1 {
                moved[i] = Some(at);
            }
        }
    }
    moved
}

/// Characters a shelf's name may have.
pub const SHELF_NAME_MAX: usize = 40;

/// What makes two names the same, for shelves and labels, here, in the browser and in the sync: the name in lower case, in every
/// script ("Ära" and "ära").
pub fn name_key(name: &str) -> String {
    name.to_lowercase()
}

/// `name` tidied (spaces, [`SHELF_NAME_MAX`], "Shelf" for nothing) and, while it is `taken`, with the first free number:
/// "Racing 2". A long one is cut further to make room for that.
pub(super) fn free_name(name: &str, taken: impl Fn(&str) -> bool) -> String {
    let cut = |name: &str, max: usize| name.chars().take(max).collect::<String>();
    let base = cut(&name.split_whitespace().collect::<Vec<_>>().join(" "), SHELF_NAME_MAX);
    let base = if base.is_empty() { "Shelf".to_string() } else { base };
    let mut name = base.clone();
    let mut n = 2;
    while taken(&name) {
        let number = format!(" {n}");
        name = format!("{}{number}", cut(&base, SHELF_NAME_MAX - number.len()).trim_end());
        n += 1;
    }
    name
}

impl Prefs {
    pub fn load(data_dir: &Path) -> Prefs {
        let (saved, guard) = crate::list_guard::read(&data_dir.join(FILE));
        let mut p: Prefs = saved.unwrap_or_else(|| Prefs::when_nothing_is_saved(data_dir));
        // Just Play went with the Lens switch until it got its own: a player who had the Lens off had no Just Play, and
        // keeps none until they switch it on (a file that has the key says what it says).
        if !p.lens && p.saved_without_just_play(data_dir) {
            p.just_play = false;
        }
        (p.store, p.shelves) = CuratorStore::load(data_dir, std::mem::take(&mut p.shelves));
        p.curator_stays();
        // Recording what the player had switched off can't be taken back; a gap in the history can be lived with.
        p.history_unknown |= matches!(guard.reading(), Reading::Backup | Reading::Unreadable) && !nothing_chosen_yet(data_dir);
        p.history &= !p.history_unknown;
        p.guard = guard;
        p
    }

    /// Without a `curator.json`: a Pocket whose first start ran in an older version always had the Curator row, Echoes and
    /// Merge versions on by default, and keeps them; a new one starts as Simple does. A new Pocket's own file is written as
    /// its first start ends (`keep_first`), so its next start doesn't take it for an older one.
    fn when_nothing_is_saved(data_dir: &Path) -> Prefs {
        if first_start_ran(data_dir) {
            Prefs { lens_row: false, echoes: true, merge_versions: true, ..Prefs::default() }
        } else {
            Prefs::default()
        }
    }

    /// Whether Home shows the Lens by itself: until there is a smart shelf, whose list is Curator's.
    pub fn lens_alone(&self) -> bool {
        self.lens && self.lens_row && self.shelves.is_empty()
    }

    /// With a smart shelf the Curator row is there for good: deleting the last one from its list doesn't take the list away.
    pub fn curator_stays(&mut self) {
        self.lens_row &= self.shelves.is_empty();
    }

    /// Writes a new Pocket's `curator.json` when its first start ends, before `settings.json` says so. Settings that are
    /// there already (a choice made on the way, a card with older ones) stay as they are. False: the next start would find
    /// none, because the card refused them or something else than a file has the name.
    pub fn keep_first(&self, data_dir: &Path) -> bool {
        let path = data_dir.join(FILE);
        let refused = |why: String| {
            eprintln!("curator: {FILE} can't hold the start settings: {why}");
            false
        };
        // The entry itself: a link that leads nowhere is no missing file, and nothing the next start can read.
        match std::fs::symlink_metadata(&path) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return self.save(data_dir),
            Err(e) => return refused(e.to_string()),
            Ok(_) if !path.is_file() => return refused(std::io::Error::from_raw_os_error(libc::EISDIR).to_string()),
            Ok(_) => {}
        }
        if let Err(e) = std::fs::read(&path) {
            return refused(e.to_string());
        }
        if crate::fsutil::read_json_or_backup::<Prefs>(&path).is_some() {
            return true;
        }
        // Damaged, with no good copy: it is kept beside the new one, whatever was there when these were loaded.
        let (_, guard) = crate::list_guard::read::<Prefs>(&path);
        Prefs { guard, ..self.clone() }.save(data_dir)
    }

    /// Whether there is a `curator.json` that has no `just_play` key (it was saved by a version without the switch).
    fn saved_without_just_play(&self, data_dir: &Path) -> bool {
        std::fs::read_to_string(data_dir.join(FILE))
            .ok()
            .and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok())
            .is_some_and(|v| v.is_object() && v.get("just_play").is_none())
    }

    /// How `curator.json` was read by [`load`](Self::load): without a readable one there are no smart shelves here, which says
    /// nothing about the player having removed them (`library_sync`).
    pub fn reading(&self) -> Reading {
        self.guard.reading()
    }

    /// The play history switch for a save over `file`, and whether it is still unknown. An unknown one is looked up in the
    /// file once more, which the save is about to replace; on means the player just switched it on.
    fn history_to_save(&self, file: &Path) -> (bool, bool) {
        if !self.history_unknown || self.history {
            return (self.history, false);
        }
        match crate::list_guard::read::<Prefs>(file) {
            (Some(p), guard) if guard.reading() == Reading::Good => (p.history && !p.history_unknown, p.history_unknown),
            _ => (false, true),
        }
    }

    /// Saves the switches and every shelf; `replaced`: from a sync, with other devices' values in place of these. What the
    /// store and the shelves are from then on.
    fn commit(&self, data_dir: &Path, replaced: Option<Vec<Replaced>>) -> std::io::Result<(CuratorStore, Vec<SmartShelf>)> {
        let file = data_dir.join(FILE);
        self.store.save(data_dir, &self.shelves, replaced.is_some(), |shelves| {
            let (history, history_unknown) = self.history_to_save(&file);
            self.guard.save(&file, &Prefs { history, history_unknown, shelves: shelves.to_vec(), ..self.clone() }, replaced)
        })
    }

    pub fn save_now(&self, data_dir: &Path) -> std::io::Result<()> {
        self.commit(data_dir, None).map(drop)
    }

    /// [`save_now`](Self::save_now) after the player changed `shelves`, and goes on with what was saved: the next edit has to know
    /// the names of now. An error leaves the shelves as they are here.
    pub fn save_shelves(&mut self, data_dir: &Path) -> std::io::Result<()> {
        (self.store, self.shelves) = self.commit(data_dir, None)?;
        Ok(())
    }

    /// [`save_now`](Self::save_now) with other devices' values in place of `replaced` (`library_sync`): a shelf that is not here
    /// any more was not removed by this player.
    pub fn save_synced(&mut self, data_dir: &Path, replaced: Vec<Replaced>) -> std::io::Result<()> {
        (self.store, self.shelves) = self.commit(data_dir, Some(replaced))?;
        Ok(())
    }

    /// Takes in the shelves with exclusions other devices have, without a save.
    pub fn take_lenses(&mut self, other: &Lenses) {
        self.shelves = self.store.take(other, std::mem::take(&mut self.shelves));
    }

    pub fn save(&self, data_dir: &Path) -> bool {
        match self.save_now(data_dir) {
            Ok(()) => true,
            Err(e) => {
                eprintln!("curator: can't save {FILE}: {e}");
                false
            }
        }
    }

    /// `change` on the switches or the smart shelves, then a save: every edit the player makes to them. A failed one takes the
    /// change back (the file has them as before), so it neither shows nor reaches the card with a later save, and nothing that
    /// follows a switch may act on it. What `change` returns holds only when this does.
    pub fn edit<T>(&mut self, data_dir: &Path, change: impl FnOnce(&mut Self) -> T) -> std::io::Result<T> {
        let before = self.clone();
        let out = change(self);
        self.curator_stays();
        // Known from here on when this is the switch itself; else what the file says, if it can be read by now.
        self.history_unknown &= self.history == before.history;
        (self.history, self.history_unknown) = self.history_to_save(&data_dir.join(FILE));
        match self.commit(data_dir, None) {
            Ok(saved) => {
                (self.store, self.shelves) = saved;
                Ok(out)
            }
            Err(e) => {
                *self = before;
                Err(e)
            }
        }
    }

    /// Adds a shelf (pinned) with a name not taken yet ("Racing", "Racing 2"); returns its index.
    pub fn add_shelf(&mut self, name: &str, lens: Lens) -> usize {
        let name = self.unique_shelf_name(name, None);
        self.shelves.push(SmartShelf { name, lens, pinned: true, order: Order::Name, tags: Vec::new() });
        self.curator_stays();
        self.shelves.len() - 1
    }

    /// Whether a shelf other than `except` has this name (case ignored): every shelf's name is its own, so a browser
    /// that names a shelf by its place and name never meets another one.
    pub fn shelf_name_taken(&self, name: &str, except: Option<usize>) -> bool {
        let key = name_key(name);
        self.shelves.iter().enumerate().any(|(i, s)| Some(i) != except && name_key(&s.name) == key)
    }

    /// `name` tidied (spaces, [`SHELF_NAME_MAX`], "Shelf" for nothing) and made a name no other shelf than `except`
    /// has: "Racing 2" beside "Racing". For a new shelf and for every rename on the Pocket.
    pub fn unique_shelf_name(&self, name: &str, except: Option<usize>) -> String {
        free_name(name, |name| self.shelf_name_taken(name, except))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::curator::features::Facet;
    use crate::testutil::TestDir;

    #[test]
    fn retired_suggestions_and_labels_keep_saved_smart_shelves() {
        let p: Prefs = serde_json::from_str(r#"{"up_next":true,"stickers":true,"echoes":false,"shelves":[{"name":"My shelf","lens":{},"pinned":true}]}"#).unwrap();
        assert!(!p.echoes);
        assert_eq!(p.shelves.len(), 1);
        assert_eq!(p.shelves[0].name, "My shelf");
        let saved = serde_json::to_value(&p).unwrap();
        assert!(saved.get("up_next").is_none() && saved.get("stickers").is_none());
        assert_eq!(serde_json::from_value::<Prefs>(saved).unwrap().shelves, p.shelves);
    }

    #[test]
    fn defaults_survive_a_restart_and_shelves_get_free_names() {
        let d = TestDir::new("curator-prefs");
        let p = Prefs::load(&d);
        assert_eq!(p, Prefs::default());
        assert!(p.lens_alone() && !p.echoes && !p.merge_versions && !p.not_on_device && !p.pixel_path && p.history, "a new Pocket: the Lens by itself, the depth is Enthusiast's");
        let mut p = p;
        let mut lens = Lens::default();
        lens.toggle(Facet::System, "gba");
        assert_eq!(p.add_shelf("GBA", lens.clone()), 0);
        assert_eq!(p.add_shelf("gba", lens.clone()), 1);
        assert_eq!(p.shelves[1].name, "gba 2");
        p.echoes = false;
        assert!(p.save(&d));
        let again = Prefs::load(&d);
        assert_eq!(again, p);
        assert!(again.shelves[0].pinned, "a new shelf is on Home");
        // A shelf's order is kept with it; by name it isn't written at all, so older files and readers see nothing new.
        let mut p = again;
        p.shelves[1].order = Order::LastPlayed;
        assert!(p.save(&d));
        let text = std::fs::read_to_string(d.join(FILE)).unwrap();
        assert_eq!(text.matches("\"order\"").count(), 1, "{text}");
        assert!(text.contains("\"last_played\""), "{text}");
        let again = Prefs::load(&d);
        assert_eq!((again.shelves[0].order, again.shelves[1].order), (Order::Name, Order::LastPlayed));
        // A file from before a setting existed takes that setting's default.
        std::fs::write(d.join(FILE), r#"{"echoes": false}"#).unwrap();
        let p = Prefs::load(&d);
        assert!(!p.echoes && p.lens && p.merge_versions && p.history, "Play history is on for a file from before it");
        assert!(!p.lens_alone(), "and it keeps its Curator row");
    }

    /// Every edit of the smart shelves, refused by the card: an error, the shelves in memory are as they were (also whether the Lens
    /// stands alone), and the next save that goes through (a switch) has nothing of it.
    #[test]
    fn a_refused_shelf_edit_is_taken_back_and_no_later_save_has_it() {
        type Change = fn(&mut Prefs);
        let changes: [(&str, Change); 5] = [
            ("added", |p| {
                p.add_shelf("Mine", Lens::default());
            }),
            ("pinned", |p| p.shelves[0].pinned = false),
            ("sorted", |p| p.shelves[0].order = Order::LastPlayed),
            ("renamed", |p| p.shelves[0].name = "Other".into()),
            ("deleted", |p| {
                p.shelves.remove(0);
            }),
        ];
        let mut kept = Vec::new();
        for shelves in [0, 2] {
            for (what, change) in changes.iter().filter(|(what, _)| shelves > 0 || *what == "added") {
                let d = TestDir::new("curator-prefs-refused-edit");
                let mut p = Prefs::load(&d);
                for name in ["Racing", "Puzzles"].iter().take(shelves) {
                    p.add_shelf(name, Lens::default());
                }
                assert!(p.save(&d));
                let before = p.clone();
                // What is noted about the list can't be read: no save may go on.
                let note = d.join(format!("{FILE}.partial"));
                std::fs::create_dir(&note).unwrap();
                assert!(p.edit(&d, change).is_err(), "{what}");
                if p != before {
                    kept.push(format!("{what}, {shelves} shelves: in memory"));
                }
                assert_eq!(Prefs::load(&d), before, "{what}: on the card");
                std::fs::remove_dir(&note).unwrap();
                p.history = !p.history;
                p.save_now(&d).unwrap();
                if Prefs::load(&d) != (Prefs { history: !before.history, ..before.clone() }) {
                    kept.push(format!("{what}, {shelves} shelves: saved later"));
                }
                // And the edit itself goes through now.
                p.edit(&d, change).unwrap();
                assert!(p.shelves != before.shelves && Prefs::load(&d) == p, "{what}: the second time");
            }
        }
        assert_eq!(kept, Vec::<String>::new());
    }

    /// The Lens, Echoes and Merge versions became Enthusiast's (Streichliste 0.4): a Pocket whose first start ran, and that
    /// saved no `curator.json`, had them on and keeps them; one that saved a file keeps what the file says.
    #[test]
    fn a_pocket_set_up_before_keeps_the_curator_it_had() {
        let fresh = TestDir::new("curator-prefs-fresh");
        let p = Prefs::load(&fresh);
        assert!(p.lens_alone() && !p.echoes && !p.merge_versions, "no settings.json: a new Pocket starts as Simple does");
        let old = TestDir::new("curator-prefs-old");
        std::fs::write(old.join("settings.json"), r#"{"onboarded":true}"#).unwrap();
        let p = Prefs::load(&old);
        assert!(p.lens && !p.lens_alone() && p.echoes && p.merge_versions && p.just_play, "set up before, nothing saved: the Curator it always had");
        // A settings.json that can't be read belongs to a Pocket in use as well (`Settings::load`).
        std::fs::write(old.join("settings.json"), "{").unwrap();
        assert!(Prefs::load(&old).echoes);
        // A folder with that name, and never a copy saved: its first start didn't end.
        std::fs::remove_file(old.join("settings.json")).unwrap();
        std::fs::create_dir(old.join("settings.json")).unwrap();
        assert_eq!(Prefs::load(&old), Prefs::default());
        std::fs::remove_dir(old.join("settings.json")).unwrap();
        std::fs::write(old.join("settings.json"), r#"{"onboarded":true}"#).unwrap();
        // A saved file says what it says, switched off or on.
        std::fs::write(old.join(FILE), r#"{"lens":false,"echoes":true}"#).unwrap();
        let p = Prefs::load(&old);
        assert!(!p.lens && !p.lens_alone() && p.echoes && p.merge_versions, "{p:?}");
    }

    /// The start after the first one shows what the first one showed, whatever the welcome saved on the way.
    #[test]
    fn a_new_pocket_keeps_its_start_settings_on_the_next_start() {
        let d = TestDir::new("curator-prefs-second-start");
        let first = Prefs::load(&d);
        // The welcome saved a language and was cut off: still a new Pocket.
        std::fs::write(d.join("settings.json"), r#"{"onboarded":false,"language":"de"}"#).unwrap();
        assert_eq!(Prefs::load(&d), first, "cut off in the welcome");
        // Finished: its own file, then settings.json.
        assert!(first.keep_first(&d));
        std::fs::write(d.join("settings.json"), r#"{"onboarded":true}"#).unwrap();
        assert_eq!(Prefs::load(&d), first, "the second start");
        // A file that is there is never written over: the Lens switched off stays off.
        std::fs::write(d.join(FILE), r#"{"lens":false}"#).unwrap();
        assert!(first.keep_first(&d));
        assert!(!Prefs::load(&d).lens);
    }

    /// The first start's end counts only what the next start can read: a card that refuses the file, a folder or a dead
    /// link of its name are no settings, and nothing of that is taken for a Pocket set up before.
    #[test]
    fn the_first_start_settings_count_as_kept_only_when_the_next_start_can_read_them() {
        let first = Prefs::default();
        let onboard = |d: &std::path::Path| std::fs::write(d.join("settings.json"), r#"{"onboarded":true}"#).unwrap();
        // The card refuses it (full), then takes it.
        let d = TestDir::new("curator-prefs-refused");
        crate::fsutil::card_refuses(&d.join(FILE), libc::ENOSPC);
        assert!(!first.keep_first(&d));
        assert!(!d.join(FILE).exists());
        crate::fsutil::card_works_again(&d.join(FILE));
        assert!(first.keep_first(&d));
        onboard(&d);
        assert_eq!(Prefs::load(&d), first, "read again from the card");
        // A folder of that name, with something in it: not ours to remove, and no settings.
        let d = TestDir::new("curator-prefs-folder");
        std::fs::create_dir(d.join(FILE)).unwrap();
        std::fs::write(d.join(FILE).join("note"), "mine").unwrap();
        assert!(!first.keep_first(&d));
        assert_eq!(std::fs::read_to_string(d.join(FILE).join("note")).unwrap(), "mine");
        std::fs::remove_dir_all(d.join(FILE)).unwrap();
        assert!(first.keep_first(&d));
        onboard(&d);
        assert_eq!(Prefs::load(&d), first);
        // A link that leads nowhere.
        #[cfg(unix)]
        {
            let d = TestDir::new("curator-prefs-link");
            std::os::unix::fs::symlink(d.join("gone.json"), d.join(FILE)).unwrap();
            assert!(!first.keep_first(&d));
            assert!(!d.join("gone.json").exists(), "nothing written through it");
        }
    }

    /// A folder with the file's name stops the first start, and pocket-ui is started again before it is gone: the new Pocket
    /// still gets the settings of one, Play history too. A Pocket in use, a copy beside the folder, or a file that can't be
    /// read leave the history off, because it may have been switched off.
    #[test]
    fn a_folder_that_stopped_the_first_start_switches_no_history_off() {
        for (case, settings, copy, off) in [
            ("nothing saved", None, None, false),
            ("cut off in the welcome", Some(r#"{"onboarded":false}"#), None, false),
            ("in use", Some(r#"{"onboarded":true}"#), None, true),
            ("in use, settings damaged", Some("{"), None, true),
            ("a copy", None, Some(r#"{"history":true}"#), true),
            ("a damaged copy", None, Some("{"), true),
        ] {
            let d = TestDir::new("curator-prefs-stopped");
            let [file, bak] = files(&d);
            std::fs::create_dir(&file).unwrap();
            std::fs::write(file.join("note"), "mine").unwrap();
            for (path, text) in [(d.join("settings.json"), settings), (bak, copy)] {
                if let Some(text) = text {
                    std::fs::write(path, text).unwrap();
                }
            }
            let p = Prefs::load(&d);
            assert_eq!((p.history, p.history_unknown), (!off, off), "{case}");
            assert!(!p.keep_first(&d), "{case}: the folder is in the way");
            std::fs::remove_dir_all(&file).unwrap();
            assert!(p.keep_first(&d), "{case}");
            let next = Prefs::load(&d);
            assert_eq!((next.history, next.history_unknown), (!off, off), "{case}: the next start");
        }
        let d = TestDir::new("curator-prefs-stopped-file");
        std::fs::write(d.join(FILE), r#"{"history":false}"#).unwrap();
        let _fault = crate::list_guard::faults::no_reads(&[d.join(FILE)]);
        assert!(!Prefs::load(&d).history, "a file the card doesn't give is one");
    }

    /// A file of the first start's settings that can't be parsed is no choice of the player's: its good copy is, and
    /// without one the start settings go in, with the damaged file kept beside them.
    #[test]
    fn a_damaged_file_at_the_first_starts_end_is_put_aside() {
        let first = Prefs::default();
        let d = TestDir::new("curator-prefs-damaged");
        std::fs::write(d.join(FILE), "{\"lens\":").unwrap();
        std::fs::write(d.join(format!("{FILE}.bak")), r#"{"lens":false}"#).unwrap();
        assert!(first.keep_first(&d));
        assert!(!Prefs::load(&d).lens, "the copy's choice stays");
        std::fs::remove_file(d.join(format!("{FILE}.bak"))).unwrap();
        assert!(first.keep_first(&d));
        assert_eq!(std::fs::read_to_string(d.join(format!("{FILE}.damaged"))).unwrap(), "{\"lens\":");
        std::fs::write(d.join("settings.json"), r#"{"onboarded":true}"#).unwrap();
        assert_eq!(Prefs::load(&d), first);
    }

    /// A shelf keeps its place in what holds it by number: deleted before it, renamed, both, or gone itself. Never another.
    #[test]
    fn a_shelf_is_found_again_wherever_the_list_put_it() {
        let shelf = |name: &str, system: &str| {
            let mut lens = Lens::default();
            lens.toggle(super::super::features::Facet::System, system);
            SmartShelf { name: name.into(), lens, pinned: true, order: Order::Name, tags: Vec::new() }
        };
        let (a, b, c) = (shelf("A", "gb"), shelf("B", "gba"), shelf("C", "gb"));
        let before = [a.clone(), b.clone(), c.clone()];
        assert_eq!(shelves_moved(&before, &before), [Some(0), Some(1), Some(2)]);
        assert_eq!(shelves_moved(&before, &[b.clone(), c.clone()]), [None, Some(0), Some(1)]);
        assert_eq!(shelves_moved(&before, &[a.clone(), c.clone()]), [Some(0), None, Some(1)]);
        let renamed = SmartShelf { name: "New".into(), ..b.clone() };
        assert_eq!(shelves_moved(&before, &[renamed.clone(), c.clone()]), [None, Some(0), Some(1)], "renamed, and one before it gone");
        // Two shelves with the same filters and one new name: no guess.
        let same = SmartShelf { name: "New".into(), ..a.clone() };
        assert_eq!(shelves_moved(&before, &[b, same]), [None, Some(0), None]);
        assert_eq!(shelves_moved(&before, &[]), [None, None, None]);
    }

    /// The Lens stands by itself until there is a smart shelf, saved here or come from another Pocket; off is off.
    #[test]
    fn the_lens_is_alone_until_there_is_a_smart_shelf() {
        let mut p = Prefs::default();
        assert!(p.lens_alone());
        p.add_shelf("GBA", Lens::default());
        assert!(!p.lens_alone());
        p.shelves.clear();
        assert!(p.lens && !p.lens_alone(), "the last shelf deleted: the Curator row stays");
        let mut p = Prefs::default();
        p.lens = false;
        assert!(!p.lens_alone());
        let d = TestDir::new("curator-prefs-lens-row");
        assert!(p.save(&d));
        assert!(!Prefs::load(&d).lens, "switched off stays off");
        std::fs::write(d.join(FILE), r#"{"lens_row":true,"shelves":[{"name":"RPGs","lens":{}}]}"#).unwrap();
        let mut synced = Prefs::load(&d);
        synced.shelves.clear();
        assert!(synced.lens && !synced.lens_alone(), "a shelf that came by sync, then deleted");
        // Only a Pocket that has it writes the key.
        p.lens_row = false;
        assert!(p.save(&d));
        assert!(!std::fs::read_to_string(d.join(FILE)).unwrap().contains("lens_row"));
    }

    /// Just Play and the Lens were one switch. A saved file from before keeps what the player saw: no Lens, no Just Play.
    #[test]
    fn just_play_keeps_the_lens_choice_of_an_older_file_and_then_has_its_own() {
        let d = TestDir::new("curator-prefs-just-play");
        assert!(Prefs::load(&d).just_play, "no file: on");
        std::fs::write(d.join(FILE), r#"{"lens": true}"#).unwrap();
        assert!(Prefs::load(&d).just_play, "Lens on: Just Play was there");
        std::fs::write(d.join(FILE), r#"{"lens": false}"#).unwrap();
        let mut p = Prefs::load(&d);
        assert!(!p.lens && !p.just_play, "Lens off: Just Play was not on Home, it stays off");
        // Switched on again, it is written and kept whatever the Lens says.
        p.just_play = true;
        assert!(p.save(&d));
        let again = Prefs::load(&d);
        assert!(!again.lens && again.just_play, "its own key wins");
        // And a file from before the Lens existed has neither key.
        std::fs::write(d.join(FILE), r#"{"echoes": false}"#).unwrap();
        assert!(Prefs::load(&d).just_play);
    }


    /// Play history leaves the device or takes something in only when that is known to be wanted.
    #[test]
    fn play_history_is_shared_unless_it_is_off_or_unreadable() {
        let d = TestDir::new("curator-shares-history");
        std::fs::create_dir_all(&d).unwrap();
        assert!(shares_history(&d), "no file: the default");
        for (json, shared) in [("{}", true), (r#"{"history":true}"#, true), (r#"{"history":false}"#, false), (r#"{"history":"no"}"#, false), ("{", false), ("", false)] {
            std::fs::write(d.join(FILE), json).unwrap();
            assert_eq!(shares_history(&d), shared, "{json:?}");
        }
        std::fs::remove_file(d.join(FILE)).unwrap();
        std::fs::write(d.join(format!("{FILE}.bak")), r#"{"history":true}"#).unwrap();
        assert!(!shares_history(&d), "only the last good copy is left: the file may have said no since");
        std::fs::remove_file(d.join(format!("{FILE}.bak"))).unwrap();
        std::fs::create_dir(d.join(FILE)).unwrap();
        assert!(!shares_history(&d), "something that can't be read");
    }

    /// Play history is private when its switch can't be read, also when the file is a link that leads nowhere.
    #[test]
    fn a_switch_that_cannot_be_read_counts_as_off() {
        let d = TestDir::new("curator-prefs-link");
        assert!(shares_history(&d), "no file: on");
        std::os::unix::fs::symlink(d.join("gone.json"), d.join(FILE)).unwrap();
        assert!(!shares_history(&d));
        std::fs::write(d.join("gone.json"), r#"{"history":true}"#).unwrap();
        assert!(shares_history(&d));
    }

    /// Set in the processes [`start`] makes: what the card doesn't give, and what the player does.
    const CHILD: &str = "POCKET_CURATOR_HISTORY_TEST";

    fn files(d: &Path) -> [std::path::PathBuf; 2] {
        [d.join(FILE), d.join(format!("{FILE}.bak"))]
    }

    /// One start of the app: it reads curator.json, records what is played, and the player maybe changes something on the way.
    fn one_start(what: &str) {
        use crate::play_log;
        let d = std::path::PathBuf::from(std::env::var("POCKET_CURATOR_HISTORY_DIR").unwrap());
        let has = |w: &str| what.split(' ').any(|x| x == w);
        let unread = if has("both-unread") { files(&d).to_vec() } else if has("file-unread") { files(&d)[..1].to_vec() } else { Vec::new() };
        let mut fault = Some(crate::list_guard::faults::no_reads(&unread));
        let mut p = Prefs::load(&d);
        play_log::configure(&d, p.history);
        // As `history_tick` does it.
        let tick = |p: &Prefs| {
            play_log::set_enabled(p.history);
            if p.history {
                play_log::open();
                play_log::view_within(std::time::Duration::from_secs(20)).expect("the log was read");
                if play_log::wants_seed() {
                    let before = play_log::SeedGame { path: "/roms/gb/Old.gb".into(), name: "Old".into(), system: "gb".into(), secs: 900, sessions: 2, last_played: Some(1_700_000_000) };
                    play_log::seed(play_log::Seed { games: vec![before], now: crate::recents::now_secs() });
                }
            }
        };
        tick(&p);
        if has("answers-again") {
            fault = None;
        }
        if has("shelf") {
            p.edit(&d, |p| p.add_shelf("Racing", Lens::default())).unwrap();
        }
        if has("full") {
            // Whatever is written of the two files, the card has no room for it.
            let refused = if has("copy-fits") { d.join(FILE) } else { d.clone() };
            crate::fsutil::card_refuses(&refused, libc::ENOSPC);
            let before = p.clone();
            assert!(p.edit(&d, |p| p.add_shelf("Racing", Lens::default())).is_err());
            assert_eq!(p, before);
            crate::fsutil::card_works_again(&refused);
        }
        if has("switch-on") {
            p.edit(&d, |p| p.history = true).unwrap();
        }
        tick(&p);
        let game = Path::new("/roms/snes/Zelda.sfc");
        play_log::started("snes", "Zelda", game, "pocket-core", "snes9x", false);
        play_log::ended("snes", "Zelda", game, 600);
        play_log::settle();
        drop(fault);
    }

    /// Starts the app once, in a process of its own (there is one recorder in each), and says whether the play log took anything.
    fn start(d: &Path, what: &str) -> bool {
        let before = crate::play_log::raw(d);
        let out = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "curator::prefs::tests::a_new_pocket_and_an_older_file_record", "--nocapture"])
            .env(CHILD, what)
            .env("POCKET_CURATOR_HISTORY_DIR", d)
            .env_remove(crate::play_log::NO_HISTORY)
            .output()
            .unwrap();
        assert!(out.status.success(), "{what}: {}", String::from_utf8_lossy(&out.stderr));
        crate::play_log::raw(d) != before
    }

    /// A Pocket with one shelf, a play log, and then Play history switched `on` or off; the last good copy still says it is on.
    fn in_use(name: &str, on: bool) -> TestDir {
        let d = TestDir::new(&format!("curator-history-{name}"));
        assert!(start(&d, "start"), "a new Pocket records");
        let mut p = Prefs::load(&d);
        p.edit(&d, |p| p.add_shelf("Puzzles", Lens::default())).unwrap();
        assert!(p.history);
        let copy = std::fs::read(&files(&d)[0]).unwrap();
        p.edit(&d, |p| p.history = on).unwrap();
        std::fs::write(&files(&d)[1], copy).unwrap();
        d
    }

    /// Play history switched off stays off through every start that can't read that: nothing played goes into the log, no total
    /// from before is taken over, a shelf saved on the way doesn't turn it on, and neither does the start after that.
    #[test]
    fn a_switched_off_history_records_nothing_after_an_unread_start() {
        for unread in ["both-unread", "file-unread"] {
            let d = in_use("unread", false);
            assert!(!start(&d, unread), "{unread}");
            assert!(!start(&d, "start"), "{unread}: it was only looked at");
            assert!(!start(&d, &format!("{unread} shelf")), "{unread}, a shelf saved");
            let p = Prefs::load(&d);
            assert!(p.shelves.iter().any(|s| s.name == "Racing") && !p.history && p.history_unknown, "{unread}: {p:?}");
            assert!(!shares_history(&d), "{unread}: other devices get none either");
            for again in ["start", "shelf", unread] {
                assert!(!start(&d, again), "{unread}, then {again}");
            }
            assert!(start(&d, "switch-on"), "{unread}: the player switches it on");
            let p = Prefs::load(&d);
            assert!(p.history && !p.history_unknown && shares_history(&d), "{unread}");
            assert!(start(&d, "start"), "{unread}: and it stays on");
        }
        // Damaged for good, beside a copy from before the switch.
        let d = in_use("damaged", false);
        std::fs::write(&files(&d)[0], "{\"shelves\":[").unwrap();
        for what in ["start", "shelf", "start"] {
            assert!(!start(&d, what), "damaged: {what}");
        }
    }

    /// The card answers again before the first save: the player's own switch is kept, on as well as off.
    #[test]
    fn a_save_once_the_card_answers_takes_the_players_own_switch() {
        for on in [true, false] {
            for unread in ["both-unread", "file-unread"] {
                let d = in_use("answers", on);
                assert_eq!(start(&d, &format!("{unread} answers-again shelf")), on, "{unread}, on: {on}");
                let p = Prefs::load(&d);
                assert_eq!((p.history, p.history_unknown), (on, false), "{unread}, on: {on}");
                assert_eq!(start(&d, "start"), on, "{unread}, on: {on}: the next start");
            }
        }
    }

    /// A first start and a file from before the switch record as ever.
    #[test]
    fn a_new_pocket_and_an_older_file_record() {
        if let Ok(what) = std::env::var(CHILD) {
            return one_start(&what);
        }
        let d = TestDir::new("curator-history-new");
        assert!(start(&d, "start"));
        assert!(!files(&d)[0].exists(), "nothing was saved for it");
        let d = TestDir::new("curator-history-older");
        std::fs::write(&files(&d)[0], r#"{"echoes":false}"#).unwrap();
        assert!(start(&d, "start shelf"));
        assert!(!std::fs::read_to_string(&files(&d)[0]).unwrap().contains("history_unknown"), "only written when it is so");
    }

    /// Neither copy can be read, and the shelf saved then doesn't fit on the card: both are where they were, with what was in
    /// them, so the next start doesn't take this for a new Pocket that records.
    #[test]
    fn a_refused_shelf_after_an_unread_start_leaves_the_history_off() {
        for full in ["full", "full copy-fits"] {
            for damaged in [false, true] {
                for copy_only in [false, true] {
                    let what = format!("{full}, damaged: {damaged}, only the copy: {copy_only}");
                    let d = in_use("refused", false);
                    if damaged {
                        std::fs::write(&files(&d)[0], "{\"shelves\":[").unwrap();
                        std::fs::write(&files(&d)[1], "{").unwrap();
                    }
                    if copy_only {
                        std::fs::remove_file(&files(&d)[0]).unwrap();
                    }
                    let was = files(&d).map(|f| std::fs::read(f).ok());
                    assert!(!start(&d, &format!("{} {full}", if damaged { "" } else { "both-unread" })), "{what}");
                    assert_eq!(files(&d).map(|f| std::fs::read(f).ok()), was, "{what}: as they were");
                    assert!(!start(&d, "start"), "{what}: the next start");
                    assert!(!start(&d, "shelf"), "{what}: a shelf that fits");
                    assert!(!start(&d, "start"), "{what}: and the start after it");
                    assert!(Prefs::load(&d).shelves.iter().any(|s| s.name == "Racing"), "{what}");
                }
            }
        }
    }

    /// The same at the end of the first start: a damaged file makes room only for one that is on the card.
    #[test]
    fn a_refused_first_file_leaves_the_damaged_one() {
        let d = TestDir::new("curator-prefs-first-refused");
        std::fs::write(d.join(FILE), "{\"history\":fal").unwrap();
        let p = Prefs::load(&d);
        crate::fsutil::card_refuses(&d, libc::ENOSPC);
        assert!(!p.keep_first(&d));
        crate::fsutil::card_works_again(&d);
        assert_eq!(std::fs::read_to_string(d.join(FILE)).unwrap(), "{\"history\":fal");
        assert!(!Prefs::load(&d).history);
        assert!(p.keep_first(&d) && !Prefs::load(&d).history);
    }

    use crate::curator::store;

    fn not(system: &str) -> Lens {
        serde_json::from_value(serde_json::json!({"picks": {"system": [system]}, "exclude": {"family": ["sports"]}})).unwrap()
    }

    fn text(d: &Path, file: &str) -> String {
        std::fs::read_to_string(d.join(file)).unwrap_or_default()
    }

    fn names(p: &Prefs) -> Vec<&str> {
        p.shelves.iter().map(|s| s.name.as_str()).collect()
    }

    /// A shelf that gets its first exclusion keeps its place, name and pin through restarts, and `curator.json`, which older
    /// versions read, never has it, also once it has no exclusion any more. Every other shelf is there as before.
    #[test]
    fn a_shelf_with_an_exclusion_leaves_the_file_older_versions_read() {
        let d = TestDir::new("curator-not");
        let mut p = Prefs::load(&d);
        for name in ["Racing", "GBA", "Puzzles"] {
            p.edit(&d, |p| p.add_shelf(name, Lens::default())).unwrap();
        }
        p.edit(&d, |p| (p.shelves[1].lens, p.shelves[1].pinned) = (not("gba"), false)).unwrap();
        for lens in [not("gba"), not("snes"), Lens::default()] {
            p.edit(&d, |p| p.shelves[1].lens = lens.clone()).unwrap();
            let again = Prefs::load(&d);
            assert_eq!(again, p);
            assert_eq!(names(&p), ["Racing", "GBA", "Puzzles"]);
            assert_eq!((&p.shelves[1].lens, p.shelves[1].pinned), (&lens, false));
            for file in [FILE, "curator.json.bak"] {
                let old = text(&d, file);
                assert!(!old.contains("exclude") && !old.contains("GBA") && old.contains("Racing") && old.contains("Puzzles"), "{file}: {old}");
            }
        }
        // Deleted: it stays away, and its neighbours stay.
        p.edit(&d, |p| p.shelves.remove(1)).unwrap();
        assert_eq!(names(&Prefs::load(&d)), ["Racing", "Puzzles"]);
        // Without such a shelf there was never a second file.
        let d = TestDir::new("curator-no-not");
        Prefs::load(&d).edit(&d, |p| p.add_shelf("Racing", Lens::default())).unwrap();
        assert!(!d.join(store::FILE).exists());
    }

    /// The card refuses one of the two files at any point: the list in memory and on the card is the one before, and the next save
    /// goes through. Also when even putting the first file back is refused at first.
    #[test]
    fn a_save_cut_off_between_the_two_files_changes_nothing() {
        let (curator, shelves) = (FILE, store::FILE);
        for refused in ["first", "second", "put back"] {
            let d = TestDir::new("curator-two-files");
            let mut p = Prefs::load(&d);
            p.edit(&d, |p| p.add_shelf("Racing", Lens::default())).unwrap();
            p.edit(&d, |p| p.add_shelf("GBA", not("gba"))).unwrap();
            let (before, files) = (p.clone(), [curator, shelves].map(|f| text(&d, f)));
            // What is noted about curator.json can't be read, so that one is refused.
            let note = d.join(format!("{FILE}.partial"));
            let file = d.join(shelves);
            match refused {
                "first" => crate::fsutil::card_full_after(Some((&file, 0))),
                "second" => std::fs::create_dir(&note).unwrap(),
                _ => {
                    std::fs::create_dir(&note).unwrap();
                    crate::fsutil::card_full_after(Some((&file, 1)));
                }
            }
            let edit = |p: &mut Prefs| p.shelves[0].lens = not("snes");
            assert!(p.edit(&d, edit).is_err(), "{refused}");
            assert_eq!(p, before, "{refused}: in memory");
            assert_eq!(store::settled(&d).is_none(), refused == "put back", "{refused}: no sync reads what was never saved");
            if refused == "put back" {
                assert!(p.edit(&d, edit).is_err(), "nothing is saved over it either");
            }
            crate::fsutil::card_full_after(None);
            if refused != "first" {
                std::fs::remove_dir(&note).unwrap();
            }
            if refused != "put back" {
                assert_eq!([curator, shelves].map(|f| text(&d, f)), files, "{refused}: on the card");
            }
            // A switch, saved next, has nothing of the refused edit.
            p.edit(&d, |p| p.echoes = !p.echoes).unwrap();
            assert_eq!(Prefs::load(&d).shelves, before.shelves, "{refused}: saved later");
            p.edit(&d, edit).unwrap();
            assert!(store::settled(&d).is_some());
            assert_eq!(Prefs::load(&d), p, "{refused}: the second time");
        }
    }

    /// Neither the file nor its copy can be read: they are kept beside before anything is written, and the other shelves are there.
    /// One the card gives no answer about is not written over.
    #[test]
    fn an_unreadable_shelf_file_is_kept_aside() {
        let d = TestDir::new("curator-not-damaged");
        let mut p = Prefs::load(&d);
        p.edit(&d, |p| p.add_shelf("Racing", Lens::default())).unwrap();
        for file in ["smart-shelves.json", "smart-shelves.json.bak"] {
            std::fs::write(d.join(file), "{cut").unwrap();
        }
        let mut p = Prefs::load(&d);
        assert_eq!(names(&p), ["Racing"]);
        p.edit(&d, |p| p.add_shelf("GBA", not("gba"))).unwrap();
        assert_eq!(text(&d, "smart-shelves.json.damaged"), "{cut");
        let whole = text(&d, store::FILE);
        let no_answer = crate::fsutil::no_answer::reads(&[d.join(store::FILE)]);
        let mut blind = Prefs::load(&d);
        assert!(blind.edit(&d, |p| p.add_shelf("SNES", not("snes"))).is_err());
        blind.edit(&d, |p| p.echoes = !p.echoes).unwrap();
        drop(no_answer);
        assert_eq!(text(&d, store::FILE), whole);
        assert_eq!(names(&Prefs::load(&d)), ["Racing", "GBA"]);
    }

    /// A shelf only a newer pocket-ui can show is not listed and not lost, and what it knows beyond this version of one that is
    /// shown stays through an edit.
    #[test]
    fn what_a_newer_version_knows_of_a_shelf_stays() {
        let d = TestDir::new("curator-not-newer");
        std::fs::write(
            d.join(store::FILE),
            r#"{"version":1,"shelves":[
                {"tag":"aa","body":{"name":"Now","picks":{},"exclude":{"family":["sports"]},"pinned":true,"glow":7}},
                {"tag":"bb","body":{"name":"Later","needs":2,"rule":{"any":[1]}}}]}"#,
        )
        .unwrap();
        let mut p = Prefs::load(&d);
        assert_eq!((names(&p), p.store.newer()), (vec!["Now"], 1));
        p.edit(&d, |p| p.shelves[0].pinned = false).unwrap();
        let saved = text(&d, store::FILE);
        assert!(["\"glow\": 7", "\"needs\": 2", "\"any\""].iter().all(|s| saved.contains(s)), "{saved}");
        assert!(!Prefs::load(&d).shelves[0].pinned);
    }

    /// Names that only differ in case are the same in every script, and a number fits into the longest name, so another device
    /// never cuts it off.
    #[test]
    fn a_numbered_name_is_never_longer_than_a_name_may_be() {
        let mut p = Prefs::default();
        p.add_shelf("Ära", Lens::default());
        p.add_shelf("ära", Lens::default());
        p.add_shelf("ドラゴン", not("gba"));
        p.add_shelf("ドラゴン", Lens::default());
        let long = "É".repeat(SHELF_NAME_MAX);
        for _ in 0..12 {
            p.add_shelf(&long, Lens::default());
        }
        let names = names(&p);
        assert_eq!(names[..4], ["Ära", "ära 2", "ドラゴン", "ドラゴン 2"]);
        let keys: std::collections::BTreeSet<String> = names.iter().map(|n| name_key(n)).collect();
        assert_eq!(keys.len(), names.len());
        assert!(names.iter().all(|n| n.chars().count() <= SHELF_NAME_MAX) && names[15].ends_with(" 12"), "{names:?}");
        // One the Lens named still reads as the Lens's when it was cut for its number.
        let lens: Lens = serde_json::from_value(serde_json::json!({"picks": {"system": ["gba", "snes", "megadrive", "x"], "family": ["racing"]}})).unwrap();
        let suggested = "GBA or SNES or Mega Drive or Another · Racing";
        let mut p = Prefs::default();
        p.add_shelf(suggested, lens.clone());
        p.add_shelf(suggested, lens.clone());
        assert_eq!(super::super::lens::shelf_shown_name(&p.shelves[1].name, &lens, Some(suggested)), format!("{suggested} 2"));
        assert!(p.shelves[1].name.ends_with(" 2") && p.shelves[1].name.chars().count() <= SHELF_NAME_MAX);
    }
}
