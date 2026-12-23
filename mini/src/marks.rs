//! Completed: the stamp a player puts on a game they finished (R on its card), kept in `<data>/completed.json` (the
//! games' paths) and shown on the card, its case's spine and the shelf's line about it.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

#[derive(Default)]
pub struct Completed {
    set: BTreeSet<PathBuf>,
    file: Option<PathBuf>,
}

impl Completed {
    pub fn load(data: &Path) -> Completed {
        let file = data.join("completed.json");
        let set = std::fs::read(&file).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
        Completed { set, file: Some(file) }
    }

    pub fn has(&self, rom: &Path) -> bool {
        self.set.contains(rom)
    }

    /// The stamp on or off; true when it is on now. Written at once.
    pub fn toggle(&mut self, rom: &Path) -> bool {
        let on = if self.set.remove(rom) {
            false
        } else {
            self.set.insert(rom.to_path_buf());
            true
        };
        if let Some(f) = &self.file {
            let _ = pocket_ui::fsutil::write_atomic(f, serde_json::to_string(&self.set).unwrap_or_default().as_bytes());
        }
        on
    }

    #[cfg(test)]
    pub fn len(&self) -> usize {
        self.set.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_stamp_goes_on_and_off_and_stays() {
        let d = std::env::temp_dir().join(format!("mini-completed-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let rom = Path::new("/mnt/SDCARD/Roms/GBA/Golden Sun.gba");
        let mut c = Completed::load(&d);
        assert!(!c.has(rom));
        assert!(c.toggle(rom));
        assert!(Completed::load(&d).has(rom), "kept for the next start");
        assert!(!c.toggle(rom));
        assert_eq!(Completed::load(&d).len(), 0);
        std::fs::remove_dir_all(&d).unwrap();
    }
}
