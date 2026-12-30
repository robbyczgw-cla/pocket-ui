//! A document-provider library. Identity comes from the provider, names only choose a system and presentation.
use serde::{Deserialize, Serialize};
use std::{
    collections::{HashMap, HashSet},
    path::Path,
};

#[derive(Clone, Deserialize, Serialize)]
pub struct Document {
    pub uri: String,
    pub id: String,
    pub authority: String,
    pub relative: String,
    /// Display name of the folder the player selected; paths below it need not repeat a system name.
    #[serde(default)]
    pub root_name: String,
    #[serde(default)]
    pub sheet: String,
    /// As its provider says; negative when it doesn't.
    #[serde(default = "unknown_size")]
    pub size: i64,
}
fn unknown_size() -> i64 {
    -1
}
impl Document {
    /// Tree-independent identity survives rescans and renames supported by the provider.
    pub fn key(&self) -> String {
        format!("{}:{}", self.authority, self.id)
    }
    /// Whether it is Pocket Media's (`is_media_document`). A file's id on the phone's own storage is its whole path, which
    /// tells a console's folder above the chosen one, and a card's top whatever the card is called; else the chosen
    /// folder's name has to do.
    pub fn is_media(&self) -> bool {
        // With more than one chosen folder each has its own mark in front (`@root/`).
        let relative = self.relative.split_once('/').filter(|(mark, _)| mark.starts_with('@')).map_or(self.relative.as_str(), |(_, rest)| rest);
        let above = self.id.split_once(':').and_then(|(_, path)| path.strip_suffix(relative)).filter(|above| above.is_empty() || above.ends_with('/'));
        is_media_document(above.unwrap_or(&self.root_name), relative)
    }
    /// A nearer system folder wins; otherwise the chosen root supplies the same alias-aware context.
    pub fn folder_system(&self) -> Option<(&'static str, &'static str, &'static str, u32)> {
        folder_system(&self.relative).or_else(|| system(&self.root_name))
    }
    /// In a `bios` folder: one of its folders, or the chosen folder itself.
    pub fn in_bios(&self) -> bool {
        in_bios_folder(&self.relative) || self.root_name.eq_ignore_ascii_case("bios")
    }
}
#[derive(Clone)]
pub struct Game {
    pub name: String,
    pub key: String,
    pub uri: String,
    pub relative: String,
    pub system: &'static str,
    pub system_id: &'static str,
    pub profile: &'static str,
    pub color: u32,
    pub missing: Vec<String>,
    /// Total bytes of the entry and its known parts, for space checks; -1 if any size is unknown.
    pub size: i64,
    /// Only the selected entry's bytes (`Document::size`), matching `frozen::Mark::rom_bytes`.
    pub document_size: i64,
    /// Read-only provider pictures, best cover first. Never filesystem paths.
    pub covers: Vec<String>,
    pub pictures: Vec<String>,
    /// A same-name .cht beside this game, read on the scan worker.
    pub cheats: String,
    /// A disc sheet's files (its tracks, a playlist's discs and theirs), each once: what the start copies beside it.
    /// Empty for a game of one file.
    pub parts: Vec<Part>,
}

/// A file a game's sheet names: its document, and where it goes in the sheet's copy (the name as the sheet writes it, from
/// the copy's folder, `/` between folders). A sheet naming files beside its own folder comes first itself, with its folder
/// (`parts_of`); no name leaves the copy's folder.
#[derive(Clone, Debug, PartialEq)]
pub struct Part {
    pub uri: String,
    pub name: String,
}

/// Large disc and archive systems exempt from the 512 MiB cartridge cap: their loaders stream the game's path. Other systems
/// retain `document_check::MAX_IN_MEMORY` as a product cap, even when their core also sets `need_fullpath`.
/// `GameCopy.PLAYED_FROM_FILE` names these cores: change them together.
pub fn plays_from_its_file(system: &str) -> bool {
    matches!(system, "psp" | "psx" | "saturn" | "dreamcast" | "segacd" | "pcenginecd" | "pc" | "gamecube" | "wii" | "3ds")
}

/// The size of a PlayStation BIOS file.
pub const PS1_BIOS_BYTES: i64 = 512 << 10;
/// A PlayStation BIOS by its usual name (`scph5501.bin`, PSP's `psxonpsp660.bin`), in any letters. Never a game.
pub fn is_ps1_bios_name(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    let Some(stem) = name.strip_suffix(".bin") else { return false };
    if stem == "psxonpsp660" {
        return true;
    }
    let Some(code) = stem.strip_prefix("scph") else { return false };
    let digits = code.trim_end_matches(|c: char| c.is_ascii_lowercase());
    (3..=5).contains(&digits.len()) && digits.bytes().all(|b| b.is_ascii_digit()) && code.len() - digits.len() <= 1
}
/// Whether the player's private BIOS folder holds a PlayStation BIOS (`PocketBase.copyBios` fills it).
pub fn has_ps1_bios(folder: &Path) -> bool {
    std::fs::read_dir(folder).is_ok_and(|entries| {
        entries.flatten().any(|e| is_ps1_bios_name(&e.file_name().to_string_lossy()) && e.metadata().is_ok_and(|m| m.is_file() && m.len() == PS1_BIOS_BYTES as u64))
    })
}
/// Missing-BIOS guidance before a start. Saturn, Sega CD, PC Engine CD and Famicom Disk System require one; PS1 and Dreamcast can use their built-in replacements.
/// The copy worker checks real lengths and readability again, before the core starts.
pub fn bios_hint(system: &str, among_folders: &[Part], kept: &Path) -> Option<&'static str> {
    let found = among_folders.iter().any(|p| bios_file(&p.name).is_some_and(|b| b.0 == system && (system != "dreamcast" || b.1 == "dc/dc_boot.bin")));
    let kept = match system {
        "psx" => has_ps1_bios(kept),
        "saturn" => ["saturn_bios.bin", "sega_101.bin", "mpr-17933.bin"].iter().any(|n| kept.join(n).metadata().is_ok_and(|m| m.is_file() && m.len() == PS1_BIOS_BYTES as u64)),
        "dreamcast" => kept.join("dc/dc_boot.bin").metadata().is_ok_and(|m| m.is_file() && m.len() == 2 << 20),
        "segacd" => ["bios_CD_U.bin", "bios_CD_E.bin", "bios_CD_J.bin"].iter().any(|n| kept.join(n).metadata().is_ok_and(|m| m.is_file() && m.len() == 128 << 10)),
        "pcenginecd" => [("syscard3.pce", 256 << 10), ("syscard2.pce", 256 << 10), ("syscard1.pce", 256 << 10), ("gexpress.pce", 32 << 10)]
            .iter()
            .any(|(n, sz)| kept.join(n).metadata().is_ok_and(|m| m.is_file() && m.len() == *sz as u64)),
        "fds" => kept.join("disksys.rom").metadata().is_ok_and(|m| m.is_file() && m.len() == 8 << 10),
        _ => return None,
    };
    if found || kept { return None; }
    match system {
        "psx" => Some(PS1_BIOS_MISSING),
        "saturn" => Some(SATURN_BIOS_MISSING),
        "dreamcast" => Some(DREAMCAST_BIOS_MISSING),
        "segacd" => Some(SEGACD_BIOS_MISSING),
        "pcenginecd" => Some(PCECD_BIOS_MISSING),
        "fds" => Some(FDS_BIOS_MISSING),
        _ => None,
    }
}
pub const PS1_BIOS_MISSING: &str = "No PlayStation BIOS. If a game hangs, put one in a folder named bios.";
/// The PlayStation BIOS files among the chosen folders, in any folder there, the size of one: what the player's private
/// BIOS folder gets before a PlayStation game starts. Named in lower case, as PCSX ReARMed looks for them first; the
/// first of a name wins.
pub fn ps1_bios(documents: &[Document]) -> Vec<Part> {
    let mut out: Vec<Part> = Vec::new();
    for d in documents {
        let name = d.relative.rsplit('/').next().unwrap_or_default().to_ascii_lowercase();
        if is_ps1_bios_name(&name) && (d.size == PS1_BIOS_BYTES || d.size < 0) && !out.iter().any(|p| p.name == name) {
            out.push(Part { uri: d.uri.clone(), name });
        }
    }
    out
}

