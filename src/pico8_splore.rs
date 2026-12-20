//! PICO-8 Splore favourites (`favourites.txt` + cached `bbs/carts/*.p8.png`), strictly read-only.
//!
//! Lexaloffle's official PICO-8 stores Splore favourites in `favourites.txt` alongside cached BBS
//! cartridge PNGs under `bbs/carts/` (or `bbs/<first_digit>/`). Reading that list lets favourited
//! Splore carts appear directly on the PICO-8 shelf next to *Splore*, using each `.p8.png`
//! cartridge image as its own cover art and launching in one click with `pico8 -run <cart.p8.png>`,
//! while deduplicating against carts already placed manually in `roms/pico-8`.

use std::collections::HashSet;
use std::io::Read;
use std::path::{Component, Path, PathBuf};
use std::process::Command;

use crate::library::{display_name, title_case, Game};

/// PNG file signature (first 8 bytes of every valid `.p8.png` cartridge).
const PNG_MAGIC: [u8; 8] = [0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a];

/// One parsed entry from PICO-8's `favourites.txt`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FavouriteEntry {
    /// Cart identifier or relative path (e.g. `celeste_classic-0`, `bbs/carts/dank_tomb-0.p8.png`).
    pub cart_ref: String,
    /// Optional human-readable title recorded in `favourites.txt`.
    pub title: Option<String>,
}

/// Parses PICO-8's `favourites.txt` read-only.
///
/// Supports all known Lexaloffle Splore line shapes:
/// - Pipe-delimited with leading pipe and cart id: `|celeste_classic-0|0|celeste classic|author||`
/// - Pipe-delimited with explicit relative path: `| | |0 | |bbs/carts/dank_tomb-0.p8.png |dank_tomb-0 |`
/// - Short `cart_id|Title` pairs
/// - Plain single-column cart ids or relative paths (`celeste_classic-0`, `bbs/carts/foo.p8.png`)
///
/// Blank lines, comments (`#`, `--`, `//`), and malformed entries without a valid cart reference are skipped.
pub fn parse_favourites(text: &str) -> Vec<FavouriteEntry> {
    let mut out = Vec::new();
    for raw in text.lines() {
        let line = raw.trim().trim_start_matches('\u{feff}');
        if line.is_empty() || line.starts_with('#') || line.starts_with("--") || line.starts_with("//") {
            continue;
        }
        if let Some(entry) = parse_line(line) {
            out.push(entry);
        }
    }
    out
}

fn parse_line(line: &str) -> Option<FavouriteEntry> {
    if !line.contains('|') {
        let cart_ref = sanitize_ref(line)?;
        return Some(FavouriteEntry { cart_ref, title: None });
    }
    let leading_pipe = line.starts_with('|');
    let cols: Vec<&str> = line
        .split('|')
        .skip(usize::from(leading_pipe))
        .map(str::trim)
        .collect();

    // First look for an explicit relative cart path in any column (e.g. `bbs/carts/dank_tomb-0.p8.png`).
    let path_col = cols
        .iter()
        .position(|c| !c.is_empty() && (c.contains('/') || has_cart_ext(c)));

    if let Some(idx) = path_col {
        let cart_ref = sanitize_ref(cols[idx])?;
        let title = pick_title_around(&cols, idx);
        return Some(FavouriteEntry { cart_ref, title });
    }

    if leading_pipe {
        // Classic Lexaloffle format: `|<cart_id>|<colour>|<title>|<author>|...`
        let id_col = cols.iter().position(|c| !c.is_empty())?;
        let cart_ref = sanitize_ref(cols[id_col])?;
        let title = cols
            .get(id_col + 2)
            .copied()
            .filter(|t| is_usable_title(t))
            .map(clean_title);
        return Some(FavouriteEntry { cart_ref, title });
    }

    // Two-column `cart_id|Title` shorthand.
    let first = cols.first().copied()?;
    let cart_ref = sanitize_ref(first)?;
    let title = cols
        .get(1)
        .copied()
        .filter(|t| is_usable_title(t))
        .map(clean_title);
    Some(FavouriteEntry { cart_ref, title })
}

