//! PICO-8 Splore favourites (`favourites.txt` + cached `bbs/carts/*.p8.png`), strictly read-only.
//!
//! Lexaloffle's official PICO-8 stores Splore favourites in `favourites.txt` alongside cached BBS
//! cartridge PNGs under `bbs/carts/` (or `bbs/<first_digit>/`). Reading that list lets favourited
//! Splore carts appear directly on the PICO-8 shelf next to *Splore*, using each `.p8.png`
//! cartridge image as its own cover art and launching in one click with `pico8 -run <cart.p8.png>`,
//! while deduplicating against carts already placed manually in `roms/pico-8`.

use std::collections::HashSet;
use std::io::{Read, Seek, SeekFrom};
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
        for folder in ["pico-8", "pico8"] {
            let pico = roms.join(folder);
            for rel in ["aarch64/pico8_64", "pico8_64", "pico8", "pico8_dyn"] {
                let cand = pico.join(rel);
                if cand.is_file() {
                    return Some(cand);
                }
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

/// Official PICO-8 executable, matching non-empty `pico8.dat`, and verified SHA-256 digest
/// computed from the exact validated file descriptor for BaseOS native launch binding.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BaseosInstall {
    pub bin: PathBuf,
    pub dat: PathBuf,
    pub sha256: String,
}

/// Dedicated exit code emitted by `deploy/baseos/pico8-run.sh` when runtime validation of the
/// native `pico8_64` installation fails (invalid/mismatched SHA-256, symlink/traversal, missing
/// binary/`pico8.dat`, or non-executable staging). Normal carts retry once as full hosted
/// `pocket-core` (`fake08`); Splore stays native.
pub const BASEOS_INVALID_BINARY_EXIT: i32 = 78;

/// ELF64 little-endian v1 identification prefix (`\x7fELF`, ELFCLASS64=2, ELFDATA2LSB=1, EV_CURRENT=1).
const ELF64_LE_IDENT: [u8; 7] = [0x7f, b'E', b'L', b'F', 2, 1, 1];
/// ELF `e_machine` constant for AArch64 (`EM_AARCH64 = 183`).
const EM_AARCH64: u16 = 183;
/// Minimum valid ELF64 header size in bytes.
const ELF64_HEADER_BYTES: u64 = 64;
/// Exact ELF64 program header entry size (`sizeof(Elf64_Phdr) = 56`).
const ELF64_PHDR_BYTES: u16 = 56;
/// Sanity cap on ELF64 program header count (`e_phnum`).
const ELF64_MAX_PHNUM: u16 = 4096;
/// ELF program header type `PT_LOAD`.
const PT_LOAD: u32 = 1;
/// ELF program header executable flag (`PF_X`).
const PF_X: u32 = 0x1;
/// Upper size bound for a valid native `pico8_64` executable (256 MiB).
const MAX_PICO8_ELF_BYTES: u64 = 256 << 20;

/// Rejects any `..` traversal or symlink along `path` or any of its parent directories.
fn has_no_symlink_ancestors(path: &Path) -> bool {
    if path.as_os_str().is_empty() {
        return false;
    }
    let mut cur = PathBuf::new();
    for comp in path.components() {
        match comp {
            Component::ParentDir => return false,
            Component::RootDir => cur.push(comp.as_os_str()),
            Component::Prefix(p) => cur.push(p.as_os_str()),
            Component::CurDir => {
                if cur.as_os_str().is_empty() {
                    cur.push(".");
                }
            }
            Component::Normal(part) => {
                cur.push(part);
                let Ok(meta) = std::fs::symlink_metadata(&cur) else {
                    return false;
                };
                if meta.file_type().is_symlink() {
                    return false;
                }
            }
        }
    }
    !cur.as_os_str().is_empty()
}

/// Validates that `path` has no symlink ancestors, is a regular (non-symlink) AArch64 ELF64
/// executable with exact `e_phentsize == 56`, a valid in-bounds program header table (`e_phoff`,
/// `e_phnum >= 1`), at least one executable `PT_LOAD` segment (`PF_X`, `p_filesz > 0`,
/// `p_memsz >= p_filesz`) within file bounds, and `e_entry` inside an executable `PT_LOAD` segment
/// (`p_vaddr .. p_vaddr + p_memsz`), and computes the SHA-256 hex digest from the exact same open
/// file descriptor.
pub fn validate_aarch64_elf_sha256(path: &Path) -> Option<String> {
    use sha2::{Digest, Sha256};

    if !has_no_symlink_ancestors(path) {
        return None;
    }
    let meta = std::fs::symlink_metadata(path).ok()?;
    if !meta.is_file() || meta.len() < ELF64_HEADER_BYTES || meta.len() > MAX_PICO8_ELF_BYTES {
        return None;
    }
    let mut opts = std::fs::OpenOptions::new();
    opts.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.custom_flags(libc::O_NOFOLLOW);
    }
    let mut file = opts.open(path).ok()?;
    let fd_meta = file.metadata().ok()?;
    let file_len = fd_meta.len();
    if !fd_meta.is_file() || file_len < ELF64_HEADER_BYTES || file_len > MAX_PICO8_ELF_BYTES {
        return None;
    }

    let mut hdr = [0u8; 64];
    file.read_exact(&mut hdr).ok()?;
    if hdr[..7] != ELF64_LE_IDENT {
        return None;
    }
    let e_type = u16::from_le_bytes([hdr[16], hdr[17]]);
    let e_machine = u16::from_le_bytes([hdr[18], hdr[19]]);
    let e_version = u32::from_le_bytes([hdr[20], hdr[21], hdr[22], hdr[23]]);
    let e_entry = u64::from_le_bytes(hdr[24..32].try_into().ok()?);
    let e_phoff = u64::from_le_bytes(hdr[32..40].try_into().ok()?);
    let e_ehsize = u16::from_le_bytes([hdr[52], hdr[53]]);
    let e_phentsize = u16::from_le_bytes([hdr[54], hdr[55]]);
    let e_phnum = u16::from_le_bytes([hdr[56], hdr[57]]);

    if !matches!(e_type, 2 | 3)
        || e_machine != EM_AARCH64
        || e_version != 1
        || u64::from(e_ehsize) < ELF64_HEADER_BYTES
        || e_phentsize != ELF64_PHDR_BYTES
        || !(1..=ELF64_MAX_PHNUM).contains(&e_phnum)
        || e_phoff < u64::from(e_ehsize)
    {
        return None;
    }
    let ph_table_bytes = u64::from(e_phentsize).checked_mul(u64::from(e_phnum))?;
    if e_phoff.checked_add(ph_table_bytes)? > file_len {
        return None;
    }

    file.seek(SeekFrom::Start(e_phoff)).ok()?;
    let mut phdrs = vec![0u8; usize::try_from(ph_table_bytes).ok()?];
    file.read_exact(&mut phdrs).ok()?;
    let mut has_exec_load = false;
    let mut entry_in_exec_load = false;
    for entry in phdrs.chunks_exact(usize::from(ELF64_PHDR_BYTES)) {
        let p_type = u32::from_le_bytes(entry[0..4].try_into().ok()?);
        if p_type != PT_LOAD {
            continue;
        }
        let p_flags = u32::from_le_bytes(entry[4..8].try_into().ok()?);
        let p_offset = u64::from_le_bytes(entry[8..16].try_into().ok()?);
        let p_vaddr = u64::from_le_bytes(entry[16..24].try_into().ok()?);
        let p_filesz = u64::from_le_bytes(entry[32..40].try_into().ok()?);
        let p_memsz = u64::from_le_bytes(entry[40..48].try_into().ok()?);
        if p_memsz < p_filesz || p_offset.checked_add(p_filesz)? > file_len {
            return None;
        }
        let vaddr_end = p_vaddr.checked_add(p_memsz)?;
        if (p_flags & PF_X) != 0 && p_filesz > 0 {
            has_exec_load = true;
            if e_entry >= p_vaddr && e_entry < vaddr_end {
                entry_in_exec_load = true;
            }
        }
    }
    if !has_exec_load || !entry_in_exec_load {
        return None;
    }

    file.seek(SeekFrom::Start(0)).ok()?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 << 10];
    let mut hashed = 0u64;
    loop {
        let n = file.read(&mut buf).ok()?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
        hashed = hashed.checked_add(n as u64)?;
        if hashed > MAX_PICO8_ELF_BYTES {
            return None;
        }
    }
    if hashed != file_len {
        return None;
    }
    Some(hasher.finalize().iter().map(|b| format!("{b:02x}")).collect())
}