/// A BIOS accepted by our bundled players: system, private relative name and exact length. No ROMs are bundled.
/// Names are matched without case; Dreamcast's files go in Flycast's `dc/` system subfolder, and Sega CD's region
/// files, also under their common dump names (`us_scd1_9210.bin`), normalize to PicoDrive's canonical `bios_CD_{U,E,J}.bin`.
pub fn bios_file(name: &str) -> Option<(&'static str, String, i64)> {
    let name = name.to_ascii_lowercase();
    let leaf = name.strip_prefix("dc/").unwrap_or(&name);
    let (system, dest, size) = match leaf {
        "saturn_bios.bin" | "sega_101.bin" | "mpr-17933.bin" => ("saturn", leaf.to_string(), 512 << 10),
        "dc_boot.bin" | "dc_bios.bin" => ("dreamcast", "dc/dc_boot.bin".into(), 2 << 20),
        "dc_flash.bin" => ("dreamcast", "dc/dc_flash.bin".into(), 128 << 10),
        // Console boot screen's files (`boot_screen`): the Nintendo logo, the Mega-CD's and the PC Engine CD's.
        "gb_bios.bin" => ("gb", leaf.to_string(), 256),
        "gbc_bios.bin" => ("gbc", leaf.to_string(), 2304),
        "gba_bios.bin" => ("gba", leaf.to_string(), 16384),
        "bios_cd_u.bin" | "us_scd1_9210.bin" => ("segacd", "bios_CD_U.bin".into(), 128 << 10),
        "bios_cd_e.bin" | "eu_mcd1_9210.bin" => ("segacd", "bios_CD_E.bin".into(), 128 << 10),
        "bios_cd_j.bin" | "jp_mcd1_9112.bin" => ("segacd", "bios_CD_J.bin".into(), 128 << 10),
        // PC Engine CD's System Cards (Beetle PCE Fast, `android/cores.lock.json`) and FDS BIOS (Nestopia).
        // `BiosFiles.java` takes the same names and sizes.
        "syscard3.pce" | "syscard2.pce" | "syscard1.pce" => ("pcenginecd", leaf.to_string(), 256 << 10),
        "gexpress.pce" => ("pcenginecd", leaf.to_string(), 32 << 10),
        "disksys.rom" => ("fds", leaf.to_string(), 8 << 10),
        _ if is_ps1_bios_name(&name) => ("psx", name, PS1_BIOS_BYTES),
        _ => return None,
    };
    Some((system, dest, size))
}
/// The other common names [`bios_file`] takes for the BIOS the player keeps as `kept`, in lower case.
pub fn bios_aliases(kept: &str) -> &'static [&'static str] {
    match kept {
        "bios_CD_U.bin" => &["us_scd1_9210.bin"],
        "bios_CD_E.bin" => &["eu_mcd1_9210.bin"],
        "bios_CD_J.bin" => &["jp_mcd1_9112.bin"],
        _ => &[],
    }
}
pub const SATURN_BIOS_MISSING: &str = "Saturn needs a BIOS. Put saturn_bios.bin, sega_101.bin or mpr-17933.bin in a selected folder, then run Game check.";
pub const DREAMCAST_BIOS_MISSING: &str = "No Dreamcast BIOS. Flycast uses its built-in replacement. For better compatibility, add dc_boot.bin and dc_flash.bin to a selected bios folder.";
pub const SEGACD_BIOS_MISSING: &str = "Sega CD needs a BIOS. Put bios_CD_U.bin, bios_CD_E.bin or bios_CD_J.bin in a selected folder, then run Game check.";
pub const PCECD_BIOS_MISSING: &str = "PC Engine CD needs a BIOS. Put syscard3.pce in a selected folder, then run Game check.";
pub const FDS_BIOS_MISSING: &str = "Famicom Disk System needs a BIOS. Put disksys.rom in a selected folder, then run Game check.";
/// All supported BIOS files among the granted folders. Metadata of an unknown size is checked again while copying.
pub fn player_bios(documents: &[Document]) -> Vec<Part> {
    let mut out: Vec<Part> = Vec::new();
    for d in documents {
        let Some((_, name, size)) = bios_file(d.relative.rsplit('/').next().unwrap_or_default()) else { continue };
        if (d.size == size || d.size < 0) && !out.iter().any(|p| p.name == name) {
            out.push(Part { uri: d.uri.clone(), name });
        }
    }
    out
}

/// Common ES-DE and Daijisho aliases. An ancestor system wins over a generic disc/archive extension.
pub fn system(id: &str) -> Option<(&'static str, &'static str, &'static str, u32)> {
    let normalized = id.to_ascii_lowercase();
    // Another name for a system ("GCN", "Nintendo Wii", "MAME"): the ids `layouts` gives it, the first one known here.
    known(&normalized).or_else(|| crate::layouts::system_ids(&normalized).into_iter().find_map(known))
}
fn known(id: &str) -> Option<(&'static str, &'static str, &'static str, u32)> {
    crate::systems::catalog(id)
}
/// What a player calls the system with folder or id `id`: "Super Nintendo" for "snes". An id this list doesn't know is its
/// own name, as before. A raw folder name must never reach the screen where a system is named (it once read
/// "snes, just now" under a game's title).
pub fn system_name(id: &str) -> String {
    system(id).map_or_else(|| id.to_string(), |s| s.1.to_string())
}
/// The canonical id of every system in the catalog (assets/data/systems.toml), in the file's order.
pub const SYSTEM_IDS: [&str; 41] = crate::systems::CATALOG_IDS;
/// The file types a system's players open, as far as the shelf lists them (`shelf_type`): its bundled core's or its
/// emulator app's. Used by the Game check: another type in its folder won't start.
pub fn takes(id: &str) -> &'static [&'static str] {
    crate::systems::takes(id)
}
/// A file type the shelf lists at all.
pub fn shelf_type(ext: &str) -> bool {
    matches!(ext, "gb" | "gbc" | "gba" | "nes" | "fds" | "sfc" | "smc" | "sms" | "gg" | "md" | "gen" | "32x" | "z64" | "n64" | "v64" | "nds" | "zip" | "7z" | "iso" | "chd" | "cue" | "ccd" | "gdi" | "cdi" | "m3u" | "pbp" | "cso" | "rvz" | "gcm" | "gcz" | "ciso" | "wbfs" | "wad" | "3ds" | "cci" | "cxi" | "3dsx" | "vpk" | "ngp" | "ngc" | "ngpc" | "lnx" | "pce" | "bin" | "ws" | "wsc" | "a26" | "wua" | "wud" | "wux" | "wuhb" | "p8" | "dosz")
}
/// The ending of a PICO-8 cartridge saved as a picture.
const PICO8_CART_PNG: &str = ".p8.png";

/// A PICO-8 cartridge saved as a picture (`Celeste.p8.png`), by its file name. A plain picture (`cover.png`) is none.
pub fn is_pico8_cart_png(path: &str) -> bool {
    let file = path.rsplit(['/', '\\']).next().unwrap_or_default().to_ascii_lowercase();
    file.len() > PICO8_CART_PNG.len() && file.ends_with(PICO8_CART_PNG)
}

/// The file type a game file counts as, from its name alone, in lower case: its extension, except that a PICO-8 cartridge
/// saved as a picture (`Celeste.p8.png`) counts as `p8`. The folder import (`android_handheld::picked`), the shelf
/// (`scan`, `library`) and Game check (`game_check`, `document_check`) all read a file's type here, so such a cartridge
/// reaches the shelf by every way in, and a plain picture (`cover.png`) is only ever a `png`, which no system of Android's
/// list takes (`play_route_cfg::es_systems`).
pub fn game_type(path: &str) -> String {
    if is_pico8_cart_png(path) {
        return "p8".into();
    }
    Path::new(path).extension().unwrap_or_default().to_string_lossy().to_ascii_lowercase()
}

/// A game file's name without its type (`game_type`): "Celeste" for `Celeste.p8.png` as for `Celeste.p8`.
pub fn game_stem(path: &str) -> String {
    let file = path.rsplit(['/', '\\']).next().unwrap_or_default();
    if is_pico8_cart_png(file) {
        return file[..file.len() - PICO8_CART_PNG.len()].to_string();
    }
    Path::new(file).file_stem().unwrap_or_default().to_string_lossy().into_owned()
}