fn pick_title_around(cols: &[&str], path_idx: usize) -> Option<String> {
    // Prefer column 2 (standard title slot in Lexaloffle pipe rows) when distinct from the path.
    if path_idx != 2 {
        if let Some(&cand) = cols.get(2) {
            if is_usable_title(cand) && !has_cart_ext(cand) && !cand.contains('/') {
                return Some(clean_title(cand));
            }
        }
    }
    // Otherwise check the column right after the path if it carries a friendly name (not just a bare revision stem).
    if let Some(&after) = cols.get(path_idx + 1) {
        if is_usable_title(after) && !has_cart_ext(after) && !after.contains('/') {
            let path_stem = cart_stem(cols[path_idx]);
            if !after.eq_ignore_ascii_case(&path_stem) {
                return Some(clean_title(after));
            }
        }
    }
    None
}

fn is_usable_title(s: &str) -> bool {
    let t = s.trim();
    if t.is_empty() || t.chars().all(|c| c.is_ascii_digit()) {
        return false;
    }
    t.chars().any(char::is_alphanumeric)
}

fn clean_title(raw: &str) -> String {
    let trimmed = raw.trim();
    // PICO-8 often writes all-lowercase titles in favourites.txt; preserve deliberate mixed case, title-case plain lowercase.
    let has_upper = trimmed.chars().any(char::is_uppercase);
    let spaced = trimmed.replace('_', " ");
    let collapsed = spaced.split_whitespace().collect::<Vec<_>>().join(" ");
    if has_upper { collapsed } else { title_case(&collapsed) }
}

fn has_cart_ext(s: &str) -> bool {
    let lower = s.to_ascii_lowercase();
    lower.ends_with(".p8.png") || lower.ends_with(".p8")
}

/// Rejects empty, NUL, backslash, absolute, or parent-traversing (`..`) cart references.
fn sanitize_ref(raw: &str) -> Option<String> {
    let s = raw.trim();
    if s.is_empty() || s.contains('\0') || s.contains('\\') || s.starts_with('/') {
        return None;
    }
    let p = Path::new(s);
    if p.is_absolute() {
        return None;
    }
    for comp in p.components() {
        match comp {
            Component::Normal(_) => {}
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => return None,
        }
    }
    Some(s.to_string())
}

/// Strips `.p8.png` / `.p8` / `.png` from a cart filename or relative path.
fn cart_stem(s: &str) -> String {
    let base = Path::new(s).file_name().and_then(|n| n.to_str()).unwrap_or(s);
    let lower = base.to_ascii_lowercase();
    if lower.ends_with(".p8.png") {
        base[..base.len() - ".p8.png".len()].to_string()
    } else if lower.ends_with(".p8") {
        base[..base.len() - ".p8".len()].to_string()
    } else if lower.ends_with(".png") {
        base[..base.len() - ".png".len()].to_string()
    } else {
        base.to_string()
    }
}

/// Strips a trailing Splore revision suffix like `-0`, `-12` when present after a non-empty base name.
fn strip_revision(stem: &str) -> &str {
    match stem.rsplit_once('-') {
        Some((head, tail)) if !head.is_empty() && !tail.is_empty() && tail.chars().all(|c| c.is_ascii_digit()) => head,
        _ => stem,
    }
}