/// Verifies `path` is a regular (non-symlink, no symlink ancestors) AArch64 ELF64 executable with
/// a valid program header table and at least one non-empty in-bounds `PT_LOAD` segment.
pub fn is_valid_aarch64_elf(path: &Path) -> bool {
    validate_aarch64_elf_sha256(path).is_some()
}

/// Whether `path` is a compressed archive cart (`.zip` / `.7z`) that must stay on FAKE-08
/// (native `pico8_64 -run` does not unpack `.zip`/`.7z` archives).
pub fn is_archive_cart(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("zip") || e.eq_ignore_ascii_case("7z"))
}

fn valid_baseos_pair(bin: PathBuf) -> Option<BaseosInstall> {
    let sha256 = validate_aarch64_elf_sha256(&bin)?;
    let dat = bin.parent()?.join("pico8.dat");
    if !has_no_symlink_ancestors(&dat) {
        return None;
    }
    let mut opts = std::fs::OpenOptions::new();
    opts.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.custom_flags(libc::O_NOFOLLOW);
    }
    let ok = opts.open(&dat).and_then(|f| f.metadata()).is_ok_and(|m| m.is_file() && m.len() > 0);
    ok.then_some(BaseosInstall { bin, dat, sha256 })
}

/// Locates official `pico8_64` alongside a non-empty `pico8.dat` in `<roms>/{pico-8,pico8}`
/// (checking `aarch64/pico8_64` before the top-level folder, or `POCKETUI_PICO8_BIN` when set).
pub fn find_baseos_install(roms_dir: &Path) -> Option<BaseosInstall> {
    if let Some(over) = std::env::var_os("POCKETUI_PICO8_BIN").filter(|v| !v.is_empty()) {
        return valid_baseos_pair(PathBuf::from(over));
    }
    for rel in [
        "pico-8/aarch64/pico8_64",
        "pico-8/pico8_64",
        "pico8/aarch64/pico8_64",
        "pico8/pico8_64",
    ] {
        if let Some(found) = valid_baseos_pair(roms_dir.join(rel)) {
            return Some(found);
        }
    }
    None
}