fn reference(sheet: &str, file: &str) -> Option<String> {
    let mut parts: Vec<&str> = sheet.rsplit_once('/').map_or(Vec::new(), |(p, _)| p.split('/').collect());
    if file.starts_with('/') || file.contains(':') {
        return None;
    }
    let file = file.replace('\\', "/");
    for part in file.split('/') {
        match part {
            "" | "." => (),
            ".." => {
                parts.pop()?;
            }
            s => parts.push(s),
        }
    }
    Some(parts.join("/"))
}
/// Where the files are: by their path, and by their path in lower case when only one file has it.
struct Paths<'a> {
    exact: HashSet<&'a str>,
    folded: HashMap<String, Option<&'a str>>,
}
impl<'a> Paths<'a> {
    fn new(documents: &'a [Document]) -> Self {
        let mut folded = HashMap::new();
        for d in documents {
            folded.entry(d.relative.to_lowercase()).and_modify(|e| *e = None).or_insert(Some(d.relative.as_str()));
        }
        Paths { exact: documents.iter().map(|d| d.relative.as_str()).collect(), folded }
    }
    /// The file at `path`. A sheet made on Windows may name its tracks in other letters than the files have; the one file
    /// that differs only so is it.
    fn find(&self, path: &str) -> Option<String> {
        if self.exact.contains(path) {
            return Some(path.to_string());
        }
        self.folded.get(&path.to_lowercase()).copied().flatten().map(str::to_string)
    }
}
/// The files a disc sheet names, as it writes them: a cue's, playlist's or gdi's lines, and for a CloneCD `.ccd` its `.img`
/// and, when it is there, its `.sub` (the shelf's rule beside a folder, `library::sheet_tracks_in`).
fn named_files(d: &Document, paths: &Paths) -> Vec<String> {
    let kind = game_type(&d.relative);
    if kind != "ccd" {
        return crate::library_names::sheet_references(&kind, &d.sheet);
    }
    let stem = game_stem(&d.relative);
    let sub = format!("{stem}.sub");
    let mut out = vec![format!("{stem}.img")];
    if reference(&d.relative, &sub).and_then(|p| paths.find(&p)).is_some() {
        out.push(sub);
    }
    out
}
/// Every file a disc sheet (m3u, cue, gdi, ccd) names: the sheet, the file as the sheet writes it, and where that file is
/// among `documents` (None: it is not there).
pub fn sheet_files(documents: &[Document]) -> Vec<(String, String, Option<String>)> {
    let paths = Paths::new(documents);
    let mut out = Vec::new();
    for d in documents {
        for file in named_files(d, &paths) {
            let path = reference(&d.relative, &file).and_then(|path| paths.find(&path));
            out.push((d.relative.clone(), file, path));
        }
    }
    out
}
/// `path` from `folder`, both from the chosen folder's top: `../` for each step up.
fn relative_to(folder: &str, path: &str) -> String {
    let from: Vec<&str> = folder.split('/').filter(|s| !s.is_empty()).collect();
    let to: Vec<&str> = path.split('/').collect();
    let same = from.iter().zip(&to).take_while(|(a, b)| a == b).count();
    let mut parts = vec![".."; from.len() - same];
    parts.extend(&to[same..]);
    parts.join("/")
}
/// The folder that holds both `a` and `b` (folders from the chosen folder's top, `""` for the top itself).
fn common_folder(a: &str, b: &str) -> String {
    let (a, b): (Vec<&str>, Vec<&str>) = (a.split('/').filter(|s| !s.is_empty()).collect(), b.split('/').filter(|s| !s.is_empty()).collect());
    a.iter().zip(&b).take_while(|(x, y)| x == y).map(|(x, _)| *x).collect::<Vec<_>>().join("/")
}
fn folder_part(path: &str) -> &str {
    path.rsplit_once('/').map_or("", |(f, _)| f)
}
/// A sheet's files, down through a playlist's sheets, each once, the sheet itself left out, and their sizes added to its
/// own (-1 when one isn't known), with the paths of the sheets among them. Names as the sheets write them: the core looks
/// for them by those names. A sheet that names a file in a folder beside its own (`../Tracks/01.bin`) is copied under the
/// nearest folder that holds them all: the sheet itself is then the first part, placed there with its folder
/// (`Set/Game.cue`), and no name ever leaves the copy's folder.
fn parts_of(sheet: &Document, by_path: &HashMap<&str, &Document>, paths: &Paths) -> (Vec<Part>, i64, Vec<String>) {
    let folder = folder_part(&sheet.relative);
    let mut found_parts: Vec<(&Document, String)> = Vec::new();
    let mut size = sheet.size;
    let mut seen = HashSet::from([sheet.relative.clone()]);
    // (the sheet's document, its path as written by the sheet above), three deep as `frozen::fingerprint` reads.
    let mut pending = vec![(sheet, sheet.relative.clone(), 0)];
    while let Some((d, written, depth)) = pending.pop() {
        if depth > 0 {
            found_parts.push((d, written.clone()));
            size = if size < 0 || d.size < 0 { -1 } else { size + d.size };
        }
        if depth >= 3 {
            continue;
        }
        let mut found = Vec::new();
        for file in named_files(d, paths) {
            let (Some(as_written), Some(path)) = (reference(&written, &file), reference(&d.relative, &file).and_then(|p| paths.find(&p))) else { continue };
            let Some(document) = by_path.get(path.as_str()) else { continue };
            if seen.insert(path) {
                found.push((*document, as_written, depth + 1));
            }
        }
        // Depth first, in the sheet's order: a playlist's first disc with its tracks, then the next.
        pending.extend(found.into_iter().rev());
    }
    let top = found_parts.iter().fold(folder.to_string(), |top, (_, written)| common_folder(&top, folder_part(written)));
    let mut parts = Vec::new();
    if top != folder {
        parts.push(Part { uri: sheet.uri.clone(), name: relative_to(&top, &sheet.relative) });
    }
    let nested = found_parts.iter().map(|(d, _)| d.relative.clone()).collect();
    parts.extend(found_parts.into_iter().map(|(d, written)| Part { uri: d.uri.clone(), name: relative_to(&top, &written) }));
    (parts, size, nested)
}
/// A folder called bios holds a console's BIOS files, none of them a game (a PC Engine card's `syscard3.pce` looks like one).
pub fn in_bios_folder(relative: &str) -> bool {
    Path::new(relative).parent().is_some_and(|p| p.iter().any(|c| c.eq_ignore_ascii_case("bios")))
}
/// The system a game's folders name; the nearest wins.
pub fn folder_system(relative: &str) -> Option<(&'static str, &'static str, &'static str, u32)> {
    Path::new(relative).parent().and_then(|p| p.ancestors().filter_map(|p| p.file_name()?.to_str()).find_map(|s| system(&s.to_ascii_lowercase())))
}
/// Pocket Media's folders, beside the systems' folders: films, then music.
pub const MEDIA_FOLDERS: [&str; 2] = ["Videos", "Music"];
/// Whether a folder straight in `roms` is one of Pocket Media's: never a system, a game's folder or a stray.
pub fn is_media_folder(name: &str) -> bool {
    MEDIA_FOLDERS.iter().any(|f| name.eq_ignore_ascii_case(f))
}
/// Whether a file is Pocket Media's: `chosen` is the folder the player picked, with those above it as far as they are known,
/// `relative` the file below it. `Videos` or `Music` was picked itself, or lies straight in the picked folder or in a `Roms`
/// folder. Whatever a console's folder holds is the console's: `gba/Music/` and `psx` picked with a `Music` in it are games.
pub fn is_media_document(chosen: &str, relative: &str) -> bool {
    let dirs = |path| str::split(path, '/').filter(|d| !d.is_empty());
    let top = dirs(chosen).count();
    let path: Vec<&str> = dirs(chosen).chain(dirs(folder_part(relative))).collect();
    let is_media = |i: usize| is_media_folder(path[i]) && (i + 1 == top || i == top || (i > 0 && path[i - 1].eq_ignore_ascii_case("roms")));
    (0..path.len()).find(|i| is_media(*i)).is_some_and(|at| !path[..at].iter().any(|d| system(d).is_some()))
}
/// Sheets are the launchable game; referenced discs/tracks are hidden, missing dependencies remain visible as advice.
pub fn scan(mut documents: Vec<Document>) -> Vec<Game> {
    // Films and music in the chosen folder are Pocket Media's, before any of them could count as a disc or a picture.
    documents.retain(|d| !d.is_media());
    let mut dependencies = HashSet::new();
    let mut missing = HashMap::<String, Vec<String>>::new();
    for (sheet, file, path) in sheet_files(&documents) {
        match path {
            Some(path) => {
                dependencies.insert(path);
            }
            None => missing.entry(sheet).or_default().push(file),
        }
    }
    let art = crate::document_art::Index::new(&documents);
    let paths = Paths::new(&documents);
    let by_path: HashMap<&str, &Document> = documents.iter().map(|d| (d.relative.as_str(), d)).collect();
    let mut sheets: HashMap<String, (Vec<Part>, i64)> = HashMap::new();
    for d in &documents {
        if matches!(game_type(&d.relative).as_str(), "cue" | "m3u" | "gdi" | "ccd") && !dependencies.contains(&d.relative) {
            let (parts, size, nested) = parts_of(d, &by_path, &paths);
            // A playlist's disc that lacks a track: the playlist lacks it too (the disc's own sheet is no game on the shelf).
            let lost: Vec<String> = nested.iter().filter_map(|n| missing.get(n)).flatten().cloned().collect();
            if !lost.is_empty() {
                missing.entry(d.relative.clone()).or_default().extend(lost);
            }
            sheets.insert(d.relative.clone(), (parts, size));
        }
    }
    drop(by_path);
    drop(paths);
    let mut seen = HashSet::new();
    let mut games = Vec::new();
    for d in documents {
        let key = d.key();
        if !seen.insert(key.clone()) || dependencies.contains(&d.relative) || d.in_bios() || bios_file(d.relative.rsplit('/').next().unwrap_or_default()).is_some() {
            continue;
        }
        let ext = game_type(&d.relative);
        if !shelf_type(&ext) {
            continue;
        }
        let Some((system_id, system, profile, color)) = d.folder_system().or_else(|| system(&ext)) else {
            continue;
        };
        let stem = game_stem(&d.relative);
        let name = crate::library_names::title_case(&crate::library_names::display_name(&stem.replace('_', " ")));
        let (parts, size) = sheets.remove(&d.relative).unwrap_or((Vec::new(), d.size));
        games.push(Game {
            name,
            key,
            uri: d.uri.clone(),
            size,
            document_size: d.size,
            parts,
            missing: missing.remove(&d.relative).unwrap_or_default(),
            covers: art.pictures(&d, false),
            pictures: art.pictures(&d, true),
            cheats: art.cheats(&d),
            relative: d.relative,
            system,
            system_id,
            profile,
            color,
        });
    }
    games.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()).then(a.key.cmp(&b.key)));
    games
}
/// What the shelf holds that a new scan could change: each game with the disc files it lacks.
pub fn shelf_state<'a>(games: impl Iterator<Item = &'a Game>) -> HashMap<String, Vec<String>> {
    games.map(|g| (g.key.clone(), g.missing.clone())).collect()
}