fn norm_key(s: &str) -> String {
    s.chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

fn title_from_cart_path(path: &Path) -> String {
    let stem = cart_stem(&path.to_string_lossy());
    let base = strip_revision(&stem);
    let spaced = base.replace('_', " ");
    let clean = display_name(&spaced);
    title_case(&clean)
}

/// True when `path` is a readable, non-empty PNG file (exact 8-byte PNG signature).
pub fn is_valid_png(path: &Path) -> bool {
    let Ok(meta) = std::fs::metadata(path) else { return false };
    if !meta.is_file() || meta.len() < PNG_MAGIC.len() as u64 {
        return false;
    }
    let Ok(mut f) = std::fs::File::open(path) else { return false };
    let mut header = [0u8; 8];
    f.read_exact(&mut header).is_ok() && header == PNG_MAGIC
}

/// True when `path` is a valid, non-empty PICO-8 cart (`.p8.png` verified by PNG magic, `.p8` non-empty).
fn is_valid_cart(path: &Path) -> bool {
    let lower = path.file_name().and_then(|n| n.to_str()).unwrap_or_default().to_ascii_lowercase();
    if lower.ends_with(".p8.png") {
        is_valid_png(path)
    } else if lower.ends_with(".p8") {
        std::fs::metadata(path).is_ok_and(|m| m.is_file() && m.len() > 0)
    } else {
        false
    }
}

/// Returns `Some(path)` when a PICO-8 ROM path is a valid `.p8.png` cartridge that can serve directly as cover art.
/// Never matches empty Splore launcher triggers (`Splore.png`, `Splore.p8`, `zzzsplore.p8`) or corrupt files.
pub fn cart_cover(path: &Path) -> Option<PathBuf> {
    if crate::hostsys::is_splore(path) {
        return None;
    }
    let lower = path.file_name().and_then(|n| n.to_str())?.to_ascii_lowercase();
    if !lower.ends_with(".p8.png") {
        return None;
    }
    is_valid_png(path).then(|| path.to_path_buf())
}

/// Resolves one `FavouriteEntry` to an existing, valid, sandbox-confined cart file under `home`.
fn resolve_cart(home: &Path, canon_home: &Path, entry: &FavouriteEntry) -> Option<PathBuf> {
    let mut candidates = Vec::new();
    let r = &entry.cart_ref;
    if has_cart_ext(r) {
        if r.contains('/') {
            candidates.push(home.join(r));
        } else {
            candidates.push(home.join("bbs/carts").join(r));
            candidates.push(home.join("carts").join(r));
            candidates.push(home.join(r));
        }
    } else if r.contains('/') {
        candidates.push(home.join(format!("{r}.p8.png")));
        candidates.push(home.join(format!("{r}.p8")));
    } else {
        candidates.push(home.join("bbs/carts").join(format!("{r}.p8.png")));
        candidates.push(home.join("bbs/carts").join(format!("{r}.p8")));
        if let Some(first) = r.chars().next().filter(char::is_ascii_digit) {
            candidates.push(home.join("bbs").join(first.to_string()).join(format!("{r}.p8.png")));
            candidates.push(home.join("bbs").join(first.to_string()).join(format!("{r}.p8")));
        }
        candidates.push(home.join("carts").join(format!("{r}.p8.png")));
        candidates.push(home.join("carts").join(format!("{r}.p8")));
    }

    for cand in candidates {
        let Ok(canon) = std::fs::canonicalize(&cand) else { continue };
        if !canon.starts_with(canon_home) {
            continue;
        }
        if crate::hostsys::is_splore(&canon) {
            continue;
        }
        if is_valid_cart(&canon) {
            return Some(cand);
        }
    }
    None
}

/// Reads `favourites.txt` inside a single PICO-8 `home` folder and returns non-duplicate favourite carts
/// that exist as valid cached `.p8.png` / `.p8` files under `home`.
pub fn favourites_in(home: &Path, existing: &[Game]) -> Vec<Game> {
    const MAX_FAVOURITES_BYTES: u64 = 1024 * 1024;
    let Ok(canon_home) = std::fs::canonicalize(home) else {
        return Vec::new();
    };
    // O_NONBLOCK and O_NOFOLLOW keep a pipe or a link from masquerading as the list.
    let bytes = crate::fsutil::dirfd::DirFd::open_root_no_follow(&canon_home)
        .and_then(|dir| dir.read_file_bounded("favourites.txt".as_ref(), MAX_FAVOURITES_BYTES));
    let Some(text) = bytes.ok().and_then(|bytes| String::from_utf8(bytes).ok()) else {
        return Vec::new();
    };

    let mut seen_paths: HashSet<PathBuf> = HashSet::new();
    let mut seen_names: HashSet<String> = HashSet::new();
    let mut seen_stems: HashSet<String> = HashSet::new();
    let mut seen_titles: HashSet<String> = HashSet::new();

    for g in existing {
        seen_paths.insert(std::fs::canonicalize(&g.path).unwrap_or_else(|_| g.path.clone()));
        if let Some(fname) = g.path.file_name().and_then(|n| n.to_str()) {
            seen_names.insert(fname.to_ascii_lowercase());
            let stem = cart_stem(fname);
            let k = norm_key(strip_revision(&stem));
            if !k.is_empty() {
                seen_stems.insert(k);
            }
        }
        let tk = norm_key(&g.name);
        if !tk.is_empty() {
            seen_titles.insert(tk);
        }
    }

    let mut out = Vec::new();
    for entry in parse_favourites(&text) {
        let Some(cart_path) = resolve_cart(home, &canon_home, &entry) else {
            continue;
        };
        let canon = std::fs::canonicalize(&cart_path).unwrap_or_else(|_| cart_path.clone());
        let fname = cart_path.file_name().and_then(|n| n.to_str()).unwrap_or_default().to_ascii_lowercase();
        let stem_key = norm_key(strip_revision(&cart_stem(&fname)));
        let title = entry.title.unwrap_or_else(|| title_from_cart_path(&cart_path));
        let title_key = norm_key(&title);

        if seen_paths.contains(&canon)
            || (!fname.is_empty() && seen_names.contains(&fname))
            || (!stem_key.is_empty() && seen_stems.contains(&stem_key))
            || (!title_key.is_empty() && seen_titles.contains(&title_key))
        {
            continue;
        }
        seen_paths.insert(canon);
        if !fname.is_empty() {
            seen_names.insert(fname);
        }
        if !stem_key.is_empty() {
            seen_stems.insert(stem_key);
        }
        if !title_key.is_empty() {
            seen_titles.insert(title_key);
        }
        out.push(Game { name: title, path: cart_path });
    }
    out
}

/// Candidate PICO-8 home directories to inspect read-only for `favourites.txt` and `bbs/carts/`.
pub fn candidate_homes(pico8_rom_dir: &Path) -> Vec<PathBuf> {
    if let Some(over) = std::env::var_os("POCKETUI_PICO8_HOME").filter(|v| !v.is_empty()) {
        return vec![PathBuf::from(over)];
    }
    let mut out = Vec::new();
    let mut push = |p: PathBuf| {
        if !out.contains(&p) {
            out.push(p);
        }
    };
    push(pico8_rom_dir.to_path_buf());
    push(pico8_rom_dir.join(".lexaloffle/pico-8"));
    if let Some(roms_parent) = pico8_rom_dir.parent() {
        push(roms_parent.join(".lexaloffle/pico-8"));
        // ROCKNIX: ROMs at `/storage/roms/pico-8`, PICO-8 home at `/storage/.lexaloffle/pico-8`.
        if roms_parent == Path::new("/storage/roms") {
            push(PathBuf::from("/storage/.lexaloffle/pico-8"));
        }
    }
    // Only inspect `$HOME/.lexaloffle/pico-8` when `pico8_rom_dir` lives under `$HOME` or `/storage/roms`
    // so isolated tempdir libraries never accidentally pull in a host user's personal PICO-8 favourites.
    if let Some(home) = std::env::var_os("HOME").filter(|v| !v.is_empty()).map(PathBuf::from) {
        if pico8_rom_dir.starts_with(&home) || pico8_rom_dir.starts_with("/storage/roms") {
            push(home.join(".lexaloffle/pico-8"));
        }
    }
    out
}

/// Discovers Splore favourites across all candidate PICO-8 homes for `pico8_rom_dir`, deduplicating
/// against both `existing` manual carts and duplicates across candidate roots.
pub fn favourites_for(pico8_rom_dir: &Path, existing: &[Game]) -> Vec<Game> {
    let mut all_seen: Vec<Game> = existing.to_vec();
    let mut added = Vec::new();
    for home in candidate_homes(pico8_rom_dir) {
        if !home.join("favourites.txt").is_file() {
            continue;
        }
        let next = favourites_in(&home, &all_seen);
        all_seen.extend(next.iter().cloned());
        added.extend(next);
    }
    added
}

/// Locates the official PICO-8 binary (`pico8_64` / `pico8`) for direct `-run` launches.
pub fn find_binary(roms_dir: Option<&Path>) -> Option<PathBuf> {
    if let Some(over) = std::env::var_os("POCKETUI_PICO8_BIN").filter(|v| !v.is_empty()) {
        let p = PathBuf::from(over);
        if p.is_file() {
            return Some(p);
        }
    }
    if let Some(roms) = roms_dir {
        let pico = roms.join("pico-8");
        for rel in ["aarch64/pico8_64", "pico8_64", "pico8", "pico8_dyn"] {
            let cand = pico.join(rel);
            if cand.is_file() {
                return Some(cand);
            }
        }
    }
    if let Some(paths) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&paths) {
            for bin in ["pico8_64", "pico8"] {
                let cand = dir.join(bin);
                if cand.is_file() {
                    return Some(cand);
                }
            }
        }
    }
    None
}