/// Path to the BaseOS native PICO-8 wrapper script (`BRICK_PICO8_RUN` or `$BRICK_APP/bin/pico8-run`).
pub fn baseos_launcher_path() -> PathBuf {
    if let Some(p) = std::env::var_os("BRICK_PICO8_RUN").filter(|v| !v.is_empty()) {
        return PathBuf::from(p);
    }
    if let Some(app) = std::env::var_os("BRICK_APP").filter(|v| !v.is_empty()) {
        return PathBuf::from(app).join("bin/pico8-run");
    }
    PathBuf::from("/mnt/sdcard/pocket-ui/app/bin/pico8-run")
}

/// Whether both the official PICO-8 files (`pico8_64` + `pico8.dat`) and the BaseOS wrapper are present.
pub fn baseos_native_ready(roms_dir: &Path) -> bool {
    find_baseos_install(roms_dir).is_some() && baseos_launcher_path().is_file()
}

/// Builds the BaseOS native PICO-8 command (`sh <pico8-run> --sha256 <hex> <pico8_64> splore` or `run <cart>`).
/// Binds the exact SHA-256 computed during Rust ELF validation so `pico8-run` verifies the staged copy
/// before `exec`. Uses `sh` directly so FAT32/exFAT mounts without execute bits work reliably.
/// Refuses `.zip`/`.7z` archive carts (those stay on FAKE-08).
pub fn baseos_launch_command(path: &Path, roms_dir: &Path) -> Option<Command> {
    let splore = crate::hostsys::is_splore(path);
    if !splore && is_archive_cart(path) {
        return None;
    }
    let install = find_baseos_install(roms_dir)?;
    let launcher = baseos_launcher_path();
    if !launcher.is_file() {
        return None;
    }
    let mut cmd = Command::new("sh");
    cmd.arg(&launcher)
        .arg("--sha256")
        .arg(&install.sha256)
        .arg(&install.bin)
        .env("PICO8_EXPECTED_SHA256", &install.sha256);
    if splore {
        cmd.arg("splore");
    } else {
        cmd.arg("run").arg(path);
    }
    Some(cmd)
}