/// Whether a scan has nothing new for the shelf. A track copied in adds no game, but Play goes by `missing`.
pub fn same_shelf(known: &HashMap<String, Vec<String>>, games: &[Game]) -> bool {
    games.len() == known.len() && games.iter().all(|g| known.get(&g.key) == Some(&g.missing))
}

#[cfg(test)]
mod tests {
    use super::*;
    fn doc(id: &str, path: &str, sheet: &str) -> Document {
        Document {
            id: id.into(),
            authority: "provider".into(),
            uri: format!("content://provider/tree/x/document/{id}"),
            size: -1,
            relative: path.into(),
            root_name: String::new(),
            sheet: sheet.into(),
        }
    }
    /// The folder chosen for the games may be the one above `Videos` and `Music`, or a card's top.
    #[test]
    fn films_and_music_in_the_chosen_folder_are_no_games() {
        let games = [doc("g", "psx/Game.cue", "FILE \"Game.bin\" BINARY"), doc("t", "psx/Game.bin", ""), doc("m", "gba/Music/Song Maker.gba", "")];
        let mut media = Vec::new();
        for (n, path) in ["Videos/Show/1.mkv", "Videos/psx/Disc.cue", "Videos/psx/Disc.bin", "music/gba/Theme.gba", "Roms/Videos/gba/x.gba", "@second/Music/snes/y.sfc"].iter().enumerate() {
            media.push(doc(&format!("v{n}"), path, if path.ends_with("cue") { "FILE \"Disc.bin\" BINARY" } else { "" }));
        }
        let mut chosen = doc("c", "@third/gba/z.gba", "");
        chosen.root_name = "Videos".into();
        media.push(chosen);
        let shelf = |documents: Vec<Document>| scan(documents).into_iter().map(|g| (g.relative, g.size, g.missing, g.parts.len())).collect::<Vec<_>>();
        let without = shelf(games.to_vec());
        assert_eq!(without.iter().map(|g| g.0.as_str()).collect::<Vec<_>>(), ["psx/Game.cue", "gba/Music/Song Maker.gba"]);
        assert_eq!(shelf(media.into_iter().chain(games).collect()), without);
    }
    /// A console's folder chosen itself keeps its `Music` and `Videos`: a game there still has its tracks.
    #[test]
    fn a_console_s_own_music_folder_stays_with_its_games() {
        let with = |path: &str, root: &str, id: &str, sheet: &str| Document { root_name: root.into(), id: id.into(), ..doc("", path, sheet) };
        let cue = "FILE \"Track.bin\" BINARY";
        for (root, above) in [("psx", "primary:ROMs/psx/"), ("PlayStation", "opaque-"), ("RPG", "1234-ABCD:psx/RPG/"), ("Music", "1234-ABCD:Roms/psx/Music/")] {
            for folder in ["Music/", "Videos/", "Roms/Music/", "@second/Music/"] {
                let file = |name: &str, sheet: &str| {
                    let relative = format!("{folder}{name}");
                    with(&relative, root, &format!("{above}{}", relative.trim_start_matches("@second/")), sheet)
                };
                let (sheet, track) = (file("Game.cue", cue), file("Track.bin", ""));
                assert!(!sheet.is_media() && !track.is_media(), "{root}: {folder}");
                // Which console a folder named after none belongs to is not this rule's question.
                if system(root).is_some() {
                    let games = scan(vec![sheet, track]);
                    assert_eq!(games.len(), 1, "{root}: {folder}");
                    assert!(games[0].missing.is_empty() && games[0].parts.len() == 1, "{root}: {folder}: its track comes along");
                }
            }
        }
        // A card's top is no console's folder, also when the card is called like one; nor is a card called "Music" music.
        assert!(with("Videos/psx/Disc.cue", "PSX", "1234-ABCD:Videos/psx/Disc.cue", cue).is_media());
        assert!(!with("gba/Game.gba", "MUSIC", "1234-ABCD:gba/Game.gba", "").is_media());
        assert!(with("psx/Disc.cue", "Videos", "primary:Movies/Videos/psx/Disc.cue", cue).is_media(), "the films' folder chosen itself");
    }
    #[test]
    fn a_system_s_other_folder_names_are_that_system_and_ngc_stays_neo_geo_pocket_color() {
        // "GCN" was a tester's GameCube folder (Discord #testers 05.12.2026); the full names are Android frontends' lists.
        for (folder, expected) in [
            ("GCN", "gamecube"), ("gcn", "gamecube"), ("Nintendo GameCube", "gamecube"), ("Nintendo Wii", "wii"), ("wii", "wii"),
            ("Nintendo Wii U", "wiiu"), ("WiiU", "wiiu"), ("Nintendo 3DS", "3ds"), ("N3DS", "3ds"), ("Microsoft Xbox", "xbox"),
            ("Sony PlayStation 2", "ps2"), ("Sony PSP", "psp"), ("PlayStation Portable", "psp"), ("Sony PlayStation", "psx"),
        ] {
            assert_eq!(system(folder).map(|s| s.0), Some(expected), "{folder}");
        }
        assert_eq!(system("ngc").map(|s| s.0), Some("ngpc"));
        assert_eq!(system("NGC").map(|s| s.0), Some("ngpc"));
        assert_eq!(system("bios"), None);
    }
    #[test]
    fn selecting_a_system_folder_keeps_its_system_and_identity() {
        for (folder, expected, file) in [("PSP", "psp", "Game.chd"), ("playstationportable", "psp", "Game.chd"), ("ps1", "psx", "Game.chd"), ("GENESIS", "megadrive", "Game.bin")] {
            let selected: Document = serde_json::from_value(serde_json::json!({
                "authority":"provider", "id":"unchanged", "uri":"content://provider/document/unchanged",
                "relative":"@pocket-root-second/".to_string()+file, "root_name":folder
            })).unwrap();
            let selected = scan(vec![selected]);
            assert_eq!(selected.len(), 1, "a directly selected {folder} folder must not lose its games");
            assert_eq!(selected[0].system_id, expected, "{folder}/{file}");
            let parent = scan(vec![doc("unchanged", &format!("{folder}/{file}"), "")]);
            assert_eq!(selected[0].key, parent[0].key, "changing the grant's root must keep the same saves");
        }
    }
    #[test]
    fn selected_root_context_preserves_sets_and_nearer_system_folders() {
        let mut cue = doc("cue", "@root/RPG/Game.cue", "FILE \"Track.bin\" BINARY");
        cue.root_name = "ps1".into();
        let mut track = doc("track", "@root/RPG/Track.bin", "");
        track.root_name = "ps1".into();
        let games = scan(vec![cue, track]);
        assert_eq!(games.len(), 1);
        assert_eq!(games[0].system_id, "psx");
        assert_eq!(games[0].parts[0].name, "Track.bin");
        assert!(games[0].missing.is_empty());
        let mut child = doc("child", "gba/Game.gba", "");
        child.root_name = "psp".into();
        assert_eq!(scan(vec![child])[0].system_id, "gba", "the nearest named system stays authoritative");
        let legacy: Document = serde_json::from_value(serde_json::json!({"authority":"provider", "id":"old", "uri":"content://provider/old", "relative":"Unknown/Game.chd"})).unwrap();
        assert!(scan(vec![legacy]).is_empty(), "an unknown or older root must not guess a disc system");
        let mut bios = doc("bios", "firmware.gba", "");
        bios.root_name = "BIOS".into();
        assert!(scan(vec![bios]).is_empty(), "a directly selected BIOS folder still holds no games");
    }
    /// Console boot screen's files on Android (`boot_screen`): copied into the private BIOS folder under the names the cores
    /// read, only at their original size, and never games.
    #[test]
    fn boot_screen_bios_files_are_copied_under_the_cores_names() {
        let docs = vec![sized("dmg", "bios/GB_BIOS.BIN", "", 256), sized("cgb", "bios/gbc_bios.bin", "", 2304), sized("agb", "BIOS/gba_bios.bin", "", 16384),
            sized("mcd", "bios/bios_cd_e.bin", "", 128 << 10), sized("pce", "bios/SYSCARD3.PCE", "", 256 << 10),
            sized("short", "bios/bios_CD_U.bin", "", 1000), sized("gb-in-games", "gb/gb_bios.bin", "", 256)];
        let bios = player_bios(&docs);
        assert_eq!(bios.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(), ["gb_bios.bin", "gbc_bios.bin", "gba_bios.bin", "bios_CD_E.bin", "syscard3.pce"]);
        assert!(scan(docs).is_empty(), "BIOS files never become games, also in a system's folder");
    }