/// Builds the 1-click launch command `pico8 -run <cart.p8.png>` when an official PICO-8 binary is present.
pub fn launch_command(cart: &Path, roms_dir: Option<&Path>) -> Option<Command> {
    let bin = find_binary(roms_dir)?;
    let mut cmd = Command::new(bin);
    cmd.arg("-run").arg(cart);
    Some(cmd)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::TestDir;

    /// Minimal valid PNG bytes (8-byte magic + minimal IHDR chunk) for test cartridges.
    fn fake_png_cart() -> Vec<u8> {
        let mut bytes = PNG_MAGIC.to_vec();
        bytes.extend_from_slice(&[0, 0, 0, 13, b'I', b'H', b'D', b'R', 0, 0, 0, 1, 0, 0, 0, 1, 8, 2, 0, 0, 0]);
        bytes
    }

    #[test]
    fn parses_all_favourites_txt_formats_and_skips_comments_and_traversal() {
        let text = "\
# comment line
-- lua style comment

|celeste_classic-0|0|celeste classic|maddy thorson||
| | |0 | |bbs/carts/dank_tomb-0.p8.png |dank_tomb-0 |
|15133|0|Just One Boss|bridgs||
plain_cart-2|My MixedCase Title
bare_cart-1
|../../etc/passwd|0|Escape||
|/abs/path.p8.png|0|Abs||
";
        let entries = parse_favourites(text);
        assert_eq!(entries.len(), 5, "{entries:?}");
        assert_eq!(entries[0], FavouriteEntry { cart_ref: "celeste_classic-0".into(), title: Some("Celeste Classic".into()) });
        assert_eq!(entries[1], FavouriteEntry { cart_ref: "bbs/carts/dank_tomb-0.p8.png".into(), title: None });
        assert_eq!(entries[2], FavouriteEntry { cart_ref: "15133".into(), title: Some("Just One Boss".into()) });
        assert_eq!(entries[3], FavouriteEntry { cart_ref: "plain_cart-2".into(), title: Some("My MixedCase Title".into()) });
        assert_eq!(entries[4], FavouriteEntry { cart_ref: "bare_cart-1".into(), title: None });
    }

    #[test]
    fn resolves_valid_carts_deduplicates_manual_roms_and_ignores_missing_or_corrupt_files() {
        let dir = TestDir::new("pico8-splore-favs");
        let bbs_carts = dir.join("bbs/carts");
        let bbs_num = dir.join("bbs/1");
        let manual_dir = dir.join("roms/pico-8");
        std::fs::create_dir_all(&bbs_carts).unwrap();
        std::fs::create_dir_all(&bbs_num).unwrap();
        std::fs::create_dir_all(&manual_dir).unwrap();

        // Valid cached carts in bbs/carts and bbs/1.
        let celeste_bbs = bbs_carts.join("celeste_classic-0.p8.png");
        let dank_bbs = bbs_carts.join("dank_tomb-0.p8.png");
        let numeric_bbs = bbs_num.join("15133.p8.png");
        let corrupt_bbs = bbs_carts.join("corrupt-0.p8.png");
        let empty_bbs = bbs_carts.join("empty-0.p8.png");
        std::fs::write(&celeste_bbs, fake_png_cart()).unwrap();
        std::fs::write(&dank_bbs, fake_png_cart()).unwrap();
        std::fs::write(&numeric_bbs, fake_png_cart()).unwrap();
        std::fs::write(&corrupt_bbs, b"not a png at all").unwrap();
        std::fs::write(&empty_bbs, b"").unwrap();

        // Manual cart already in roms/pico-8 (same game as celeste_classic-0 without revision suffix).
        let manual_celeste = manual_dir.join("celeste_classic.p8.png");
        std::fs::write(&manual_celeste, fake_png_cart()).unwrap();
        let existing = vec![Game { name: "Celeste Classic".into(), path: manual_celeste }];

        std::fs::write(
            dir.join("favourites.txt"),
            "\
|celeste_classic-0|0|celeste classic|maddy||
| | |0 | |bbs/carts/dank_tomb-0.p8.png |dank_tomb-0 |
|dank_tomb-0|0|Dank Tomb|duplicate inside favourites.txt||
|15133|0|Just One Boss|bridgs||
|missing_cart-0|0|Missing Cart|||
|corrupt-0|0|Corrupt Cart|||
|empty-0|0|Empty Cart|||
",
        )
        .unwrap();

        let favs = favourites_in(&dir, &existing);
        assert_eq!(favs.len(), 2, "must include Dank Tomb & Just One Boss only, skipping manual duplicate, intra-file duplicate, missing, corrupt & empty: {favs:?}");
        assert_eq!(favs[0].name, "Dank Tomb");
        assert_eq!(favs[0].path, dank_bbs);
        assert_eq!(favs[1].name, "Just One Boss");
        assert_eq!(favs[1].path, numeric_bbs);
    }

    #[test]
    fn cart_cover_accepts_valid_p8_png_and_rejects_splore_triggers_and_corrupt_files() {
        let dir = TestDir::new("pico8-splore-cover");
        let valid = dir.join("dank_tomb-0.p8.png");
        let text_cart = dir.join("hello.p8");
        let corrupt = dir.join("broken.p8.png");
        let splore = dir.join("Splore.png");
        std::fs::write(&valid, fake_png_cart()).unwrap();
        std::fs::write(&text_cart, b"pico-8 cartridge\n").unwrap();
        std::fs::write(&corrupt, b"corrupt bytes").unwrap();
        std::fs::write(&splore, b"").unwrap();

        assert_eq!(cart_cover(&valid), Some(valid));
        assert_eq!(cart_cover(&text_cart), None, ".p8 source files are not PNG covers");
        assert_eq!(cart_cover(&corrupt), None, "corrupt PNG must not be returned as cover");
        assert_eq!(cart_cover(&splore), None, "Splore trigger must not be returned as cover");
    }

    #[test]
    fn launch_command_runs_pico8_with_dash_run_and_cart_path() {
        let dir = TestDir::new("pico8-splore-launch");
        let roms = dir.join("roms");
        let bin = roms.join("pico-8/aarch64/pico8_64");
        let cart = dir.join("bbs/carts/dank_tomb-0.p8.png");
        std::fs::create_dir_all(bin.parent().unwrap()).unwrap();
        std::fs::create_dir_all(cart.parent().unwrap()).unwrap();
        std::fs::write(&bin, b"#!/bin/sh\n").unwrap();
        std::fs::write(&cart, fake_png_cart()).unwrap();

        let cmd = launch_command(&cart, Some(&roms)).expect("finds roms/pico-8/aarch64/pico8_64");
        assert_eq!(cmd.get_program(), bin.as_os_str());
        let args: Vec<&std::ffi::OsStr> = cmd.get_args().collect();
        assert_eq!(args, [std::ffi::OsStr::new("-run"), cart.as_os_str()]);
    }

    #[test]
    fn library_scan_lists_splore_favourites_next_to_splore_without_duplicates() {
        let dir = TestDir::new("pico8-splore-library");
        let roms = dir.join("roms");
        let pico_dir = roms.join("pico-8");
        let bbs_carts = pico_dir.join("bbs/carts");
        let arch = pico_dir.join("aarch64");
        std::fs::create_dir_all(&bbs_carts).unwrap();
        std::fs::create_dir_all(&arch).unwrap();

        // Install official PICO-8 marker + Splore trigger + 1 manual cart + 2 Splore favourites (1 duplicate of manual).
        std::fs::write(arch.join("pico8_64"), b"x").unwrap();
        std::fs::write(pico_dir.join("Splore.png"), b"").unwrap();
        std::fs::write(pico_dir.join("Celeste Classic.p8.png"), fake_png_cart()).unwrap();
        std::fs::write(bbs_carts.join("celeste_classic-0.p8.png"), fake_png_cart()).unwrap();
        std::fs::write(bbs_carts.join("dank_tomb-0.p8.png"), fake_png_cart()).unwrap();
        std::fs::write(
            pico_dir.join("favourites.txt"),
            "|celeste_classic-0|0|celeste classic|maddy||\n| | |0 | |bbs/carts/dank_tomb-0.p8.png |dank_tomb-0 |\n",
        )
        .unwrap();

        let es_cfg = dir.join("es_systems.cfg");
        std::fs::write(
            &es_cfg,
            format!(
                "<systemList><system><name>pico-8</name><fullname>PICO-8</fullname><path>{}</path><extension>.p8 .png</extension><command>x</command></system></systemList>",
                pico_dir.display()
            ),
        )
        .unwrap();

        let systems = crate::library::load(&es_cfg).unwrap();
        assert_eq!(systems.len(), 1);
        let names: Vec<&str> = systems[0].games.iter().map(|g| g.name.as_str()).collect();
        assert_eq!(names, ["Celeste Classic", "Dank Tomb", "Splore"], "Splore favourites appear beside Splore without duplicating manual carts: {names:?}");
        let dank = systems[0].games.iter().find(|g| g.name == "Dank Tomb").unwrap();
        assert_eq!(dank.path, bbs_carts.join("dank_tomb-0.p8.png"));
        assert_eq!(cart_cover(&dank.path), Some(bbs_carts.join("dank_tomb-0.p8.png")));
    }

    #[test]
    fn splore_refuses_oversized_and_linked_lists_even_with_a_playable_cart() {
        let dir = TestDir::new("splore-limit");
        std::fs::create_dir_all(dir.join("bbs/carts")).unwrap();
        std::fs::write(dir.join("bbs/carts/valid-0.p8"), b"pico-8 cartridge\n").unwrap();
        let list = dir.join("favourites.txt");
        let mut content = b"|valid-0|0|Valid Cart||\n#".to_vec();
        content.resize(1024 * 1024, b' ');
        std::fs::write(&list, &content).unwrap();
        assert_eq!(favourites_in(&dir, &[]).len(), 1);
        content.push(b' ');
        std::fs::write(&list, &content).unwrap();
        assert!(favourites_in(&dir, &[]).is_empty());
        std::fs::remove_file(&list).unwrap();
        std::fs::write(dir.join("other.txt"), b"|valid-0|0|Valid Cart||\n").unwrap();
        std::os::unix::fs::symlink(dir.join("other.txt"), &list).unwrap();
        assert!(favourites_in(&dir, &[]).is_empty());
    }

    #[test]
    fn file_source_rule_pico8_splore_favourites() {
        let dir = TestDir::new("pico8-splore-faults");
        let bbs = dir.join("bbs/carts");
        std::fs::create_dir_all(&bbs).unwrap();
        let valid_cart = bbs.join("valid-0.p8.png");
        let valid_p8 = bbs.join("plain-0.p8");
        std::fs::write(&valid_cart, fake_png_cart()).unwrap();
        std::fs::write(&valid_p8, b"pico-8 cartridge\n").unwrap();

        // Missing favourites.txt -> empty, no panic.
        assert!(favourites_in(&dir, &[]).is_empty());

        // Valid seed -> both carts loaded.
        std::fs::write(dir.join("favourites.txt"), "|valid-0|0|Valid Cart||\n|plain-0|0|Plain Cart||\n").unwrap();
        let ok = favourites_in(&dir, &[]);
        assert_eq!(ok.len(), 2);

        // Mutated / corrupted favourites.txt payloads (empty, binary/non-UTF-8, truncated, NUL, huge garbage): never panic.
        for payload in [
            b"".as_slice(),
            b"\xff\xfe\xfd\x00|broken|",
            b"||||||||",
            b"|valid-0\0evil|0|Bad||",
            b"|../outside|0|Escape||",
        ] {
            std::fs::write(dir.join("favourites.txt"), payload).unwrap();
            let _ = favourites_in(&dir, &[]);
        }

        // Corrupted / empty / truncated / wrong-magic cart PNGs and empty .p8 files are safely rejected.
        std::fs::write(dir.join("favourites.txt"), "|valid-0|0|Valid Cart||\n|plain-0|0|Plain Cart||\n").unwrap();
        for bad_png in [b"".as_slice(), b"\x89PNG", b"JUNKDATA12345678"] {
            std::fs::write(&valid_cart, bad_png).unwrap();
            assert_eq!(cart_cover(&valid_cart), None);
            assert!(!is_valid_png(&valid_cart));
            let res = favourites_in(&dir, &[]);
            assert!(!res.iter().any(|g| g.path == valid_cart));
        }
        std::fs::write(&valid_p8, b"").unwrap();
        assert!(favourites_in(&dir, &[]).is_empty());
        // Missing cart files -> false / None.
        let _ = std::fs::remove_file(&valid_cart);
        assert_eq!(cart_cover(&valid_cart), None);
        assert!(!is_valid_png(&valid_cart));
    }
}