/// Whether a failed BaseOS native PICO-8 launch should retry exactly once as a full hosted
/// `pocket-core` (`fake08`) session.
///
/// Never retries Splore (Splore always stays native), never retries a run that was already hosted
/// or already retried once, and requires `StartOutcome::NativeBinaryInvalid` plus an installed
/// hosted `pocket-core` + `fake08` core.
pub fn should_retry_hosted_fake08(
    system: &str,
    path: &Path,
    was_hosted: bool,
    start: crate::fallback::StartOutcome,
    quit_requested: bool,
    already_retried: bool,
    fake08_ready: bool,
) -> bool {
    system == "pico-8"
        && !was_hosted
        && start == crate::fallback::StartOutcome::NativeBinaryInvalid
        && !quit_requested
        && !crate::hostsys::is_splore(path)
        && !already_retried
        && fake08_ready
}

/// Builds the 1-click launch command `pico8 -run <cart.p8.png>` when an official PICO-8 binary is present.
pub fn launch_command(cart: &Path, roms_dir: Option<&Path>) -> Option<Command> {
    let bin = find_binary(roms_dir)?;
    let mut cmd = Command::new(bin);
    cmd.arg("-run").arg(cart);
    Some(cmd)
}

#[cfg(test)]
pub(crate) mod tests {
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

    /// Minimal valid AArch64 ELF64 executable with 64-byte header, one 56-byte executable `PT_LOAD`
    /// program header (`p_vaddr = 0x400000`, `p_offset = 0`, `p_filesz = p_memsz = 136`, `PF_R | PF_X`),
    /// `e_entry = 0x400078` inside that executable segment, and a 16-byte AArch64 payload (`nop; ret`).
    pub(crate) fn fake_aarch64_elf() -> Vec<u8> {
        let mut buf = vec![0u8; 64 + 56 + 16];
        let total = buf.len() as u64;
        let base_vaddr: u64 = 0x0040_0000;
        let entry_vaddr: u64 = base_vaddr + 120;
        buf[..7].copy_from_slice(&ELF64_LE_IDENT);
        buf[16..18].copy_from_slice(&2u16.to_le_bytes()); // e_type = ET_EXEC
        buf[18..20].copy_from_slice(&EM_AARCH64.to_le_bytes()); // e_machine = EM_AARCH64
        buf[20..24].copy_from_slice(&1u32.to_le_bytes()); // e_version = EV_CURRENT
        buf[24..32].copy_from_slice(&entry_vaddr.to_le_bytes()); // e_entry inside executable PT_LOAD
        buf[32..40].copy_from_slice(&64u64.to_le_bytes()); // e_phoff = 64
        buf[52..54].copy_from_slice(&64u16.to_le_bytes()); // e_ehsize = 64
        buf[54..56].copy_from_slice(&ELF64_PHDR_BYTES.to_le_bytes()); // e_phentsize = 56
        buf[56..58].copy_from_slice(&1u16.to_le_bytes()); // e_phnum = 1
        // Elf64_Phdr at offset 64: executable PT_LOAD mapping the full 136-byte image at 0x400000
        buf[64..68].copy_from_slice(&PT_LOAD.to_le_bytes()); // p_type = PT_LOAD
        buf[68..72].copy_from_slice(&(0x4u32 | PF_X).to_le_bytes()); // p_flags = PF_R | PF_X
        buf[72..80].copy_from_slice(&0u64.to_le_bytes()); // p_offset = 0
        buf[80..88].copy_from_slice(&base_vaddr.to_le_bytes()); // p_vaddr = 0x400000
        buf[88..96].copy_from_slice(&base_vaddr.to_le_bytes()); // p_paddr = 0x400000
        buf[96..104].copy_from_slice(&total.to_le_bytes()); // p_filesz = 136
        buf[104..112].copy_from_slice(&total.to_le_bytes()); // p_memsz = 136
        buf[112..120].copy_from_slice(&0x1000u64.to_le_bytes()); // p_align = 4096
        buf[120..136].copy_from_slice(&[0x1f, 0x20, 0x03, 0xd5, 0xc0, 0x03, 0x5f, 0xd6, 0, 0, 0, 0, 0, 0, 0, 0]);
        buf
    }

