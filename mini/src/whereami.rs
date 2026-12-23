//! "Where was I?": one short line per game for the next time ("Next: Water Temple"), on the game's card and in the
//! pause menu, typed on the on-screen keyboard (`pocket_ui::keyboard`) from the card (Up) or the pause menu (X).
//!
//! Each game has its own file, `<data>/where/<path under Roms/>.txt` (`.pocket-mini/where/GBA/Zelda/Minish Cap.gba.txt`):
//! the whole path under `Roms/` with the game's extension, so two games of the same name in two folders, or a `.gb`
//! and a `.gbc` of one name, never share a line. The player's own notes and guides (`guides`) are other files, never
//! read or written here. A line is at most [`MAX_CHARS`] characters; it is written whole or not at all (a temporary
//! file beside it, flushed, then renamed over it), so a sleep or a power cut while saving leaves the old line or the
//! new one, never half of one.

use std::io::{Read, Write};
use std::path::{Component, Path, PathBuf};

/// The longest line kept: one line on the card at 640 x 480, two at most in Large.
pub const MAX_CHARS: usize = 120;
/// What is read of a file at most (a line of [`MAX_CHARS`] characters is at most 480 bytes in UTF-8).
const READ_CAP: u64 = 1024;
/// The folder under the mini's data folder.
const DIR: &str = "where";

/// The game's place under `Roms/` (`GBA/Zelda/Minish Cap.gba`): what follows the path's last `Roms` folder. Without
/// one (a game started from elsewhere) its folder and file name. `None` for a path that names no file or climbs out
/// (`..`).
pub fn key(rom: &Path) -> Option<PathBuf> {
    let parts: Vec<Component> = rom.components().collect();
    if parts.iter().any(|c| matches!(c, Component::ParentDir)) {
        return None;
    }
    let names: Vec<&std::ffi::OsStr> = parts.iter().filter_map(|c| if let Component::Normal(n) = c { Some(*n) } else { None }).collect();
    let file = *names.last()?;
    let after = names.iter().rposition(|n| n.to_str().is_some_and(|s| s.eq_ignore_ascii_case("roms"))).map(|i| i + 1);
    let from = match after {
        Some(i) if i < names.len() => i,
        _ => names.len().saturating_sub(2),
    };
    let mut rel: PathBuf = names[from..names.len() - 1].iter().collect();
    rel.push(file);
    Some(rel)
}

/// Where the line of the game at `rom` is kept, under the data folder `data`.
pub fn path(data: &Path, rom: &Path) -> Option<PathBuf> {
    let rel = key(rom)?;
    let mut name = rel.file_name()?.to_os_string();
    name.push(".txt");
    Some(data.join(DIR).join(rel.with_file_name(name)))
}

/// `text` as a line is kept: its first line, spaces at the ends and runs of spaces taken in, control characters out, at
/// most [`MAX_CHARS`] characters (cut at a character, never inside one).
pub fn clean(text: &str) -> String {
    let first = text.lines().next().unwrap_or("");
    let mut out = String::new();
    for word in first.split(|c: char| c.is_whitespace() || c.is_control()).filter(|w| !w.is_empty()) {
        if !out.is_empty() {
            out.push(' ');
        }
        out.push_str(word);
    }
    out.chars().take(MAX_CHARS).collect::<String>().trim_end().to_string()
}

/// The game's line, if it has one (read once when the card or the pause menu opens, never per frame).
pub fn read(data: &Path, rom: &Path) -> Option<String> {
    let file = std::fs::File::open(path(data, rom)?).ok()?;
    let mut bytes = Vec::new();
    file.take(READ_CAP).read_to_end(&mut bytes).ok()?;
    let line = clean(&String::from_utf8_lossy(&bytes));
    (!line.is_empty()).then_some(line)
}

/// Keeps `text` (`clean`) as the game's line; an empty one takes the line away. Whole or not at all (module doc).
pub fn write(data: &Path, rom: &Path, text: &str) -> std::io::Result<()> {
    let file = path(data, rom).ok_or_else(|| std::io::Error::new(std::io::ErrorKind::InvalidInput, "no game file"))?;
    let line = clean(text);
    if line.is_empty() {
        return match std::fs::remove_file(&file) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
            _ => Ok(()),
        };
    }
    let dir = file.parent().ok_or_else(|| std::io::Error::new(std::io::ErrorKind::InvalidInput, "no folder"))?;
    std::fs::create_dir_all(dir)?;
    let mut tmp_name = file.file_name().unwrap_or_default().to_os_string();
    tmp_name.push(".part");
    let tmp = dir.join(tmp_name);
    let done = (|| {
        let mut f = std::fs::File::create(&tmp)?;
        f.write_all(line.as_bytes())?;
        f.write_all(b"\n")?;
        f.sync_all()?;
        std::fs::rename(&tmp, &file)?;
        // The rename itself on the card (FAT keeps it once its folder is written).
        if let Ok(d) = std::fs::File::open(dir) {
            let _ = d.sync_all();
        }
        Ok(())
    })();
    if done.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    done
}