    /// PC Engine CD games didn't start on Android (26.11.2026): `syscard3.pce` was copied under a name `BiosFiles.java` refused,
    /// and it belonged to `pcenginecd`, a system no player of ours plays, so neither view handed it to the PC Engine's games.
    /// The boot screen's Game Boy files were refused the same way. The test above checked our names, never the Java side's.
    /// Every BIOS we know: a system our own player plays (`android/cores.lock.json`) and a name and size the player keeps,
    /// or a system that goes to an emulator app.
    #[test]
    fn every_bios_we_know_is_one_the_player_keeps_for_a_system_it_plays() {
        let java = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/android/java/xyz/pocketui/app/BiosFiles.java")).unwrap();
        let to_an_app: [&str; 0] = [];
        for name in ["saturn_bios.bin", "sega_101.bin", "mpr-17933.bin", "dc_boot.bin", "dc_bios.bin", "dc_flash.bin", "gb_bios.bin", "gbc_bios.bin",
            "gba_bios.bin", "bios_CD_E.bin", "bios_cd_u.bin", "bios_CD_J.bin", "us_scd1_9210.bin", "EU_MCD1_9210.BIN", "jp_mcd1_9112.bin", "SYSCARD3.PCE", "syscard2.pce", "syscard1.pce", "gexpress.pce", "disksys.rom", "DISKSYS.ROM", "scph5501.bin", "SCPH1001.BIN"] {
            let (system, kept, size) = bios_file(name).unwrap_or_else(|| panic!("{name} is a BIOS"));
            if to_an_app.contains(&system) {
                assert!(crate::play_route::bundled_core(system).is_none(), "{system} plays in our player now: hand {name} over");
                continue;
            }
            assert!(crate::play_route::bundled_core(system).is_some(), "{name} is for {system}, a system no player of ours plays");
            let case = java.lines().find(|l| l.contains(&format!("\"{kept}\"")));
            if is_ps1_bios_name(&kept) {
                assert!(java.contains("scph[0-9]{3,5}[a-z]?") && kept == kept.to_ascii_lowercase(), "{kept}");
                continue;
            }
            let case = case.unwrap_or_else(|| panic!("BiosFiles.java refuses {kept}"));
            let java_size = case.split("return ").nth(1).map(|r| r.trim_end_matches(';').trim()).unwrap_or_default();
            let bytes = match java_size.split_once("<<") { Some((a, b)) => a.parse::<i64>().unwrap() << b.parse::<i64>().unwrap(), None => java_size.parse().unwrap() };
            assert_eq!(bytes, size, "{kept}: the same size on both sides");
        }
        assert_eq!(bios_file("SYSCARD3.PCE").map(|b| b.0), Some("pcenginecd"), "PC Engine CD uses its own bundled system");
        assert_eq!(bios_file("DISKSYS.ROM").map(|b| (b.0, b.1, b.2)), Some(("fds", "disksys.rom".into(), 8 << 10)));
    }

    /// A Sega CD BIOS under its common dump name wasn't one: only `bios_CD_{U,E,J}.bin` counted, and every test used those.
    #[test]
    fn a_sega_cd_bios_under_its_dump_name_is_handed_over_under_the_players_name_at_its_exact_size() {
        for (name, kept) in [("us_scd1_9210.bin", "bios_CD_U.bin"), ("eu_mcd1_9210.bin", "bios_CD_E.bin"), ("jp_mcd1_9112.bin", "bios_CD_J.bin")] {
            for name in [name.to_string(), name.to_ascii_uppercase()] {
                let given = |size| player_bios(&[sized("b", &format!("bios/{name}"), "", size)]).into_iter().map(|p| p.name).collect::<Vec<_>>();
                assert_eq!(given(131_072), [kept], "{name}");
                assert!(given(131_071).is_empty() && given(131_073).is_empty() && given(0).is_empty(), "{name}: another size is no BIOS");
                let found = player_bios(&[sized("b", &format!("bios/{name}"), "", 131_072)]);
                assert_eq!(bios_hint("segacd", &found, tempfile::tempdir().unwrap().path()), None, "{name}: no hint before the start");
                assert!(scan(vec![sized("b", &format!("segacd/{name}"), "", 131_072)]).is_empty(), "{name} is no game");
            }
        }
    }

    #[test]
    fn selected_sega_bios_files_are_normalised_and_wrong_sizes_do_not_count() {
        let docs = vec![sized("sat", "bios/SEGA_101.BIN", "", 512 << 10), sized("boot", "bios/dc/DC_BOOT.BIN", "", 2 << 20),
            sized("flash", "bios/dc_flash.bin", "", 128 << 10), sized("short", "bios/saturn_bios.bin", "", 2),
            sized("game", "saturn/Play.iso", "", 400 << 20)];
        let bios = player_bios(&docs);
        assert_eq!(bios.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(), ["sega_101.bin", "dc/dc_boot.bin", "dc/dc_flash.bin"]);
        assert_eq!(scan(docs).len(), 1, "BIOS files never become games");
        let kept = tempfile::tempdir().unwrap();
        assert_eq!(bios_hint("saturn", &bios, kept.path()), None);
        assert_eq!(bios_hint("dreamcast", &bios, kept.path()), None);
        assert_eq!(bios_hint("dreamcast", &bios[2..], kept.path()), Some(DREAMCAST_BIOS_MISSING), "Flash without boot still needs guidance");
        std::fs::create_dir(kept.path().join("dc")).unwrap();
        std::fs::write(kept.path().join("dc/dc_boot.bin"), vec![0; 2 << 20]).unwrap();
        assert_eq!(bios_hint("dreamcast", &[], kept.path()), None);
        std::fs::write(kept.path().join("saturn_bios.bin"), [0; 10]).unwrap();
        assert_eq!(bios_hint("saturn", &[], kept.path()), Some(SATURN_BIOS_MISSING), "An incomplete kept BIOS cannot unlock the start");
    }

    #[test]
    fn android_sega_discs_without_bios_have_a_clear_hint() {
        let kept = tempfile::tempdir().unwrap();
        for system in ["saturn", "dreamcast"] {
            let hint = bios_hint(system, &[], kept.path());
            assert!(hint.is_some_and(|s| s.contains("BIOS")), "{system}: a missing BIOS must be explained before the player starts");
        }
    }

    #[test]
    fn android_sega_discs_are_streamed_from_their_staged_files() {
        for system in ["saturn", "dreamcast"] {
            assert!(plays_from_its_file(system), "{system}: a full disc must not be loaded into memory");
        }
    }

