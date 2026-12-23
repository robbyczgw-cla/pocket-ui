//! The game card's reading (the card's L): a game's guides and the player's own notes, plain text and Markdown, read
//! small and shown as lines. No PDF, no pictures: a guide is read up to `MAX_BYTES` and dropped when the card closes.
//!
//! - **Guides** are found as Allium finds them for its in-game Guide (game_info.rs `find_guides`, v1.0.2): from the
//!   game's folder up to `Roms/`, a `Guides/` folder with the game's path under it, as a folder of guides
//!   (`Guides/GBA/Zelda/*`) or one file (`Guides/GBA/Zelda.txt`; the mini reads `.md` too). The ones Allium reads go
//!   to its in-game menu with the game (`allium`), so a game started here has its Guide there as well.
//! - **Notes** are the player's own: `<data>/notes/<SYSTEM>/<game>.txt` or `.md`, `<SYSTEM>` the game's folder under
//!   `Roms/` (`.pocket-mini/notes/GBA/Golden Sun.txt`).

use std::path::{Path, PathBuf};

/// The most of a guide read at once (a long walkthrough is a few hundred KB: its start is read, the page says so).
pub const MAX_BYTES: usize = 192 * 1024;

/// Allium's guides for `rom`, as its `find_guides` lists them: the files of the first `Guides/<path>/` folder found on
/// the way up, else the first `Guides/<path>.txt`. `games`: Allium's `Roms/` (the way up ends there).
pub fn allium(rom: &Path, games: &Path) -> Vec<PathBuf> {
    found(rom, games, &["txt"])
}

/// What the card offers to read: Allium's guides and Markdown ones (`Guides/<path>.md`).
pub fn for_game(rom: &Path, games: &Path) -> Vec<PathBuf> {
    found(rom, games, &["txt", "md"])
}

fn found(rom: &Path, games: &Path, exts: &[&str]) -> Vec<PathBuf> {
    let mut parent = rom.to_path_buf();
    while parent.pop() {
        let mut g = parent.join("Guides");
        if g.is_dir() {
            if let Ok(rel) = rom.strip_prefix(&parent) {
                g.push(rel);
            }
            g.set_extension("");
            if g.is_dir() {
                let mut files: Vec<PathBuf> = std::fs::read_dir(&g).into_iter().flatten().flatten().map(|e| e.path()).filter(|p| p.is_file()).collect();
                files.sort();
                if !files.is_empty() {
                    return files;
                }
            }
            for ext in exts {
                g.set_extension(ext);
                if g.is_file() {
                    return vec![g];
                }
            }
        }
        if parent == games || parent.parent().is_none() {
            break;
        }
    }
    Vec::new()
}

/// The player's notes for a game of `folder` (its folder under `Roms/`): `<data>/notes/<folder>/<stem>.txt` or `.md`.
pub fn notes(data: &Path, folder: &str, rom: &Path) -> Option<PathBuf> {
    let stem = rom.file_stem()?;
    ["txt", "md"].iter().map(|ext| data.join("notes").join(folder).join(stem).with_extension(ext)).find(|p| p.is_file())
}

/// A text read for the page: at most `MAX_BYTES` (cut at a line), as lines with Markdown's marks taken off (headings'
/// #, emphasis, code fences, link targets), tabs as spaces. And whether it was cut.
pub fn read(path: &Path) -> std::io::Result<(Vec<String>, bool)> {
    use std::io::Read;
    let mut buf = Vec::new();
    std::fs::File::open(path)?.take(MAX_BYTES as u64 + 1).read_to_end(&mut buf)?;
    let cut = buf.len() > MAX_BYTES;
    if cut {
        buf.truncate(MAX_BYTES);
        if let Some(nl) = buf.iter().rposition(|b| *b == b'\n') {
            buf.truncate(nl);
        }
    }
    let md = path.extension().is_some_and(|e| e.eq_ignore_ascii_case("md"));
    let text = String::from_utf8_lossy(&buf);
    let lines = text.lines().filter(|l| !(md && l.trim_start().starts_with("```"))).map(|l| plain(l, md)).collect();
    Ok((lines, cut))
}

