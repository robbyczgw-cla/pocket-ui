//! Favourite games: Y on a game stars it. Stored as JSON in the data directory, sorted by name,
//! shown as a "Favourites" row on Home while there is at least one.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Favorite {
    pub system: String,
    pub name: String,
    pub path: PathBuf,
}

pub struct Favorites {
    file: PathBuf,
    pub list: Vec<Favorite>,
}

impl Favorites {
    pub fn load(data_dir: &Path) -> Self {
        let file = data_dir.join("favorites.json");
        let list = crate::fsutil::read_json_or_backup(&file).unwrap_or_default();
        Self { file, list }
    }

    pub fn contains(&self, path: &Path) -> bool {
        self.list.iter().any(|f| f.path == path)
    }

    /// Borrowed ROM paths for O(1) membership checks across a shelf rebuild.
    pub fn path_set(&self) -> std::collections::HashSet<&Path> {
        self.list.iter().map(|f| f.path.as_path()).collect()
    }

    /// Stars or unstars the game and saves; returns whether it is a favourite now.
    pub fn toggle(&mut self, system: &str, name: &str, path: &Path) -> bool {
        let now = match self.list.iter().position(|f| f.path == path) {
            Some(i) => {
                self.list.remove(i);
                false
            }
            None => {
                self.list.push(Favorite {
                    system: system.to_string(),
                    name: name.to_string(),
                    path: path.to_path_buf(),
                });
                self.list.sort_by_key(|f| f.name.to_lowercase());
                true
            }
        };
        self.save();
        now
    }

    /// Takes a game off the list (it was deleted) and saves; false when it was not on it.
    pub fn remove(&mut self, path: &Path) -> bool {
        let before = self.list.len();
        self.list.retain(|f| f.path != path);
        let removed = self.list.len() != before;
        if removed {
            self.save();
        }
        removed
    }

    fn save(&self) {
        let _ = crate::fsutil::write_json(&self.file, &self.list);
    }

    /// Stars (`on`) or unstars the game without saving, for `library_sync`'s batch; true when that changed the list.
    pub fn set(&mut self, system: &str, name: &str, path: &Path, on: bool) -> bool {
        if self.contains(path) == on {
            return false;
        }
        if on {
            self.list.push(Favorite { system: system.to_string(), name: name.to_string(), path: path.to_path_buf() });
            self.list.sort_by_key(|f| f.name.to_lowercase());
        } else {
            self.list.retain(|f| f.path != path);
        }
        true
    }

    /// Stars (`on`) or unstars the game and saves at once; true when that changed the list. When the card refuses the
    /// write the list is as it was before (the star on screen and the file agree) and the error is returned, so a
    /// browser hears that it was not saved.
    pub fn set_saved(&mut self, system: &str, name: &str, path: &Path, on: bool) -> std::io::Result<bool> {
        let before = self.list.clone();
        if !self.set(system, name, path, on) {
            return Ok(false);
        }
        match self.save_now() {
            Ok(()) => Ok(true),
            Err(e) => {
                self.list = before;
                Err(e)
            }
        }
    }

    /// Writes the list now (after a batch of [`set`](Self::set)).
    pub fn save_now(&self) -> std::io::Result<()> {
        crate::fsutil::write_json(&self.file, &self.list)
    }

    /// Rewrites matching ROM paths atomically (for example when an Android folder upgrades from document placeholders to
    /// direct paths), deduplicating any path that is already starred. Restores the list on write failure.
    pub fn remap_paths(&mut self, remap: &std::collections::HashMap<PathBuf, PathBuf>) -> std::io::Result<bool> {
        if remap.is_empty() {
            return Ok(false);
        }
        let before = self.list.clone();
        let mut changed = false;
        let mut seen = std::collections::HashSet::new();
        let mut next = Vec::with_capacity(self.list.len());
        for mut fav in self.list.drain(..) {
            if let Some(target) = remap.get(&fav.path) {
                if fav.path != *target {
                    fav.path = target.clone();
                    changed = true;
                }
            }
            if seen.insert(fav.path.clone()) {
                next.push(fav);
            } else {
                changed = true;
            }
        }
        if !changed {
            self.list = before;
            return Ok(false);
        }
        next.sort_by_key(|f| f.name.to_lowercase());
        self.list = next;
        match self.save_now() {
            Ok(()) => Ok(true),
            Err(e) => {
                self.list = before;
                Err(e)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::TestDir;
    use std::fs;

    #[test]
    fn toggle_stars_sorts_and_survives_a_restart() {
        let dir = TestDir::new("favs");
        let mut f = Favorites::load(&dir);
        assert!(f.list.is_empty());
        assert!(f.toggle("snes", "Contra III", Path::new("/r/snes/c.smc")));
        assert!(f.toggle("gbc", "uCity", Path::new("/r/gbc/u.gbc")));
        assert!(f.toggle("nes", "alter ego", Path::new("/r/nes/a.nes")));
        let names: Vec<_> = f.list.iter().map(|x| x.name.as_str()).collect();
        assert_eq!(names, ["alter ego", "Contra III", "uCity"], "by name, ignoring case");
        let again = Favorites::load(&dir);
        assert_eq!(again.list, f.list);
        assert!(!f.toggle("snes", "Contra III", Path::new("/r/snes/c.smc")), "a second Y unstars");
        assert!(!f.contains(Path::new("/r/snes/c.smc")) && f.contains(Path::new("/r/gbc/u.gbc")));
        let set = f.path_set();
        assert!(!set.contains(Path::new("/r/snes/c.smc")) && set.contains(Path::new("/r/gbc/u.gbc")) && set.contains(Path::new("/r/nes/a.nes")));
        assert_eq!(Favorites::load(&dir).list.len(), 2);
    }

    /// A star from a browser that the card refuses to save: an error, and the list stays as the file has it. Red before:
    /// `toggle` dropped the write's error, the browser was told 200 and the star was gone after a restart.
    #[test]
    fn a_star_the_card_refuses_is_an_error_and_changes_nothing() {
        let dir = TestDir::new("favs-refused");
        let mut f = Favorites::load(&dir);
        assert!(f.set_saved("gbc", "uCity", Path::new("/r/gbc/u.gbc"), true).unwrap());
        assert!(!f.set_saved("gbc", "uCity", Path::new("/r/gbc/u.gbc"), true).unwrap(), "already starred: nothing to do");
        // The file's place taken by a folder: every write of it fails.
        fs::remove_file(dir.join("favorites.json")).unwrap();
        fs::create_dir(dir.join("favorites.json")).unwrap();
        fs::write(dir.join("favorites.json").join("x"), b"x").unwrap();
        assert!(f.set_saved("nes", "alter ego", Path::new("/r/nes/a.nes"), true).is_err(), "the refused write is reported");
        assert!(!f.contains(Path::new("/r/nes/a.nes")), "nothing starred that is not saved");
        assert!(f.set_saved("gbc", "uCity", Path::new("/r/gbc/u.gbc"), false).is_err());
        assert!(f.contains(Path::new("/r/gbc/u.gbc")), "nothing unstarred that is not saved");
    }

    #[test]
    fn a_zeroed_favorites_file_comes_back_from_the_backup() {
        let dir = TestDir::new("favs-zeroed");
        let mut f = Favorites::load(&dir);
        f.toggle("gbc", "uCity", Path::new("/r/gbc/u.gbc"));
        fs::write(dir.join("favorites.json"), b"").unwrap();
        let again = Favorites::load(&dir);
        assert_eq!(again.list, f.list, "the star survives a 0-byte file");
    }
}