    #[test]
    fn find_baseos_install_checks_all_three_folders_and_requires_valid_aarch64_elf_and_pico8_dat() {
        let dir = TestDir::new("pico8-baseos-install");
        let roms = dir.join("roms");
        std::fs::create_dir_all(roms.join("pico-8")).unwrap();
        assert_eq!(find_baseos_install(&roms), None);

        let valid_elf = fake_aarch64_elf();
        let valid_sha = crate::store::sha256_hex(&valid_elf);
        let top_bin = roms.join("pico-8/pico8_64");
        let top_dat = roms.join("pico-8/pico8.dat");
        std::fs::write(&top_dat, b"pico8data").unwrap();

        // 0. Empty file, shell script, 64-byte dummy header (no phdr/PT_LOAD), truncated phdr/PT_LOAD,
        //    wrong-arch x86_64 ELF, symlinked binary/dat, and symlinked parent folders MUST ALL be rejected!
        std::fs::write(&top_bin, b"").unwrap();
        assert_eq!(find_baseos_install(&roms), None, "empty pico8_64 must be rejected");
        std::fs::write(&top_bin, b"#!/bin/sh\necho pwn\n").unwrap();
        assert_eq!(find_baseos_install(&roms), None, "shell script pico8_64 must be rejected");

        let mut dummy64 = vec![0u8; 64];
        dummy64[..7].copy_from_slice(&ELF64_LE_IDENT);
        dummy64[16..18].copy_from_slice(&2u16.to_le_bytes());
        dummy64[18..20].copy_from_slice(&EM_AARCH64.to_le_bytes());
        std::fs::write(&top_bin, &dummy64).unwrap();
        assert_eq!(find_baseos_install(&roms), None, "64-byte dummy ELF header without PT_LOAD must be rejected");

        let mut zero_filesz = valid_elf.clone();
        zero_filesz[96..104].copy_from_slice(&0u64.to_le_bytes());
        std::fs::write(&top_bin, &zero_filesz).unwrap();
        assert_eq!(find_baseos_install(&roms), None, "PT_LOAD with p_filesz == 0 must be rejected");

        let mut trunc_load = valid_elf.clone();
        trunc_load[96..104].copy_from_slice(&512u64.to_le_bytes());
        trunc_load[104..112].copy_from_slice(&512u64.to_le_bytes());
        std::fs::write(&top_bin, &trunc_load).unwrap();
        assert_eq!(find_baseos_install(&roms), None, "truncated PT_LOAD past EOF must be rejected");

        let mut bad_phentsize = valid_elf.clone();
        bad_phentsize[54..56].copy_from_slice(&32u16.to_le_bytes());
        std::fs::write(&top_bin, &bad_phentsize).unwrap();
        assert_eq!(find_baseos_install(&roms), None, "e_phentsize < 56 must be rejected");

        let mut oversize_phentsize = valid_elf.clone();
        oversize_phentsize.resize(64 + 64 + 16, 0);
        oversize_phentsize[54..56].copy_from_slice(&64u16.to_le_bytes());
        std::fs::write(&top_bin, &oversize_phentsize).unwrap();
        assert_eq!(find_baseos_install(&roms), None, "e_phentsize != 56 (e.g. 64) must be rejected");

        let mut non_exec_load = valid_elf.clone();
        non_exec_load[68..72].copy_from_slice(&0x4u32.to_le_bytes()); // PF_R only, missing PF_X
        std::fs::write(&top_bin, &non_exec_load).unwrap();
        assert_eq!(find_baseos_install(&roms), None, "non-executable PT_LOAD (missing PF_X) must be rejected");

        let mut entry_zero = valid_elf.clone();
        entry_zero[24..32].copy_from_slice(&0u64.to_le_bytes());
        std::fs::write(&top_bin, &entry_zero).unwrap();
        assert_eq!(find_baseos_install(&roms), None, "e_entry outside PT_LOAD (0) must be rejected");

        let mut entry_at_end = valid_elf.clone();
        let exclusive_end = 0x0040_0000u64 + valid_elf.len() as u64;
        entry_at_end[24..32].copy_from_slice(&exclusive_end.to_le_bytes());
        std::fs::write(&top_bin, &entry_at_end).unwrap();
        assert_eq!(find_baseos_install(&roms), None, "e_entry at exclusive p_vaddr + p_memsz end must be rejected");

        // Multi-segment ELF: one executable PT_LOAD and one data-only PT_LOAD, with e_entry in the
        // non-executable data segment -> must be rejected!
        let mut two_seg = vec![0u8; 64 + 56 * 2 + 32];
        let tlen = two_seg.len() as u64;
        two_seg[..7].copy_from_slice(&ELF64_LE_IDENT);
        two_seg[16..18].copy_from_slice(&2u16.to_le_bytes());
        two_seg[18..20].copy_from_slice(&EM_AARCH64.to_le_bytes());
        two_seg[20..24].copy_from_slice(&1u32.to_le_bytes());
        two_seg[24..32].copy_from_slice(&0x0050_0004u64.to_le_bytes()); // points into non-exec data segment!
        two_seg[32..40].copy_from_slice(&64u64.to_le_bytes());
        two_seg[52..54].copy_from_slice(&64u16.to_le_bytes());
        two_seg[54..56].copy_from_slice(&ELF64_PHDR_BYTES.to_le_bytes());
        two_seg[56..58].copy_from_slice(&2u16.to_le_bytes());
        // Phdr 0: executable PT_LOAD at 0x400000
        two_seg[64..68].copy_from_slice(&PT_LOAD.to_le_bytes());
        two_seg[68..72].copy_from_slice(&(0x4u32 | PF_X).to_le_bytes());
        two_seg[72..80].copy_from_slice(&0u64.to_le_bytes());
        two_seg[80..88].copy_from_slice(&0x0040_0000u64.to_le_bytes());
        two_seg[96..104].copy_from_slice(&tlen.to_le_bytes());
        two_seg[104..112].copy_from_slice(&tlen.to_le_bytes());
        // Phdr 1: non-executable RW PT_LOAD at 0x500000
        let p1 = 64 + 56;
        two_seg[p1..p1 + 4].copy_from_slice(&PT_LOAD.to_le_bytes());
        two_seg[p1 + 4..p1 + 8].copy_from_slice(&0x6u32.to_le_bytes()); // PF_R | PF_W, no PF_X
        two_seg[p1 + 8..p1 + 16].copy_from_slice(&0u64.to_le_bytes());
        two_seg[p1 + 16..p1 + 24].copy_from_slice(&0x0050_0000u64.to_le_bytes());
        two_seg[p1 + 32..p1 + 40].copy_from_slice(&16u64.to_le_bytes());
        two_seg[p1 + 40..p1 + 48].copy_from_slice(&16u64.to_le_bytes());
        std::fs::write(&top_bin, &two_seg).unwrap();
        assert_eq!(find_baseos_install(&roms), None, "e_entry inside non-executable PT_LOAD must be rejected");

        let mut x86_elf = valid_elf.clone();
        x86_elf[18..20].copy_from_slice(&62u16.to_le_bytes()); // EM_X86_64
        std::fs::write(&top_bin, &x86_elf).unwrap();
        assert_eq!(find_baseos_install(&roms), None, "x86_64 ELF must be rejected on AArch64 BaseOS");

        let outside_elf = dir.join("outside_elf");
        std::fs::write(&outside_elf, &valid_elf).unwrap();
        std::fs::remove_file(&top_bin).unwrap();
        std::os::unix::fs::symlink(&outside_elf, &top_bin).unwrap();
        assert_eq!(find_baseos_install(&roms), None, "symlinked pico8_64 must be rejected");
        std::fs::remove_file(&top_bin).unwrap();

        // Symlinked parent directory (`roms/pico-8/aarch64 -> outside_dir`) MUST be rejected!
        let outside_dir = dir.join("outside_arch");
        std::fs::create_dir_all(&outside_dir).unwrap();
        std::fs::write(outside_dir.join("pico8_64"), &valid_elf).unwrap();
        std::fs::write(outside_dir.join("pico8.dat"), b"outside").unwrap();
        std::os::unix::fs::symlink(&outside_dir, roms.join("pico-8/aarch64")).unwrap();
        assert_eq!(find_baseos_install(&roms), None, "symlinked parent directory must be rejected");
        std::fs::remove_file(roms.join("pico-8/aarch64")).unwrap();

        // Symlinked pico8.dat beside a valid binary must also be rejected.
        std::fs::write(&top_bin, &valid_elf).unwrap();
        let outside_dat = dir.join("outside_dat");
        std::fs::write(&outside_dat, b"data").unwrap();
        std::fs::remove_file(&top_dat).unwrap();
        std::os::unix::fs::symlink(&outside_dat, &top_dat).unwrap();
        assert_eq!(find_baseos_install(&roms), None, "symlinked pico8.dat must be rejected");
        std::fs::remove_file(&top_dat).unwrap();

        // 1. roms/pico-8/pico8_64 WITHOUT pico8.dat -> None
        assert_eq!(find_baseos_install(&roms), None, "missing pico8.dat must not qualify");
        // Empty 0-byte pico8.dat -> still None
        std::fs::write(&top_dat, b"").unwrap();
        assert_eq!(find_baseos_install(&roms), None, "empty pico8.dat must not qualify");
        // Valid regular AArch64 ELF + non-empty pico8.dat -> found (even if an empty aarch64 dir exists)
        std::fs::write(&top_dat, b"pico8data").unwrap();
        std::fs::create_dir_all(roms.join("pico-8/aarch64")).unwrap();
        assert_eq!(
            find_baseos_install(&roms),
            Some(BaseosInstall { bin: top_bin.clone(), dat: top_dat.clone(), sha256: valid_sha.clone() })
        );

        // 2. roms/pico-8/aarch64/pico8_64 + pico8.dat takes priority over top-level
        let arch_bin = roms.join("pico-8/aarch64/pico8_64");
        let arch_dat = roms.join("pico-8/aarch64/pico8.dat");
        std::fs::write(&arch_bin, &valid_elf).unwrap();
        assert_eq!(
            find_baseos_install(&roms),
            Some(BaseosInstall { bin: top_bin.clone(), dat: top_dat.clone(), sha256: valid_sha.clone() }),
            "aarch64 without pico8.dat falls back to complete top-level install"
        );
        std::fs::write(&arch_dat, b"archdata").unwrap();
        assert_eq!(
            find_baseos_install(&roms),
            Some(BaseosInstall { bin: arch_bin.clone(), dat: arch_dat.clone(), sha256: valid_sha.clone() })
        );

        // 3. roms/pico8/pico8_64 + pico8.dat (alias folder without hyphen)
        let dir2 = TestDir::new("pico8-baseos-alias");
        let roms2 = dir2.join("roms");
        std::fs::create_dir_all(roms2.join("pico8")).unwrap();
        let alias_bin = roms2.join("pico8/pico8_64");
        let alias_dat = roms2.join("pico8/pico8.dat");
        std::fs::write(&alias_bin, &valid_elf).unwrap();
        assert_eq!(find_baseos_install(&roms2), None);
        std::fs::write(&alias_dat, b"data").unwrap();
        assert_eq!(
            find_baseos_install(&roms2),
            Some(BaseosInstall { bin: alias_bin, dat: alias_dat, sha256: valid_sha })
        );
    }

