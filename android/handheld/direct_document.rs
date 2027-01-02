//! A large game picked through Android's folder picker, made ready while the insertion animation runs: its checksum is
//! read here once and kept in `direct-content/<key>/source.json`, where the player's own `DirectGame` finds it. Without it
//! the player would read the whole game on its GL thread before the first picture. Only the JNI call itself is in
//! `app_android.rs`; the host's tests drive this file with real descriptors (at the end of `player_speed.rs`).
use pocket_ui::platform::android_content::DirectGame;
use std::fs::File;
use std::os::fd::{FromRawFd, RawFd};
use std::path::PathBuf;

/// Takes `fd` over from Java and closes it on every way out. `words` reads the game's key and file name, `data` the app's
/// folder (the player's `data_dir`). "" when the game is ready, else why it can't start, as Java expects it.
pub fn prepare(fd: RawFd, words: impl FnOnce() -> Result<(String, String), String>, data: impl FnOnce() -> PathBuf) -> String {
    if fd < 0 {
        return "No document descriptor".into();
    }
    // SAFETY: Java detached this descriptor for us; nobody else closes it.
    let source = unsafe { File::from_raw_fd(fd) };
    let ready = || -> Result<(), String> {
        let (key, name) = words()?;
        // The rule of `PocketBase.launchInternal`: the key becomes a folder name.
        if key.len() != 16 || !key.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')) {
            return Err("Invalid game identity".into());
        }
        // The name is checked in there (no folder, no way up); its short-lived alias goes again with the value.
        DirectGame::new(source, &data().join("direct-content").join(key), &name).map(drop).map_err(|e| e.to_string())
    };
    ready().err().unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::TestDir;
    use std::os::fd::IntoRawFd;
    use std::path::Path;

    const KEY: &str = "0123456789abcdef";
    const NAME: &str = "Large game.chd";

    /// A game just over the size from which Java asks for the preparation (64 MiB), without its blocks on the disk.
    fn large(dir: &Path) -> PathBuf {
        let path = dir.join("picked.chd");
        File::create(&path).unwrap().set_len((64 << 20) + 1).unwrap();
        path
    }
    fn descriptors_of(path: &Path) -> usize {
        std::fs::read_dir("/proc/self/fd").unwrap().flatten().filter(|e| std::fs::read_link(e.path()).is_ok_and(|to| to == path)).count()
    }
    fn ask(path: &Path, data: &Path, key: &str, name: &str) -> String {
        prepare(File::open(path).unwrap().into_raw_fd(), || Ok((key.into(), name.into())), || data.into())
    }

    #[test]
    fn a_picked_game_over_64_mib_is_ready_and_the_player_takes_the_checksum_over() {
        let dir = TestDir::new("prepare-large-document");
        let (game, data) = (large(&dir), dir.join("files"));
        assert_eq!(ask(&game, &data, KEY, NAME), "", "the game may start");
        assert_eq!(descriptors_of(&game), 0, "Java's descriptor is closed");
        let folder = data.join("direct-content").join(KEY);
        let kept: Vec<_> = std::fs::read_dir(&folder).unwrap().flatten().map(|e| e.file_name()).collect();
        assert_eq!(kept, ["source.json"], "only the checksum stays, no copy and no alias");
        // Mark the kept checksum: the player, opening the same document its own way, must use it and not read the game again.
        let cache = folder.join("source.json");
        let mut stamp: serde_json::Value = serde_json::from_slice(&std::fs::read(&cache).unwrap()).unwrap();
        assert_ne!(stamp["crc"], 4711);
        stamp["crc"] = 4711.into();
        std::fs::write(&cache, stamp.to_string()).unwrap();
        let playing = DirectGame::new(File::open(&game).unwrap(), &folder, NAME).unwrap();
        let mark = std::fs::read_to_string(playing.path().with_file_name(".stage")).unwrap();
        assert!(mark.trim_end().ends_with(" 4711"), "the player read the game again: {mark}");
    }

    #[test]
    fn a_wrong_key_or_name_is_refused_and_the_descriptor_closed() {
        let dir = TestDir::new("prepare-refused-document");
        let (game, data) = (large(&dir), dir.join("files"));
        for key in ["", "0123456789abcde", "0123456789abcdef0", "../../../../saves", "0123456789ABCDEF", "0123456789abcde/"] {
            assert_eq!(ask(&game, &data, key, NAME), "Invalid game identity", "{key:?}");
        }
        assert!(!data.exists(), "a refused key makes no folder");
        for name in ["", ".", "..", "../saves.srm", "sub/game.chd", "sub\\game.chd", "/etc/hosts", "nul\0.chd"] {
            assert_ne!(ask(&game, &data, KEY, name), "", "{name:?}");
        }
        let folder = data.join("direct-content").join(KEY);
        assert_eq!(std::fs::read_dir(&folder).unwrap().count(), 0, "nothing stays of a refused name");
        let unread = prepare(File::open(&game).unwrap().into_raw_fd(), || Err("no string".into()), || data.clone());
        assert_eq!(unread, "no string");
        assert_eq!(prepare(-1, || Ok((KEY.into(), NAME.into())), || data.clone()), "No document descriptor");
        assert_eq!(descriptors_of(&game), 0, "every refusal closes Java's descriptor");
    }
}