    #[test]
    fn nested_sets_hide_dependencies_and_keep_missing_advice() {
        let games = scan(vec![
            doc("a", "roms/psx/RPG/Set.m3u", "Disc 1.cue\nDisc 2.chd"),
            doc("b", "roms/psx/RPG/Disc 1.cue", "FILE \"Track.bin\" BINARY"),
            doc("c", "roms/psx/RPG/Track.bin", ""),
            doc("d", "roms/psx/RPG/Disc 2.chd", ""),
        ]);
        assert_eq!(games.len(), 1);
        assert_eq!(games[0].profile, "psx");
        assert!(games[0].missing.is_empty());
        let games = scan(vec![doc("a", "psx/Set.m3u", "../../escape.chd\nmissing.cue")]);
        assert_eq!(games[0].missing.len(), 2);
    }
    #[test]
    fn a_repaired_disc_is_news_for_the_shelf_though_no_game_came() {
        let sheet = doc("a", "psx/Game.cue", "FILE \"Track.bin\" BINARY");
        let before = scan(vec![sheet.clone()]);
        assert_eq!(before[0].missing, ["Track.bin"]);
        let known = shelf_state(before.iter());
        let after = scan(vec![sheet.clone(), doc("b", "psx/Track.bin", "")]);
        assert_eq!(after.len(), 1);
        assert!(after[0].missing.is_empty());
        assert!(!same_shelf(&known, &after), "Play would stay blocked on the old list");
        assert!(same_shelf(&known, &before));
        assert!(same_shelf(&shelf_state(after.iter()), &after));
        // The other way round too: a track that went blocks Play instead of failing in the core.
        assert!(!same_shelf(&shelf_state(after.iter()), &before));
    }
    #[test]
    fn pico8_carts_and_dos_archives_are_listed_without_matching_cover_pngs() {
        let games = scan(vec![
            doc("a", "pico-8/Celeste.p8", ""),
            doc("b", "pico-8/Pico_Kart.p8.png", ""),
            doc("c", "Downloads/Micro.p8.png", ""),
            doc("d", "pico-8/cover.png", ""),
            doc("e", "gb/cover.png", ""),
            doc("f", "pc/Doom.zip", ""),
            doc("g", "dos/Commander.dosz", ""),
            doc("h", "neogeo/mslug.zip", ""),
        ]);
        let found: Vec<_> = games.iter().map(|g| (g.relative.as_str(), g.system_id, g.name.as_str(), g.profile)).collect();
        assert_eq!(found, [
            ("pico-8/Celeste.p8", "pico-8", "Celeste", "retroarch:fake08"),
            ("dos/Commander.dosz", "pc", "Commander", "retroarch:dosbox_pure"),
            ("pc/Doom.zip", "pc", "Doom", "retroarch:dosbox_pure"),
            ("Downloads/Micro.p8.png", "pico-8", "Micro", "retroarch:fake08"),
            ("neogeo/mslug.zip", "neogeo", "Mslug", "retroarch:fbneo"),
            ("pico-8/Pico_Kart.p8.png", "pico-8", "Pico Kart", "retroarch:fake08"),
        ]);
        assert!(plays_from_its_file("pc"));
        assert!(!shelf_type("png"), "plain cover images must never become shelf games");
    }