    #[test]
    fn baseos_launch_command_builds_splore_and_run_commands() {
        const CHILD: &str = "POCKETUI_TEST_BASEOS_PICO8_CMD";
        if let Some(dir) = std::env::var_os(CHILD) {
            let dir = PathBuf::from(dir);
            let roms = dir.join("roms");
            let bin = roms.join("pico-8/pico8_64");
            let cart = roms.join("pico-8/Celeste.p8.png");
            let zip_cart = roms.join("pico-8/Packed.zip");
            let seven_z_cart = roms.join("pico-8/Packed.7z");
            let splore = roms.join("pico-8/Splore.png");
            let launcher = dir.join("pico8-run");
            let expected_sha = crate::store::sha256_file(&bin).unwrap();

            let cmd_splore = baseos_launch_command(&splore, &roms).expect("splore command");
            assert_eq!(cmd_splore.get_program(), "sh");
            let args: Vec<_> = cmd_splore.get_args().collect();
            assert_eq!(
                args,
                [
                    launcher.as_os_str(),
                    std::ffi::OsStr::new("--sha256"),
                    std::ffi::OsStr::new(&expected_sha),
                    bin.as_os_str(),
                    std::ffi::OsStr::new("splore"),
                ]
            );

            let cmd_run = baseos_launch_command(&cart, &roms).expect("run command");
            assert_eq!(cmd_run.get_program(), "sh");
            let args: Vec<_> = cmd_run.get_args().collect();
            assert_eq!(
                args,
                [
                    launcher.as_os_str(),
                    std::ffi::OsStr::new("--sha256"),
                    std::ffi::OsStr::new(&expected_sha),
                    bin.as_os_str(),
                    std::ffi::OsStr::new("run"),
                    cart.as_os_str(),
                ]
            );

            // Archive carts (.zip / .7z) must NEVER be handed to native pico8-run.
            assert!(baseos_launch_command(&zip_cart, &roms).is_none(), ".zip cart must stay on FAKE-08");
            assert!(baseos_launch_command(&seven_z_cart, &roms).is_none(), ".7z cart must stay on FAKE-08");
            return;
        }
        let dir = TestDir::new("pico8-baseos-cmd");
        let roms = dir.join("roms");
        std::fs::create_dir_all(roms.join("pico-8")).unwrap();
        std::fs::write(roms.join("pico-8/pico8_64"), fake_aarch64_elf()).unwrap();
        std::fs::write(roms.join("pico-8/pico8.dat"), b"data").unwrap();
        std::fs::write(roms.join("pico-8/Celeste.p8.png"), fake_png_cart()).unwrap();
        std::fs::write(roms.join("pico-8/Packed.zip"), b"PK\x03\x04").unwrap();
        std::fs::write(roms.join("pico-8/Packed.7z"), b"7z\xbc\xaf").unwrap();
        let launcher = dir.join("pico8-run");
        std::fs::write(&launcher, "#!/bin/sh\n").unwrap();

        let out = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["pico8_splore::tests::baseos_launch_command_builds_splore_and_run_commands", "--exact"])
            .env(CHILD, &*dir)
            .env("BRICK_PICO8_RUN", &launcher)
            .env_remove("POCKETUI_PICO8_BIN")
            .output()
            .unwrap();
        let stdout = String::from_utf8_lossy(&out.stdout);
        assert!(out.status.success() && stdout.contains("1 passed"), "{stdout}{}", String::from_utf8_lossy(&out.stderr));
    }

    #[test]
    fn hosted_fake08_retry_policy_only_retries_normal_carts_once_and_keeps_splore_native() {
        use crate::fallback::StartOutcome;
        let dir = TestDir::new("pico8-retry-policy");
        let cart = dir.join("Celeste.p8.png");
        let text_cart = dir.join("Hello.p8");
        let splore_png = dir.join("Splore.png");
        let splore_p8 = dir.join("zzzsplore.p8");
        std::fs::write(&cart, fake_png_cart()).unwrap();
        std::fs::write(&text_cart, b"pico-8 cartridge\n").unwrap();
        std::fs::write(&splore_p8, b"").unwrap(); // 0-byte Splore trigger file

        assert!(should_retry_hosted_fake08("pico-8", &cart, false, StartOutcome::NativeBinaryInvalid, false, false, true));
        assert!(should_retry_hosted_fake08("pico-8", &text_cart, false, StartOutcome::NativeBinaryInvalid, false, false, true));

        // Splore must NEVER fall back to FAKE-08 (both synthesized Splore.png and 0-byte zzzsplore.p8).
        assert!(!should_retry_hosted_fake08("pico-8", &splore_png, false, StartOutcome::NativeBinaryInvalid, false, false, true));
        assert!(!should_retry_hosted_fake08("pico-8", &splore_p8, false, StartOutcome::NativeBinaryInvalid, false, false, true));

        // Strictly one-shot, never on already-hosted runs, user Quit, other outcomes, missing fake08, or other systems.
        assert!(!should_retry_hosted_fake08("pico-8", &cart, false, StartOutcome::NativeBinaryInvalid, false, true, true));
        assert!(!should_retry_hosted_fake08("pico-8", &cart, true, StartOutcome::NativeBinaryInvalid, false, false, true));
        assert!(!should_retry_hosted_fake08("pico-8", &cart, false, StartOutcome::NativeBinaryInvalid, true, false, true));
        assert!(!should_retry_hosted_fake08("pico-8", &cart, false, StartOutcome::Unknown, false, false, true));
        assert!(!should_retry_hosted_fake08("pico-8", &cart, false, StartOutcome::NoFrame, false, false, true));
        assert!(!should_retry_hosted_fake08("pico-8", &cart, false, StartOutcome::Rejected, false, false, true));
        assert!(!should_retry_hosted_fake08("pico-8", &cart, false, StartOutcome::NativeBinaryInvalid, false, false, false));
        assert!(!should_retry_hosted_fake08("gba", &cart, false, StartOutcome::NativeBinaryInvalid, false, false, true));
    }
}