/// After this long without playing (14 days) Home's Continue shows the game's line where it says what the case knows,
/// so a game picked up again after a break starts with the player's own reminder.
pub const REMIND_AFTER_SECS: u64 = 14 * 86_400;

/// Whether a game last played at `last_played` (Unix seconds, `recents`) has rested long enough at `now` for its line on
/// Home's Continue: 14 days or more. Never for a time in the future (a clock set back) or a clock never set.
pub fn remind(last_played: u64, now: u64) -> bool {
    last_played > 0 && now >= last_played.saturating_add(REMIND_AFTER_SECS)
}

/// The line as the card and the pause menu show it: "Next: Water Temple" in the player's language.
pub fn shown(line: &str) -> String {
    crate::words::t("Next: {s}").replace("{s}", line)
}

/// The keyboard for the game's line, the line there already typed in (`pocket_ui::keyboard`: A types, B deletes or
/// leaves, X Shift, Y symbols, START keeps it).
pub fn keyboard(now: Option<&str>) -> pocket_ui::keyboard::Keyboard {
    pocket_ui::keyboard::Keyboard { text: now.unwrap_or_default().to_string(), ..Default::default() }
}

/// A button on the line's keyboard, as the mini's keys come (`Key`): what became of the typing. Up to [`MAX_CHARS`]
/// characters are taken; the rest of a press that would pass it is not.
pub fn press(kb: &mut pocket_ui::keyboard::Keyboard, key: crate::input::Key) -> Option<pocket_ui::keyboard::Outcome> {
    use crate::input::Key;
    use pocket_ui::keyboard::Outcome;
    use pocket_ui::pad::Button;
    let b = match key {
        Key::Up => Button::Up,
        Key::Down => Button::Down,
        Key::Left => Button::Left,
        Key::Right => Button::Right,
        Key::A => Button::East,
        Key::B => Button::South,
        Key::X => Button::North,
        Key::Y => Button::West,
        Key::Start => Button::Start,
        // MENU leaves without keeping, wherever the cursor is.
        Key::Menu => return Some(Outcome::Cancelled),
        _ => return None,
    };
    let before = kb.text.clone();
    let out = kb.press(b);
    if kb.text.chars().count() > MAX_CHARS {
        kb.text = before;
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::input::Key;
    use pocket_ui::keyboard::Outcome;

    fn scratch(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("mini-where-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    /// Two games of one name in two folders, and one name with two extensions, keep a line each; a game outside
    /// `Roms/` still has one; a path that climbs out has none.
    #[test]
    fn every_game_has_its_own_line_even_with_the_same_name() {
        let d = scratch("own");
        let data = d.join(".pocket-mini");
        let a = d.join("Roms/GBA/Zelda/Minish Cap.gba");
        let b = d.join("Roms/GBA/Minish Cap.gba");
        let gb = d.join("Roms/GB/Tetris.gb");
        let gbc = d.join("Roms/GB/Tetris.gbc");
        assert_eq!(key(&a), Some(PathBuf::from("GBA/Zelda/Minish Cap.gba")));
        assert_eq!(path(&data, &b), Some(data.join("where/GBA/Minish Cap.gba.txt")));
        write(&data, &a, "Next dungeon").unwrap();
        write(&data, &b, "Get the sword").unwrap();
        write(&data, &gb, "Level 9").unwrap();
        write(&data, &gbc, "Colour mode").unwrap();
        assert_eq!(read(&data, &a).as_deref(), Some("Next dungeon"));
        assert_eq!(read(&data, &b).as_deref(), Some("Get the sword"));
        assert_eq!(read(&data, &gb).as_deref(), Some("Level 9"));
        assert_eq!(read(&data, &gbc).as_deref(), Some("Colour mode"));
        let outside = Path::new("/media/usb/Tetris.gb");
        assert_eq!(key(outside), Some(PathBuf::from("usb/Tetris.gb")));
        assert_eq!(key(Path::new("/mnt/SDCARD/Roms/../etc/passwd")), None);
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// The player's own Markdown note of the game (`guides::notes`) is another file: writing, rewriting and taking the
    /// line away leaves it byte for byte, however long it is.
    #[test]
    fn the_players_own_markdown_notes_are_never_touched() {
        let d = scratch("md");
        let data = d.join(".pocket-mini");
        let rom = d.join("Roms/GBA/Golden Sun.gba");
        std::fs::create_dir_all(data.join("notes/GBA")).unwrap();
        let long: String = (0..400).map(|i| format!("- Djinn {i}: somewhere far away in the north\n")).collect();
        std::fs::write(data.join("notes/GBA/Golden Sun.md"), &long).unwrap();
        write(&data, &rom, "Find the Mars Djinn").unwrap();
        write(&data, &rom, "Vale").unwrap();
        write(&data, &rom, "").unwrap();
        assert_eq!(std::fs::read_to_string(data.join("notes/GBA/Golden Sun.md")).unwrap(), long);
        assert_eq!(crate::guides::notes(&data, "GBA", &rom), Some(data.join("notes/GBA/Golden Sun.md")));
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// Written whole: never a temporary file left, the old line until the new one is in, an empty line takes it away,
    /// one line of at most 120 characters, a long or odd file read in part and tidied.
    #[test]
    fn a_line_is_written_whole_and_kept_short() {
        let d = scratch("whole");
        let data = d.join(".pocket-mini");
        let rom = d.join("Roms/SFC/Chrono Trigger.sfc");
        assert_eq!(read(&data, &rom), None, "no line yet");
        write(&data, &rom, "  Zeal   palace \n second line").unwrap();
        assert_eq!(read(&data, &rom).as_deref(), Some("Zeal palace"));
        let long = "é".repeat(300);
        write(&data, &rom, &long).unwrap();
        assert_eq!(read(&data, &rom).unwrap().chars().count(), MAX_CHARS);
        let dir = data.join("where/SFC");
        let names: Vec<_> = std::fs::read_dir(&dir).unwrap().map(|e| e.unwrap().file_name()).collect();
        assert_eq!(names, vec![std::ffi::OsString::from("Chrono Trigger.sfc.txt")], "no .part left");
        // A huge file someone put there: only its start is read.
        std::fs::write(path(&data, &rom).unwrap(), "x".repeat(1 << 20)).unwrap();
        assert_eq!(read(&data, &rom).unwrap().len(), MAX_CHARS);
        // A stale temporary file from a cut does not count and is replaced.
        std::fs::write(dir.join("Chrono Trigger.sfc.txt.part"), "half").unwrap();
        write(&data, &rom, "End of time").unwrap();
        assert_eq!(read(&data, &rom).as_deref(), Some("End of time"));
        assert!(!dir.join("Chrono Trigger.sfc.txt.part").exists());
        write(&data, &rom, "   ").unwrap();
        assert_eq!(read(&data, &rom), None);
        assert!(!path(&data, &rom).unwrap().exists());
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// The keyboard: the line there comes typed in, A types, B deletes, START keeps it, B on an empty line and MENU
    /// leave; nothing past 120 characters; L, R and SELECT do nothing (they never reach a game or the shelf).
    #[test]
    fn the_keyboard_types_keeps_and_leaves() {
        let mut kb = keyboard(Some("Water"));
        assert_eq!(kb.text, "Water");
        kb.row = 0;
        kb.col = 0;
        assert_eq!(press(&mut kb, Key::A), Some(Outcome::Editing));
        assert_eq!(kb.text, "Water1");
        assert_eq!(press(&mut kb, Key::B), Some(Outcome::Editing));
        assert_eq!(press(&mut kb, Key::Start), Some(Outcome::Done("Water".into())));
        for k in [Key::L, Key::R, Key::Select] {
            assert_eq!(press(&mut kb, k), None);
        }
        assert_eq!(press(&mut kb, Key::Menu), Some(Outcome::Cancelled));
        let mut kb = keyboard(None);
        assert_eq!(press(&mut kb, Key::B), Some(Outcome::Cancelled));
        let mut kb = keyboard(Some(&"a".repeat(MAX_CHARS)));
        kb.row = 0;
        press(&mut kb, Key::A);
        assert_eq!(kb.text.chars().count(), MAX_CHARS, "nothing past the longest line");
    }
}