    #[test]
    fn xbox_discs_and_3ds_homebrew_are_on_the_shelf() {
        let games = scan(vec![doc("a", "roms/xbox/Top Game (USA).xiso.iso", ""), doc("b", "roms/3ds/Yahtzee3DS.3dsx", ""), doc("c", "Downloads/Other.3dsx", "")]);
        let got: Vec<_> = games.iter().map(|g| (g.relative.as_str(), g.system_id, g.profile)).collect();
        assert_eq!(got, [("Downloads/Other.3dsx", "3ds", "3ds"), ("roms/xbox/Top Game (USA).xiso.iso", "xbox", "xbox"), ("roms/3ds/Yahtzee3DS.3dsx", "3ds", "3ds")]);
        assert_eq!(games.iter().find(|g| g.system_id == "xbox").map(|g| g.name.as_str()), Some("Top Game"));
    }
    #[test]
    fn a_bios_folder_holds_no_games() {
        let games = scan(vec![doc("a", "roms/bios/syscard3.pce", ""), doc("b", "roms/pcengine/Game.pce", ""), doc("c", "Biosphere/Game.pce", "")]);
        let mut left: Vec<_> = games.iter().map(|g| g.relative.as_str()).collect();
        left.sort();
        assert_eq!(left, ["Biosphere/Game.pce", "roms/pcengine/Game.pce"]);
    }
    #[test]
    fn every_system_has_its_id_listed_and_takes_what_the_shelf_lists() {
        for id in SYSTEM_IDS {
            assert_eq!(system(id).map(|s| s.0), Some(id));
            assert!(!takes(id).is_empty(), "{id}");
            for ext in takes(id) {
                assert!(shelf_type(ext), "{id} takes .{ext}, which the shelf doesn't list");
            }
        }
    }
    /// Android lists a 7z in a cartridge system's folder as that system's game, as a zip (pocket-core unpacks both,
    /// `seven_zip`). Red before: a 7z was no shelf type.
    #[test]
    fn a_7z_in_a_system_folder_is_its_game_as_a_zip_is() {
        let games = scan(vec![doc("a", "gba/Pocket Demo (World).7z", ""), doc("b", "snes/Pocket Demo.zip", ""), doc("c", "Pocket Demo.7z", "")]);
        let mut found: Vec<_> = games.iter().map(|g| (g.relative.as_str(), g.system_id)).collect();
        found.sort();
        assert_eq!(found, [("gba/Pocket Demo (World).7z", "gba"), ("snes/Pocket Demo.zip", "snes")], "a 7z outside a system folder says no system");
        assert!(takes("gba").contains(&"7z"));
        for arcade in ["arcade", "fbneo", "mame", "neogeo", "cps1", "cps2", "cps3"] {
            assert_eq!(takes(arcade), &["zip"], "{arcade}: arcade sets stay zips");
        }
        assert_eq!(takes("nds"), &["nds", "zip"], "Nintendo DS takes .nds and .zip, never .7z (DSperate cannot open .7z)");
    }
    fn sized(id: &str, path: &str, sheet: &str, size: i64) -> Document {
        Document { size, ..doc(id, path, sheet) }
    }
    #[test]
    fn a_cue_game_brings_every_track_to_its_copy_once() {
        let games = scan(vec![
            sized("cue", "psx/Game/Game.cue", "FILE \"Game (Track 1).bin\" BINARY\n  TRACK 01 MODE2/2352\nFILE \"Game (Track 2).bin\" BINARY\n  TRACK 02 AUDIO\nFILE \"Game (Track 1).bin\" BINARY", 200),
            sized("t1", "psx/Game/Game (Track 1).bin", "", 300 << 20),
            sized("t2", "psx/Game/Game (Track 2).bin", "", 40 << 20),
            sized("other", "psx/Game/Readme.txt", "", 10),
        ]);
        assert_eq!(games.len(), 1, "the tracks are no games of their own");
        let names: Vec<_> = games[0].parts.iter().map(|p| (p.uri.rsplit('/').next().unwrap(), p.name.as_str())).collect();
        assert_eq!(names, [("t1", "Game (Track 1).bin"), ("t2", "Game (Track 2).bin")], "each track once, under the name the sheet gives it");
        // What the copy holds, sheet and tracks: the size a moment's mark is made with (`frozen::fingerprint`).
        assert_eq!(games[0].size, 200 + (300 << 20) + (40 << 20));
        assert!(plays_from_its_file(games[0].system_id), "a disc is played from its file, never loaded whole");
    }
    #[test]
    fn a_playlist_brings_its_discs_with_their_tracks_in_their_folders() {
        let games = scan(vec![
            sized("m3u", "psx/RPG/RPG.m3u", "Disc 1/RPG (Disc 1).cue\nDisc 2/RPG (Disc 2).chd", 60),
            sized("c1", "psx/RPG/Disc 1/RPG (Disc 1).cue", "FILE \"RPG (Disc 1).bin\" BINARY", 80),
            sized("b1", "psx/RPG/Disc 1/RPG (Disc 1).bin", "", 600 << 20),
            sized("d2", "psx/RPG/Disc 2/RPG (Disc 2).chd", "", 400 << 20),
        ]);
        assert_eq!(games.len(), 1);
        let names: Vec<_> = games[0].parts.iter().map(|p| p.name.as_str()).collect();
        assert_eq!(names, ["Disc 1/RPG (Disc 1).cue", "Disc 1/RPG (Disc 1).bin", "Disc 2/RPG (Disc 2).chd"]);
        assert_eq!(games[0].size, 60 + 80 + (600 << 20) + (400 << 20));
        // One unknown size: the whole is unknown, as the provider's -1 for one file.
        let games = scan(vec![sized("cue", "psx/G.cue", "FILE \"G.bin\" BINARY", 50), sized("bin", "psx/G.bin", "", -1)]);
        assert_eq!(games[0].size, -1);
    }
    #[test]
    fn a_track_named_in_other_letters_is_found_and_copied_under_the_sheets_name() {
        // A sheet written on Windows: its tracks' names in other letters than the files'. The core on the phone reads
        // the copy by the sheet's name, as the file on a case-blind card was found.
        let games = scan(vec![doc("cue", "psx/Game.cue", "FILE \"GAME.BIN\" BINARY"), doc("bin", "psx/game.bin", "")]);
        assert_eq!(games.len(), 1, "the track is no game of its own");
        assert!(games[0].missing.is_empty(), "{:?}", games[0].missing);
        assert_eq!(games[0].parts.len(), 1);
        assert_eq!(games[0].parts[0].name, "GAME.BIN");
        assert!(games[0].parts[0].uri.ends_with("/bin"));
    }
    #[test]
    fn a_cartridge_has_no_parts_and_its_own_size() {
        let games = scan(vec![sized("a", "gba/A.gba", "", 4 << 20), sized("b", "psx/Single.chd", "", 300 << 20), sized("c", "psx/Eboot.pbp", "", 200 << 20)]);
        assert!(games.iter().all(|g| g.parts.is_empty()));
        assert_eq!(games.iter().find(|g| g.system_id == "psx" && g.relative.ends_with(".pbp")).map(|g| g.size), Some(200 << 20), "a PS1 PBP in a psx folder is a PlayStation game");
    }
    #[test]
    fn a_track_beside_the_sheets_folder_is_copied_under_the_folder_that_holds_both() {
        let games = scan(vec![doc("cue", "psx/Game/Game.cue", "FILE \"../Shared.bin\" BINARY"), doc("bin", "psx/Shared.bin", "")]);
        let game = games.iter().find(|g| g.relative.ends_with(".cue")).unwrap();
        let names: Vec<(&str, &str)> = game.parts.iter().map(|p| (p.uri.rsplit('/').next().unwrap(), p.name.as_str())).collect();
        // The sheet first, with its folder: the copy starts from `Game/Game.cue` and finds `../Shared.bin` beside it.
        assert_eq!(names, [("cue", "Game/Game.cue"), ("bin", "Shared.bin")]);
        assert!(game.parts.iter().all(|p| !p.name.split('/').any(|s| s == ".." || s == "." || s.is_empty())), "{:?}", game.parts);
        // Two folders up, into another folder: the nearest folder that holds them all.
        let games = scan(vec![
            doc("m3u", "psx/RPG/Set/Game.m3u", "Disc 1/Game.cue"),
            doc("cue", "psx/RPG/Set/Disc 1/Game.cue", "FILE \"../../Tracks/01.bin\" BINARY"),
            doc("bin", "psx/RPG/Tracks/01.bin", ""),
        ]);
        let game = games.iter().find(|g| g.relative.ends_with(".m3u")).unwrap();
        let names: Vec<&str> = game.parts.iter().map(|p| p.name.as_str()).collect();
        assert_eq!(names, ["Set/Game.m3u", "Set/Disc 1/Game.cue", "Tracks/01.bin"]);
        // A sheet with everything in its own folder keeps the plain names, the sheet not among them.
        let games = scan(vec![doc("cue", "psx/Game/Game.cue", "FILE \"Game.bin\" BINARY"), doc("bin", "psx/Game/Game.bin", "")]);
        assert_eq!(games[0].parts.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(), ["Game.bin"]);
    }
    #[test]
    fn a_clonecd_game_brings_its_image_and_subchannel_also_behind_a_playlist() {
        let games = scan(vec![
            doc("ccd", "pcenginecd/Ys.ccd", "[CloneCD]"),
            doc("img", "pcenginecd/Ys.img", ""),
            doc("sub", "pcenginecd/Ys.sub", ""),
            doc("ccd2", "pcenginecd/Plain.ccd", "[CloneCD]"),
            doc("img2", "pcenginecd/plain.IMG", ""),
            doc("ccd3", "pcenginecd/Lost.ccd", "[CloneCD]"),
        ]);
        let of = |name: &str| games.iter().find(|g| g.relative.ends_with(name)).unwrap_or_else(|| panic!("{name}: {:?}", games.iter().map(|g| &g.relative).collect::<Vec<_>>()));
        assert_eq!(games.len(), 3, "the image and subchannel files are parts, not games");
        assert_eq!(of("Ys.ccd").parts.iter().map(|p| (p.uri.rsplit('/').next().unwrap(), p.name.as_str())).collect::<Vec<_>>(), [("img", "Ys.img"), ("sub", "Ys.sub")]);
        assert!(of("Ys.ccd").missing.is_empty());
        // A missing `.sub` is fine; a missing `.img` is said.
        assert_eq!(of("Plain.ccd").parts.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(), ["Plain.img"]);
        assert!(of("Plain.ccd").missing.is_empty());
        assert_eq!(of("Lost.ccd").missing, ["Lost.img"]);
        assert!(of("Lost.ccd").parts.is_empty());

        let games = scan(vec![
            doc("m3u", "pcenginecd/Set.m3u", "Disc 1/Game.ccd"),
            doc("ccd", "pcenginecd/Disc 1/Game.ccd", "[CloneCD]"),
            doc("img", "pcenginecd/Disc 1/Game.img", ""),
            doc("sub", "pcenginecd/Disc 1/Game.sub", ""),
        ]);
        assert_eq!(games.len(), 1);
        assert_eq!(games[0].parts.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(), ["Disc 1/Game.ccd", "Disc 1/Game.img", "Disc 1/Game.sub"]);
        // Game check names the image a `.ccd` lacks, as it does a cue's track.
        let files = sheet_files(&[doc("ccd", "pcenginecd/Lost.ccd", "[CloneCD]")]);
        assert_eq!(files, [("pcenginecd/Lost.ccd".to_string(), "Lost.img".to_string(), None)]);
    }
    #[test]
    fn a_playlist_names_the_track_its_disc_lacks() {
        let games = scan(vec![
            doc("m3u", "psx/Set.m3u", "Disc 1.cue\nDisc 2.cue"),
            doc("c1", "psx/Disc 1.cue", "FILE \"Track 1.bin\" BINARY"),
            doc("c2", "psx/Disc 2.cue", "FILE \"Track 2.bin\" BINARY"),
            doc("t2", "psx/Track 2.bin", ""),
        ]);
        assert_eq!(games.len(), 1, "{:?}", games.iter().map(|g| &g.relative).collect::<Vec<_>>());
        assert_eq!(games[0].missing, ["Track 1.bin"]);
    }
    #[test]
    fn a_playstation_bios_is_no_game_wherever_it_lies_and_is_found_for_the_player() {
        let documents = vec![
            sized("b1", "bios/SCPH5501.BIN", "", 524288),
            sized("b2", "psx/scph1001.bin", "", 524288),
            sized("b3", "psx/scph7001.bin", "", 1000),
            sized("g", "psx/Game.bin", "", 300 << 20),
            sized("s", "bios/sega_101.bin", "", 524288),
        ];
        let games = scan(documents.clone());
        let left: Vec<_> = games.iter().map(|g| g.relative.as_str()).collect();
        assert_eq!(left, ["psx/Game.bin"], "a BIOS by its name is no game, whatever its size");
        // Only one of a BIOS' size is taken for the player.
        let found: Vec<_> = ps1_bios(&documents).into_iter().map(|p| (p.name, p.uri.rsplit('/').next().unwrap().to_string())).collect();
        // Lower case, as the core looks for them first; another console's BIOS of the same size isn't taken.
        assert_eq!(found, [("scph5501.bin".to_string(), "b1".to_string()), ("scph1001.bin".to_string(), "b2".to_string())]);
        assert!(ps1_bios(&[sized("x", "psx/Game.bin", "", 524288)]).is_empty());
    }
    #[test]
    fn a_playstation_start_without_a_bios_says_so_and_with_one_says_nothing() {
        let kept = tempfile::tempdir().unwrap();
        assert_eq!(bios_hint("psx", &[], kept.path()), Some(PS1_BIOS_MISSING), "nothing found, nothing kept");
        assert_eq!(bios_hint("psx", &[], &kept.path().join("never made")), Some(PS1_BIOS_MISSING));
        let found = [Part { uri: "content://x/b".into(), name: "scph5501.bin".into() }];
        assert_eq!(bios_hint("psx", &found, kept.path()), None, "one among the folders is copied for this start");
        // A file of the wrong size, or another console's, isn't one.
        std::fs::write(kept.path().join("scph5501.bin"), [0u8; 1000]).unwrap();
        std::fs::write(kept.path().join("sega_101.bin"), vec![0u8; 512 << 10]).unwrap();
        assert_eq!(bios_hint("psx", &[], kept.path()), Some(PS1_BIOS_MISSING));
        std::fs::write(kept.path().join("scph5501.bin"), vec![0u8; 512 << 10]).unwrap();
        assert_eq!(bios_hint("psx", &[], kept.path()), None, "one kept from an earlier start still counts");
        assert_eq!(bios_hint("gba", &[], &kept.path().join("never made")), None);
        // Every language says it, and whole: Android shows a toast in two lines and cuts the rest, which was what to do
        // (seen on the Odin 2 Mini). About 35 letters a line there.
        assert!(PS1_BIOS_MISSING.chars().count() <= 72, "{}", PS1_BIOS_MISSING.chars().count());
        for table in [include_str!("../assets/i18n/de.tsv"), include_str!("../assets/i18n/es.tsv"), include_str!("../assets/i18n/pt.tsv"), include_str!("../assets/i18n/fr.tsv"), include_str!("../assets/i18n/it.tsv")] {
            let line = table.lines().find_map(|l| l.split_once('\t').filter(|(en, _)| *en == PS1_BIOS_MISSING)).map(|(_, t)| t);
            assert!(line.is_some_and(|t| t.chars().count() <= 72), "{line:?}");
        }
    }
    #[test]
    fn provider_identity_survives_rename_and_disambiguates_providers() {
        let a = scan(vec![doc("opaque-id", "sms/Game.sms", "")]);
        let b = scan(vec![doc("opaque-id", "mastersystem/Renamed.sms", "")]);
        assert_eq!(a[0].key, b[0].key);
        assert_ne!(a[0].name, b[0].name);
    }
    #[test]
    fn community_folder_names_for_wiiu_and_other_big_systems_scan_through_saf() {
        let cases = [
            ("Wii U", "Kart.wua", "wiiu"),
            ("wii-u", "World.wud", "wiiu"),
            ("wii_u", "Maker.wux", "wiiu"),
            ("Nintendo Wii U", "Home.wuhb", "wiiu"),
            ("Cemu", "Splatoon.wua", "wiiu"),
            ("PlayStation 2", "Racer.iso", "ps2"),
            ("Sony PlayStation 2", "Quest.chd", "ps2"),
            ("ps-2", "Arena.iso", "ps2"),
            ("GameCube", "Melee.rvz", "gamecube"),
            ("Nintendo GameCube", "Wind.iso", "gamecube"),
            ("GCN", "Prime.rvz", "gamecube"),
            ("Nintendo Wii", "Galaxy.rvz", "wii"),
            ("wii", "Galaxy.rvz", "wii"),
            ("wii", "Island.wbfs", "wii"),
            ("wii", "Channel.wad", "wii"),
            ("GameCube", "Island.gcz", "gamecube"),
            ("Wii", "Island.ciso", "wii"),
            ("Nintendo 3DS", "Link.3ds", "3ds"),
            ("n3ds", "Kart7.cci", "3ds"),
            ("New Nintendo 3DS", "Homebrew.3dsx", "3ds"),
            ("Microsoft Xbox", "Halo.iso", "xbox"),
            ("OG Xbox", "Jet.iso", "xbox"),
        ];
        for (i, (folder, file, expected)) in cases.iter().enumerate() {
            assert_eq!(system(folder).map(|s| s.0), Some(*expected), "system({folder})");
            let sub = scan(vec![doc(&format!("sub-{i}"), &format!("ROMs/{folder}/{file}"), "")]);
            assert_eq!(sub.len(), 1, "subfolder ROMs/{folder}/{file}");
            assert_eq!(sub[0].system_id, *expected, "subfolder ROMs/{folder}/{file}");
            let mut picked = doc(&format!("root-{i}"), file, "");
            picked.root_name = (*folder).into();
            let direct = scan(vec![picked]);
            assert_eq!(direct.len(), 1, "picked root {folder}/{file}");
            assert_eq!(direct[0].system_id, *expected, "picked root {folder}/{file}");
        }
    }

