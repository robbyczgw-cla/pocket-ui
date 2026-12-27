//! Settings → Curator and the smart shelves, in `curator.json` in the data directory.

use std::path::Path;

use serde::{Deserialize, Serialize};

use super::lens::Lens;
use super::sort::Order;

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
    /// pocket-ui's start can move it there once (`over_game::adopt_curator`), never written again.
    #[serde(default, skip_serializing)]
    pub pixel_live: bool,
    #[serde(default)]
    pub shelves: Vec<SmartShelf>,
    /// Play history (`play_log`, Curator → History, the Year in review): on by default. Off records nothing new.
    #[serde(default = "yes")]
    pub history: bool,
}

impl Default for Prefs {
    /// A new Pocket: the Lens is one quiet row beside Just Play; the Curator row, Echoes and Merge versions are Enthusiast's.
    /// A Pocket that was set up before (`Prefs::load`) keeps them on without a file.
    fn default() -> Prefs {
        Prefs { lens: true, lens_row: true, just_play: true, echoes: false, merge_versions: false, not_on_device: false, pixel_path: false, pixel_live: false, shelves: Vec::new(), history: true }
    }
}

/// Whether the play history of `data_dir` may be carried to another device or added to: on by default, and off when the
/// player switched it off or a `curator.json` that is there can't be read (its backup may be from before the switch).
pub fn shares_history(data_dir: &Path) -> bool {
    let path = data_dir.join(FILE);
    // The entry itself: a link that leads nowhere is there and can't be read.
    match std::fs::symlink_metadata(&path) {
        Ok(_) => std::fs::read(&path).is_ok_and(|bytes| history_in(&bytes)),
        Err(e) => e.kind() == std::io::ErrorKind::NotFound,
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
    path.exists()
        && !crate::fsutil::never_saved(&path)
        && crate::fsutil::read_json_or_backup::<serde_json::Value>(&path)
            .and_then(|v| v.get("onboarded").and_then(serde_json::Value::as_bool))
            .unwrap_or(true)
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

impl Prefs {
    pub fn load(data_dir: &Path) -> Prefs {
        let mut p: Prefs = crate::fsutil::read_json_or_backup(&data_dir.join(FILE)).unwrap_or_else(|| Prefs::when_nothing_is_saved(data_dir));
        // Just Play went with the Lens switch until it got its own: a player who had the Lens off had no Just Play, and
        // keeps none until they switch it on (a file that has the key says what it says).
        if !p.lens && p.saved_without_just_play(data_dir) {
            p.just_play = false;
        }
        p.curator_stays();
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
        // Damaged, with no good copy: put aside, so the name is free and what was in it isn't lost.
        match std::fs::rename(&path, data_dir.join(format!("{FILE}.damaged"))) {
            Ok(()) => self.save(data_dir),
            Err(e) => refused(e.to_string()),
        }
    }

    /// Whether there is a `curator.json` that has no `just_play` key (it was saved by a version without the switch).
    fn saved_without_just_play(&self, data_dir: &Path) -> bool {
        std::fs::read_to_string(data_dir.join(FILE))
            .ok()
            .and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok())
            .is_some_and(|v| v.is_object() && v.get("just_play").is_none())
    }

    pub fn save(&self, data_dir: &Path) -> bool {
        match crate::fsutil::write_json(&data_dir.join(FILE), self) {
            Ok(()) => true,
            Err(e) => {
                eprintln!("curator: can't save {FILE}: {e}");
                false
            }
        }
    }

    /// Adds a shelf (pinned) with a name not taken yet ("Racing", "Racing 2"); returns its index.
    pub fn add_shelf(&mut self, name: &str, lens: Lens) -> usize {
        let name = self.unique_shelf_name(name, None);
        self.shelves.push(SmartShelf { name, lens, pinned: true, order: Order::Name });
        self.curator_stays();
        self.shelves.len() - 1
    }

    /// Whether a shelf other than `except` has this name (case ignored): every shelf's name is its own, so a browser
    /// that names a shelf by its place and name never meets another one.
    pub fn shelf_name_taken(&self, name: &str, except: Option<usize>) -> bool {
        self.shelves.iter().enumerate().any(|(i, s)| Some(i) != except && s.name.eq_ignore_ascii_case(name))
    }

    /// `name` tidied (spaces, [`SHELF_NAME_MAX`], "Shelf" for nothing) and made a name no other shelf than `except`
    /// has: "Racing 2" beside "Racing". For a new shelf and for every rename on the Pocket.
    pub fn unique_shelf_name(&self, name: &str, except: Option<usize>) -> String {
        let base: String = name.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(SHELF_NAME_MAX).collect();
        let base = if base.is_empty() { "Shelf".to_string() } else { base };
        let mut name = base.clone();
        let mut n = 2;
        while self.shelf_name_taken(&name, except) {
            name = format!("{base} {n}");
            n += 1;
        }
        name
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
            SmartShelf { name: name.into(), lens, pinned: true, order: Order::Name }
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
}