/// One line as it is shown: tabs as four spaces, no carriage return; Markdown's marks off.
fn plain(line: &str, md: bool) -> String {
    let l = line.trim_end_matches('\r').replace('\t', "    ");
    if !md {
        return l;
    }
    let t = l.trim_start_matches('#').trim_start();
    let t = if l.starts_with('#') { t } else { l.as_str() };
    let mut out = String::with_capacity(t.len());
    let mut rest = t;
    // [text](target) → text
    while let Some(open) = rest.find('[') {
        match (rest[open..].find("]("), rest[open..].find(')')) {
            (Some(mid), Some(close)) if mid < close => {
                out.push_str(&rest[..open]);
                out.push_str(&rest[open + 1..open + mid]);
                rest = &rest[open + close + 1..];
            }
            _ => break,
        }
    }
    out.push_str(rest);
    // A list's mark as a dot; emphasis and code marks off.
    let out = match out.trim_start().strip_prefix("- ").or_else(|| out.trim_start().strip_prefix("* ")) {
        Some(item) => format!("{}· {item}", &out[..out.len() - out.trim_start().len()]),
        None => out,
    };
    out.replace("**", "").replace("__", "").replace(['`', '*'], "")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("mini-guides-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("Roms/GBA")).unwrap();
        d
    }

    #[test]
    fn guides_are_found_where_allium_finds_them_and_notes_in_the_mini_s_folder() {
        let d = temp("find");
        let (games, rom) = (d.join("Roms"), d.join("Roms/GBA/Golden Sun.gba"));
        std::fs::write(&rom, b"x").unwrap();
        assert!(for_game(&rom, &games).is_empty() && allium(&rom, &games).is_empty(), "none: an empty list, never an error");
        // Roms/Guides/GBA/Golden Sun.txt: Allium's own place.
        std::fs::create_dir_all(d.join("Roms/Guides/GBA")).unwrap();
        std::fs::write(d.join("Roms/Guides/GBA/Golden Sun.md"), "# Walkthrough\n").unwrap();
        assert!(allium(&rom, &games).is_empty(), "Allium reads .txt guides only");
        assert_eq!(for_game(&rom, &games), vec![d.join("Roms/Guides/GBA/Golden Sun.md")]);
        std::fs::write(d.join("Roms/Guides/GBA/Golden Sun.txt"), "Walkthrough\n").unwrap();
        assert_eq!(allium(&rom, &games), vec![d.join("Roms/Guides/GBA/Golden Sun.txt")]);
        // A folder of guides nearer the game comes first, every file in it in order.
        std::fs::create_dir_all(d.join("Roms/GBA/Guides/Golden Sun")).unwrap();
        std::fs::write(d.join("Roms/GBA/Guides/Golden Sun/b.txt"), "b").unwrap();
        std::fs::write(d.join("Roms/GBA/Guides/Golden Sun/a.md"), "a").unwrap();
        assert_eq!(allium(&rom, &games), vec![d.join("Roms/GBA/Guides/Golden Sun/a.md"), d.join("Roms/GBA/Guides/Golden Sun/b.txt")]);
        // Notes: the player's own file.
        let data = d.join(".pocket-mini");
        assert_eq!(notes(&data, "GBA", &rom), None);
        std::fs::create_dir_all(data.join("notes/GBA")).unwrap();
        std::fs::write(data.join("notes/GBA/Golden Sun.txt"), "Djinn list").unwrap();
        assert_eq!(notes(&data, "GBA", &rom), Some(data.join("notes/GBA/Golden Sun.txt")));
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn markdown_reads_as_plain_lines_and_a_long_guide_only_its_start() {
        let d = temp("read");
        let md = d.join("g.md");
        std::fs::write(&md, "# Chapter 1\r\nGet the **Lift** psynergy, see [the map](http://x/map).\n```\ncode\n```\n\tTab\n- Use *Frost* here\n  * then Move").unwrap();
        let (lines, cut) = read(&md).unwrap();
        assert!(!cut);
        assert_eq!(lines, vec!["Chapter 1", "Get the Lift psynergy, see the map.", "code", "    Tab", "· Use Frost here", "  · then Move"]);
        let big = d.join("big.txt");
        std::fs::write(&big, "0123456789\n".repeat(MAX_BYTES / 11 + 100)).unwrap();
        let (lines, cut) = read(&big).unwrap();
        assert!(cut && lines.len() <= MAX_BYTES / 11 && lines.iter().all(|l| l == "0123456789"), "cut at a whole line");
        assert!(read(&d.join("none.txt")).is_err());
        std::fs::remove_dir_all(&d).unwrap();
    }
}

/// A source key and position in the plain text, independent of wrapping.
/// Fixed header, UTF-8 payload. The player never opens the original document.
pub fn pin_path(data: &Path, rom: &Path) -> PathBuf {
    use sha2::{Digest, Sha256};
    data.join("pins").join(format!("{:x}.txt", Sha256::digest(rom.as_os_str().as_encoded_bytes())))
}

pub fn pin(data: &Path, rom: &Path, source: &Path, position: (u32, u32), lines: &[String]) -> std::io::Result<()> {
    use sha2::{Digest, Sha256};
    let mut bytes = Vec::with_capacity(556);
    bytes.extend_from_slice(b"PIN1");
    bytes.extend_from_slice(&Sha256::digest(source.as_os_str().as_encoded_bytes()));
    bytes.extend_from_slice(&position.0.to_le_bytes());
    bytes.extend_from_slice(&position.1.to_le_bytes());
    for (i, line) in lines.iter().enumerate() {
        if i != 0 && bytes.len() < 556 {
            bytes.push(b'\n');
        }
        let mut n = line.len().min(556 - bytes.len());
        while !line.is_char_boundary(n) {
            n -= 1;
        }
        bytes.extend_from_slice(&line.as_bytes()[..n]);
        if n < line.len() {
            break;
        }
    }
    crate::core::saves::write_atomic(&pin_path(data, rom), &bytes)
}

pub fn pinned(data: &Path, rom: &Path) -> Option<String> {
    let mut bytes = crate::core::saves::read_bounded(&pin_path(data, rom), 556).ok()?;
    if !bytes.starts_with(b"PIN1") || bytes.len() <= 44 {
        return None;
    }
    bytes.drain(..44);
    String::from_utf8(bytes).ok()
}