    #[test]
    fn pcenginecd_fds_and_sega32x_scan_stream_and_check_bios_on_android() {
        assert!(plays_from_its_file("pcenginecd"), "PC Engine CD discs must stream from disk rather than hit the 512 MiB cartridge cap");
        assert!(!plays_from_its_file("sega32x"));
        assert!(!plays_from_its_file("fds"));

        // Community folder names and multi-disc .m3u for PC Engine CD.
        let pce_m3u = scan(vec![
            sized("m3u", "tg-cd/Set.m3u", "Disc 1.chd\nDisc 2.chd", 32),
            sized("d1", "tg-cd/Disc 1.chd", "", 350 << 20),
            sized("d2", "tg-cd/Disc 2.chd", "", 360 << 20),
        ]);
        assert_eq!(pce_m3u.len(), 1);
        assert_eq!(pce_m3u[0].system_id, "pcenginecd");
        assert_eq!(pce_m3u[0].parts.len(), 2);

        for (folder, file, expected) in [
            ("32x", "Doom.32x", "sega32x"),
            ("sega32x", "Chaotix.md", "sega32x"),
            ("pcecd", "Rondo.chd", "pcenginecd"),
            ("tg16cd", "Lords.cue", "pcenginecd"),
            ("fds", "Zelda.fds", "fds"),
        ] {
            let found = scan(vec![doc("g", &format!("{folder}/{file}"), "")]);
            assert_eq!(found.len(), 1, "{folder}/{file}");
            assert_eq!(found[0].system_id, expected, "{folder}/{file}");
        }

        // BIOS hints for PC Engine CD (syscard3.pce) and FDS (disksys.rom) require exact lengths.
        let kept = tempfile::tempdir().unwrap();
        assert_eq!(bios_hint("pcenginecd", &[], kept.path()), Some(PCECD_BIOS_MISSING));
        assert_eq!(bios_hint("fds", &[], kept.path()), Some(FDS_BIOS_MISSING));
        assert_eq!(bios_hint("sega32x", &[], kept.path()), None);

        std::fs::write(kept.path().join("syscard3.pce"), vec![0u8; 64]).unwrap();
        std::fs::write(kept.path().join("disksys.rom"), vec![0u8; 64]).unwrap();
        assert_eq!(bios_hint("pcenginecd", &[], kept.path()), Some(PCECD_BIOS_MISSING), "wrong-size syscard3.pce must not count");
        assert_eq!(bios_hint("fds", &[], kept.path()), Some(FDS_BIOS_MISSING), "wrong-size disksys.rom must not count");

        std::fs::write(kept.path().join("syscard3.pce"), vec![0u8; 256 << 10]).unwrap();
        std::fs::write(kept.path().join("disksys.rom"), vec![0u8; 8 << 10]).unwrap();
        assert_eq!(bios_hint("pcenginecd", &[], kept.path()), None);
        assert_eq!(bios_hint("fds", &[], kept.path()), None);

        // Among granted folders (not yet copied to kept): clears the hint too, and disksys.rom never becomes a game.
        let docs = vec![
            sized("b1", "bios/SYSCARD3.PCE", "", 256 << 10),
            sized("b2", "bios/DISKSYS.ROM", "", 8 << 10),
            sized("b3", "fds/disksys.rom", "", 8 << 10),
        ];
        let found_bios = player_bios(&docs);
        assert!(scan(docs).is_empty(), "BIOS files never appear as games");
        let empty = tempfile::tempdir().unwrap();
        assert_eq!(bios_hint("pcenginecd", &found_bios, empty.path()), None);
        assert_eq!(bios_hint("fds", &found_bios, empty.path()), None);
    }

    #[test]
    fn segacd_discs_stream_from_file_stage_cue_sets_and_check_bios() {
        assert!(plays_from_its_file("segacd"), "Sega CD discs must bypass the 512 MiB cartridge limit");
        let cue = "FILE \"Sonic CD (Track 01).bin\" BINARY\n  TRACK 01 MODE1/2352\n    INDEX 01 00:00:00\nFILE \"Sonic CD (Track 02).bin\" BINARY\n  TRACK 02 AUDIO\n    INDEX 01 00:00:00\n";
        let docs = vec![
            sized("c1", "segacd/Sonic CD/Sonic CD.cue", cue, 180),
            sized("t1", "segacd/Sonic CD/Sonic CD (Track 01).bin", "", 400 << 20),
            sized("t2", "segacd/Sonic CD/Sonic CD (Track 02).bin", "", 220 << 20),
            sized("d1", "megacd/Lunar.chd", "", 350 << 20),
            sized("d2", "megacdjp/Silpheed.iso", "", 300 << 20),
        ];
        let games = scan(docs);
        assert_eq!(games.len(), 3, "cue+bin collapses to one game, plus megacd CHD and megacdjp ISO: {:?}", games.iter().map(|g| &g.name).collect::<Vec<_>>());
        assert!(games.iter().all(|g| g.system_id == "segacd"));
        let sonic = games.iter().find(|g| g.name == "Sonic CD").expect("Sonic CD cue game");
        assert_eq!(sonic.parts.len(), 2, "both .bin tracks must be staged alongside the .cue sheet");

        let kept = tempfile::tempdir().unwrap();
        assert_eq!(bios_hint("segacd", &[], kept.path()), Some(SEGACD_BIOS_MISSING));
        std::fs::write(kept.path().join("bios_CD_U.bin"), vec![0u8; 64]).unwrap();
        assert_eq!(bios_hint("segacd", &[], kept.path()), Some(SEGACD_BIOS_MISSING), "wrong-size Sega CD BIOS must not count");
        std::fs::write(kept.path().join("bios_CD_U.bin"), vec![0u8; 128 << 10]).unwrap();
        assert_eq!(bios_hint("segacd", &[], kept.path()), None);

        let granted = player_bios(&[sized("b", "bios/bios_cd_j.bin", "", 128 << 10)]);
        assert_eq!(granted.len(), 1);
        assert_eq!(granted[0].name, "bios_CD_J.bin");
        let empty = tempfile::tempdir().unwrap();
        assert_eq!(bios_hint("segacd", &granted, empty.path()), None);
    }
}
