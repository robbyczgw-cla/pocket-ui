//! The files behind "the case knows where you are" (`case_knows` reads the bytes): which battery save belongs to a game,
//! which ROM it is, a thread that answers in the background, and the line in the interface's language.
//!
//! **On demand.** Nothing is read until the shelf, a box or a start asks for a game ([`Reader::request`]), and then on a
//! thread of the lowest CPU and I/O priority that waits while a game runs. The painter never waits: it shows the line
//! once the answer is there, and nothing until then.
//!
//! **Cached by file time.** The ROM's checksum comes from the identify cache (`rom_id`, `identify/checksums.tsv`) when
//! it has the file at its size and time, else this thread works it out once, only for a file of a size one of the
//! releases has (`case_knows::worth_checking`). Those answers and what the reads of a several-file save remember
//! (`case_knows::Memory`) are kept in `<data>/identify/case-knows.tsv`. The save is read again only when its size or
//! time changed: a few KiB, under a millisecond.
//!
//! **Which save.** The newest of: pocket-core's own folder on the TrimUI Brick (`POCKET_CORE_SAVE_DIR/<system>`), the
//! player's `saves/<key>/` in Android's handheld view (beside `states/<key>/`, `slots::base`), and `<game>.srm` or
//! `<game>.sav` (DeSmuME's `<game>.dsv`) beside the game (RetroArch, pocket-core and standalone emulators on ROCKNIX).
//! An N64 game's may be in one file per chip in each of these places ([`N64_SAVES`]).

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex};

use crate::case_knows::{self, Memory, Progress, Release};
use crate::case_knows_art::{self, Art, Places};
use crate::case_knows_card::ProgressCard;

/// Bigger battery saves than this are none of the games read (DS flash is 512 KiB; DeSmuME's `.dsv` adds a footer, a
/// GBA emulator may add a clock).
const MAX_SAVE: u64 = 1 << 20;

/// The cache's file, beside the identify cache.
fn cache_path(data_dir: &Path) -> PathBuf {
    data_dir.join("identify").join("case-knows.tsv")
}

/// Where each ROM's pictures are (`case_knows_art::Places`): `size  mtime  places|-  path`.
fn art_path(data_dir: &Path) -> PathBuf {
    data_dir.join("identify").join("case-knows-art.tsv")
}

/// How an N64 game's save may end: mupen64plus's combined file, and one per chip (EEPROM, SRAM, flash) as other emulators
/// and cartridge readers write them; on a card that tells them apart, in capitals too.
const N64_SAVES: [&str; 8] = ["srm", "SRM", "eep", "EEP", "sra", "SRA", "fla", "FLA"];

/// Every N64 save of the game `stem` in `dir`.
fn add_n64_saves(out: &mut Vec<PathBuf>, dir: &Path, stem: &str) {
    out.extend(N64_SAVES.iter().map(|ext| dir.join(format!("{stem}.{ext}"))));
}

/// Where the save of `rom` may be, in the order they are looked at (using `patches` for isolated soft-patch saves).
pub fn save_places_for(system: &str, rom: &Path, patches: &[PathBuf]) -> Vec<PathBuf> {
    let core_saves = if cfg!(feature = "brick") { std::env::var_os("POCKET_CORE_SAVE_DIR").map(PathBuf::from) } else { None };
    save_places_in(system, rom, patches, core_saves.as_deref(), |system| crate::slots::base_at(system, rom))
}

/// [`save_places_for`] with pocket-core's folder of saves, if it has one, and where the game's states are. The folders may
/// be one and the same (saves kept beside the games): each file is there once, at its first place.
fn save_places_in(system: &str, rom: &Path, patches: &[PathBuf], core_saves: Option<&Path>, states_base: impl Fn(&str) -> PathBuf) -> Vec<PathBuf> {
    let system = crate::region_pairs::own_system(system, rom);
    if rom.file_stem().and_then(|s| s.to_str()).is_none() {
        return Vec::new();
    }
    let stem = crate::softpatch::save_stem(rom, patches);
    let is_ps1 = matches!(system, "psx" | "ps1" | "playstation");
    let is_n64 = system == "n64";
    let mut out = Vec::new();
    if let Some(dir) = core_saves {
        let directory = dir.join(system);
        if system == "nds" {
            out.push(directory.join(format!("{stem}.sav")));
        }
        out.push(directory.join(format!("{stem}.srm")));
        if is_ps1 {
            for ext in ["mcr", "mcd"] {
                out.push(directory.join(format!("{stem}.{ext}")));
            }
            out.push(directory.join(format!("{stem}_1.mcd")));
        }
        if is_n64 {
            add_n64_saves(&mut out, &directory, &stem);
        }
    }
    // Android's handheld view: `<player>/states/<key>/<stem>` has its battery save in `<player>/saves/<key>/`.
    let base = states_base(system);
    if let (Some(key), Some(states)) = (base.parent(), base.parent().and_then(Path::parent)) {
        if states.file_name().is_some_and(|n| n == "states") {
            if let (Some(player), Some(key)) = (states.parent(), key.file_name()) {
                let saves_dir = player.join("saves").join(key);
                out.push(saves_dir.join(format!("{stem}.srm")));
                if is_ps1 {
                    for ext in ["mcr", "mcd"] {
                        out.push(saves_dir.join(format!("{stem}.{ext}")));
                    }
                    out.push(saves_dir.join(format!("{stem}_1.mcd")));
                }
                if is_n64 {
                    add_n64_saves(&mut out, &saves_dir, &stem);
                }
            }
        }
    }
    if let Some(dir) = rom.parent() {
        for ext in ["srm", "sav", "eep", "dsv", "SRM", "SAV", "DSV"] {
            out.push(dir.join(format!("{stem}.{ext}")));
        }
        if is_ps1 {
            for ext in ["mcr", "mcd", "MCR", "MCD"] {
                out.push(dir.join(format!("{stem}.{ext}")));
            }
            out.push(dir.join(format!("{stem}_1.mcd")));
        }
        if is_n64 {
            add_n64_saves(&mut out, dir, &stem);
        }
    }
    let mut seen = std::collections::HashSet::new();
    out.retain(|path| seen.insert(path.clone()));
    out
}

/// Where the save of `rom` may be, in the order they are looked at.
pub fn save_places(system: &str, rom: &Path) -> Vec<PathBuf> {
    save_places_for(system, rom, &[])
}

/// The newest save of `rom` that is there, with its size and time.
pub fn save_of(system: &str, rom: &Path) -> Option<(PathBuf, (u64, u64))> {
    save_places(system, rom).into_iter().filter_map(|p| Some((stamp(&p)?, p))).max_by_key(|(at, _)| at.1).map(|(at, p)| (p, at))
}

fn save_of_for(data_dir: &Path, system: &str, rom: &Path) -> Option<(PathBuf, (u64, u64))> {
    let patches = crate::softpatch::active_patches(data_dir, rom);
    save_places_for(system, rom, &patches).into_iter().filter_map(|p| Some((stamp(&p)?, p))).max_by_key(|(at, _)| at.1).map(|(at, p)| (p, at))
}

/// Header line in `case-knows.tsv` tagging the release table signature that produced negative `-` entries.
const RELEASES_HEADER: &str = "# releases\t";

fn stamp(path: &Path) -> Option<(u64, u64)> {
    let m = crate::background_io::metadata(path).ok()?;
    crate::background_io::metadata_stamp(&m)
}

fn is_disc_sheet(path: &Path) -> bool {
    path.extension().is_some_and(|e| e.eq_ignore_ascii_case("cue") || e.eq_ignore_ascii_case("m3u"))
}

fn combine_sheet_stamp(sheet: (u64, u64), track: (u64, u64)) -> (u64, u64) {
    let mut h = 0xCBF2_9CE4_8422_2325u64;
    for part in [sheet.0, sheet.1, track.0, track.1] {
        for b in part.to_le_bytes() {
            h ^= b as u64;
            h = h.wrapping_mul(0x0000_0100_0000_01B3);
        }
    }
    (track.0, h)
}

fn rom_stamp(rom: &Path) -> Option<(u64, u64)> {
    let sheet_at = stamp(rom)?;
    if !is_disc_sheet(rom) {
        return Some(sheet_at);
    }
    let stop = || crate::background_io::paused();
    let resolved = crate::disc_serial::resolve_for(crate::disc_serial::Family::PlayStation, rom, &stop).ok().flatten();
    let track_at = resolved.as_ref().and_then(|r| crate::background_io::metadata_stamp(r.metadata())).unwrap_or((0, 0));
    Some(combine_sheet_stamp(sheet_at, track_at))
}

/// What is known of one ROM: its stamp, the release (None: not one read), what the save's reads remember.
#[derive(Clone, Debug, Default, PartialEq)]
struct Known {
    rom: (u64, u64),
    release: Option<u32>,
    memory: Memory,
}

/// The thread's state: answers by ROM and the last read of each save.
#[derive(Default)]
pub struct Reading {
    data_dir: PathBuf,
    known: HashMap<PathBuf, Known>,
    /// The identify cache, loaded at the first ROM it may know.
    identify: Option<crate::rom_id::Cache>,
    /// The PlayStation disc serial cache, loaded at the first PS1 disc it may know.
    discs: Option<crate::disc_serial::Cache>,
    /// The last answer per ROM, keyed by its release identity and the save's path and stamp.
    read: HashMap<PathBuf, (((case_knows::Kind, u32), PathBuf, (u64, u64)), (Option<Progress>, Option<Arc<ProgressCard>>))>,
    dirty: bool,
    /// Where each ROM's pictures are, by its stamp, as the cache line has it (`Places::line`, `GbPlaces::line`, or `zelda <sheet> <palette>`);
    /// None: looked, none there.
    places: HashMap<PathBuf, ((u64, u64), Option<String>)>,
    places_dirty: bool,
    /// Never read a ROM through for its checksum (the album's camera while a game runs: only what the caches know).
    pub no_hashing: bool,
}

impl Reading {
    pub fn new(data_dir: &Path) -> Reading {
        let text = crate::background_io::read_to_string(cache_path(data_dir)).unwrap_or_default();
        let current_sig = case_knows::releases_signature();
        let file_sig = text
            .lines()
            .find_map(|l| l.strip_prefix(RELEASES_HEADER))
            .and_then(|hex| u64::from_str_radix(hex.trim(), 16).ok());
        let negatives_valid = file_sig == Some(current_sig);
        let mut dropped_negatives = false;
        let known = text
            .lines()
            .filter(|l| !l.starts_with('#'))
            .filter_map(|l| {
                let f: Vec<&str> = l.splitn(6, '\t').collect();
                let [size, mtime, crc, current, prints, path] = f[..] else { return None };
                let release = u32::from_str_radix(crc, 16).ok();
                if release.is_none() && !negatives_valid {
                    dropped_negatives = true;
                    return None;
                }
                let current = current.parse().ok();
                let prints = prints.split(',').filter(|p| !p.is_empty()).filter_map(|p| u32::from_str_radix(p, 16).ok()).collect();
                Some((PathBuf::from(path), Known { rom: (size.parse().ok()?, mtime.parse().ok()?), release, memory: Memory { prints, current } }))
            })
            .collect();
        let text = crate::background_io::read_to_string(art_path(data_dir)).unwrap_or_default();
        let places = text
            .lines()
            .filter_map(|l| {
                let f: Vec<&str> = l.splitn(4, '\t').collect();
                let [size, mtime, places, path] = f[..] else { return None };
                Some((PathBuf::from(path), ((size.parse().ok()?, mtime.parse().ok()?), (places != "-").then(|| places.to_string()))))
            })
            .collect();
        Reading { data_dir: data_dir.to_path_buf(), known, places, dirty: dropped_negatives, ..Default::default() }
    }

    /// Writes the caches when something changed (`fsutil::write_atomic`).
    pub fn keep(&mut self) {
        if self.places_dirty {
            let mut lines: Vec<String> = self
                .places
                .iter()
                .map(|(p, (at, pl))| format!("{}\t{}\t{}\t{}\n", at.0, at.1, pl.as_deref().unwrap_or("-"), p.display()))
                .collect();
            lines.sort();
            let path = art_path(&self.data_dir);
            if path.parent().is_some_and(|d| std::fs::create_dir_all(d).is_ok()) && crate::fsutil::write_atomic(&path, lines.concat().as_bytes()).is_ok() {
                self.places_dirty = false;
            }
        }
        if !self.dirty {
            return;
        }
        let mut lines: Vec<String> = self
            .known
            .iter()
            .map(|(p, k)| {
                let prints: Vec<String> = k.memory.prints.iter().map(|x| format!("{x:x}")).collect();
                let crc = k.release.map_or("-".to_string(), |c| format!("{c:08X}"));
                let current = k.memory.current.map_or("-".to_string(), |c| c.to_string());
                format!("{}\t{}\t{}\t{}\t{}\t{}\n", k.rom.0, k.rom.1, crc, current, prints.join(","), p.display())
            })
            .collect();
        lines.sort();
        let mut out = format!("{RELEASES_HEADER}{:016X}\n", case_knows::releases_signature());
        for line in lines {
            out.push_str(&line);
        }
        let path = cache_path(&self.data_dir);
        if path.parent().is_some_and(|d| std::fs::create_dir_all(d).is_ok()) && crate::fsutil::write_atomic(&path, out.as_bytes()).is_ok() {
            self.dirty = false;
        }
    }

    fn record_known(&mut self, rom: &Path, at: (u64, u64), release: Option<&'static Release>) {
        let crc = release.map(|r| r.crc);
        let same_release = self.known.get(rom).is_some_and(|prev| prev.release.is_some() && prev.release == crc);
        let memory = if same_release {
            self.known.get(rom).map(|prev| prev.memory.clone()).unwrap_or_default()
        } else {
            self.read.remove(rom);
            Memory::default()
        };
        self.known.insert(rom.to_path_buf(), Known { rom: at, release: crc, memory });
        self.dirty = true;
    }

    /// The release `rom` is, by its checksum: the identify cache's, else worked out here (and kept).
    fn release(&mut self, system: &str, rom: &Path) -> Option<&'static Release> {
        let is_ps1 = matches!(system, "psx" | "ps1" | "playstation");
        let is_sheet = is_ps1 && is_disc_sheet(rom);
        let sheet_at = stamp(rom)?;
        let stop = || crate::background_io::paused();
        let mut resolved = if is_sheet {
            let r = crate::disc_serial::resolve_for(crate::disc_serial::Family::PlayStation, rom, &stop).ok().flatten();
            crate::background_io::check().ok()?;
            r
        } else {
            None
        };
        let at = if is_sheet {
            let track_at = resolved.as_ref().and_then(|r| crate::background_io::metadata_stamp(r.metadata())).unwrap_or((0, 0));
            combine_sheet_stamp(sheet_at, track_at)
        } else {
            sheet_at
        };
        if let Some(k) = self.known.get(rom).filter(|k| k.rom == at) {
            return k.release.and_then(|crc| case_knows::release(crc, None));
        }
        // A DS game by the game code in its header: 512 bytes, never the whole ROM (`case_knows::ds_key`).
        if rom.extension().is_some_and(|e| e.eq_ignore_ascii_case("nds")) {
            let mut header = vec![0u8; 0x200];
            let read = crate::background_io::open(rom).and_then(|mut f| std::io::Read::read_exact(&mut f, &mut header));
            let release = read.ok().and_then(|_| case_knows::ds_key(&header)).and_then(|k| case_knows::release(k, None));
            crate::background_io::check().ok()?;
            self.record_known(rom, at, release);
            return release;
        }
        // A PlayStation 1 disc by its disc serial (`disc_serial` + `case_knows::ps1_key`), never hashing the whole disc.
        if is_ps1 {
            if self.discs.is_none() {
                let cache = crate::disc_serial::Cache::load(&self.data_dir);
                crate::background_io::check().ok()?;
                self.discs = Some(cache);
            }
            if !is_sheet {
                resolved = crate::disc_serial::resolve_for(crate::disc_serial::Family::PlayStation, rom, &stop).ok().flatten();
                crate::background_io::check().ok()?;
            }
            let cached = match &resolved {
                Some(res) => self.discs.as_ref().and_then(|c| c.serial_for_meta(rom, res.metadata())),
                None => self.discs.as_ref().and_then(|c| c.serial(rom, rom)),
            };
            let serial = match cached {
                Some(s) => s,
                None if self.no_hashing => return None,
                None => match resolved {
                    Some(res) => crate::disc_serial::serial_from_resolved(crate::disc_serial::Family::PlayStation, res, &stop).ok().flatten(),
                    None => crate::disc_serial::serial_for(system, rom, &stop).ok().flatten(),
                },
            };
            crate::background_io::check().ok()?;
            let release = serial.as_deref().and_then(case_knows::ps1_key).and_then(|k| case_knows::release(k, None));
            self.record_known(rom, at, release);
            return release;
        }
        // The identify cache's sum first (it has read the file already); else read it through here, only when its size
        // is one of a release's.
        let zip = crate::archive::archive_type(rom).is_some();
        if self.identify.is_none() {
            let cache = crate::rom_id::Cache::load(&self.data_dir);
            crate::background_io::check().ok()?;
            self.identify = Some(cache);
        }
        let identify = self.identify.as_ref()?;
        let sums = match identify.sums_of(rom, at) {
            Some(sums) => sums,
            None if self.no_hashing => return None,
            None if case_knows::worth_checking(system, at.0, zip) => crate::rom_id::checksums(system, rom).ok()?,
            None => None,
        };
        crate::background_io::check().ok()?;
        let release = sums.and_then(|s| case_knows::release(s.crc, s.alt));
        self.record_known(rom, at, release);
        release
    }

    /// Whether answering for `rom` reads no more than its save and a few hundred bytes of it: the ROM and where its
    /// pictures are (if it has any) are known at its size and time.
    pub fn cheap(&self, rom: &Path) -> bool {
        let at = rom_stamp(rom);
        let known = self.known.get(rom).filter(|k| Some(k.rom) == at);
        let pictures = known.and_then(|k| k.release).and_then(|c| case_knows::release(c, None)).is_some_and(|r| case_knows_art::has_pictures(r.kind));
        known.is_some() && (!pictures || self.places.get(rom).is_some_and(|(s, _)| Some(*s) == at))
    }

    /// The pictures for `progress` of `rom` from the player's own ROM (`case_knows_art`): the places found once (the ROM
    /// read through) and kept; None for a game without pictures or a ROM where they aren't found.
    pub fn art(&mut self, rom: &Path, progress: &Progress) -> Option<Art> {
        let at = stamp(rom)?;
        let release = self.known.get(rom).filter(|k| k.rom == at).and_then(|k| k.release).and_then(|c| case_knows::release(c, None))?;
        if !case_knows_art::has_pictures(release.kind) {
            return None;
        }
        // A SNES file may start with a 512-byte copier header; the places are counted without it.
        let header = if release.kind == case_knows::Kind::LinkToThePast && at.0 % 1024 == 512 { 512u64 } else { 0 };
        let places = match self.places.get(rom).filter(|(s, _)| *s == at) {
            Some((_, p)) => p.clone(),
            None => {
                let found = if case_knows_art::is_ds(release.kind) {
                    // A DS ROM is 64 to 512 MiB: only its header, file tables and the parts that hold the icons are read.
                    case_knows_art::find_nds(rom, release.kind).map(|p| p.line())
                } else {
                    let bytes = crate::background_io::read(rom).ok()?;
                    let bytes = &bytes[header as usize..];
                    match release.kind {
                        case_knows::Kind::LinkToThePast => case_knows_art::find_zelda(bytes).map(|(s, p)| format!("zelda {s:x} {p:x}")),
                        case_knows::Kind::GoldSilver | case_knows::Kind::Crystal => case_knows_art::find_gb(bytes).map(|p| p.line()),
                        kind => case_knows_art::find(bytes, kind).map(|p| p.line()),
                    }
                };
                crate::background_io::check().ok()?;
                self.places.insert(rom.to_path_buf(), (at, found.clone()));
                self.places_dirty = true;
                found
            }
        }?;
        let art = match progress {
            Progress::Pokemon { art: team, .. } if places.starts_with("nds ") => Some(case_knows_art::nds_art(rom, &case_knows_art::NdsPlaces::parse(&places)?, team)),
            Progress::Pokemon { art: team, .. } if places.starts_with("gb ") => Some(case_knows_art::gb_art(rom, &case_knows_art::GbPlaces::parse(&places)?, team)),
            Progress::Pokemon { art: team, .. } => Some(case_knows_art::art(rom, &Places::parse(&places)?, team)),
            Progress::Quest { .. } => {
                let f: Vec<u32> = places.strip_prefix("zelda ")?.split(' ').filter_map(|x| u32::from_str_radix(x, 16).ok()).collect();
                let [sheet, palette] = f[..] else { return None };
                case_knows_art::zelda_art(rom, (sheet, palette), header, progress)
            }
            _ => None,
        };
        art.filter(|a| !a.team.is_empty() || !a.badges.is_empty())
    }

    /// The release `rom` is, only when it is one whose reading was checked against the game (`Release::verified`).
    pub fn verified_release(&mut self, system: &str, rom: &Path) -> Option<&'static Release> {
        self.release(system, rom).filter(|r| r.verified())
    }

    /// What the reads of `rom`'s save remember (several files: which was played), for a read of other bytes of it.
    pub fn memory(&self, rom: &Path) -> Option<Memory> {
        self.known.get(rom).map(|k| k.memory.clone())
    }

    /// Where the player is in `rom`, from its battery save; None when it isn't a game read, has no save, or the save
    /// says nothing for sure.
    pub fn progress(&mut self, system: &str, rom: &Path) -> Option<Progress> {
        self.progress_with_card(system, rom).0
    }

    /// Reads both the compact [`Progress`] line and the structured [`ProgressCard`] for `rom`.
    pub fn progress_with_card(&mut self, system: &str, rom: &Path) -> (Option<Progress>, Option<Arc<ProgressCard>>) {
        let Some((save, _)) = save_of_for(&self.data_dir, system, rom) else {
            return (None, None);
        };
        self.progress_from_save_with_card(system, rom, &save)
    }

    /// A host with document-backed ROMs can name the battery save directly. ROM verification and the
    /// parser are the same as for the shelf's ordinary filesystem reader.
    pub fn progress_from_save(&mut self, system: &str, rom: &Path, save: &Path) -> Option<Progress> {
        self.progress_from_save_with_card(system, rom, save).0
    }

    /// Reads both [`Progress`] and [`ProgressCard`] from an explicit battery save path.
    pub fn progress_from_save_with_card(&mut self, system: &str, rom: &Path, save: &Path) -> (Option<Progress>, Option<Arc<ProgressCard>>) {
        // Only what was checked against the games themselves (`Release::verified`).
        let Some(release) = self.release(system, rom).filter(|r| r.verified()) else {
            return (None, None);
        };
        let release_id = (release.kind, release.crc);
        let Some(at) = stamp(save) else {
            return (None, None);
        };
        let save = save.to_path_buf();
        if let Some((seen, answer)) = self.read.get(rom) {
            if *seen == (release_id, save.clone(), at) {
                return answer.clone();
            }
        }
        if at.0 > MAX_SAVE {
            self.read.insert(rom.to_path_buf(), ((release_id, save, at), (None, None)));
            return (None, None);
        }
        let Ok(Some((handle_at, bytes))) = crate::background_io::read_regular_bounded(&save, MAX_SAVE) else {
            return (None, None);
        };
        if handle_at != at {
            if let Some((seen, answer)) = self.read.get(rom) {
                if *seen == (release_id, save.clone(), handle_at) {
                    return answer.clone();
                }
            }
        }
        let before = self.known.get(rom).map(|k| k.memory.clone());
        let (answer, card, memory) = case_knows::read_with_card(release, &bytes, before.as_ref());
        let card = card.map(Arc::new);
        if let Some(k) = self.known.get_mut(rom) {
            if k.memory != memory {
                k.memory = memory;
                self.dirty = true;
            }
        }
        self.read.insert(rom.to_path_buf(), ((release_id, save, handle_at), (answer.clone(), card.clone())));
        (answer, card)
    }
}

/// One game asked about: (system id, ROM).
pub type Ask = (String, PathBuf);

#[derive(Default)]
struct ReaderQueue {
    waiting: Vec<Ask>,
    closed: bool,
    #[cfg(test)]
    pause_waits: usize,
}

/// The thread, started at the first request.
pub struct Reader {
    queue: Arc<(Mutex<ReaderQueue>, Condvar)>,
}

impl Drop for Reader {
    fn drop(&mut self) {
        let (lock, cv) = &*self.queue;
        if let Ok(mut q) = lock.lock() {
            q.closed = true;
            cv.notify_all();
        }
    }
}

impl Reader {
    /// `done` runs on the thread for every answer. Requests made while a game runs wait until it is over.
    pub fn start(data_dir: PathBuf, done: impl Fn(Ask, Option<Progress>, Option<Arc<ProgressCard>>, Option<Art>) + Send + 'static) -> Reader {
        let queue: Arc<(Mutex<ReaderQueue>, Condvar)> = Arc::default();
        let worker = queue.clone();
        let _ = std::thread::Builder::new().name("case-knows".into()).spawn(move || {
            #[cfg(target_os = "linux")]
            crate::web::lower_priority();
            let _unpause = crate::background_io::on_unpause({
                let worker = worker.clone();
                move || {
                    let (lock, cv) = &*worker;
                    let _g = lock.lock();
                    cv.notify_all();
                }
            });
            let mut reading: Option<Reading> = None;
            loop {
                let ask = {
                    let (lock, cv) = &*worker;
                    let mut q = lock.lock().unwrap_or_else(|e| e.into_inner());
                    loop {
                        if q.closed {
                            return;
                        }
                        if crate::background_io::paused() {
                            #[cfg(test)]
                            {
                                q.pause_waits += 1;
                            }
                            q = cv.wait(q).unwrap_or_else(|e| e.into_inner());
                            continue;
                        }
                        if let Some(ask) = q.waiting.pop() {
                            break ask;
                        }
                        drop(q);
                        if !crate::background_io::paused() {
                            if let Some(r) = &mut reading {
                                r.keep();
                            }
                        }
                        q = lock.lock().unwrap_or_else(|e| e.into_inner());
                        if !q.closed && q.waiting.is_empty() {
                            q = cv.wait(q).unwrap_or_else(|e| e.into_inner());
                        }
                    }
                };
                if reading.is_none() {
                    reading = crate::background_io::job(|| Reading::new(&data_dir));
                }
                let answer = reading.as_mut().and_then(|reading| crate::background_io::job(|| {
                    let (progress, card) = reading.progress_with_card(&ask.0, &ask.1);
                    let art = progress.as_ref().and_then(|p| reading.art(&ask.1, p));
                    (progress, card, art)
                }));
                if let Some((progress, card, art)) = answer {
                    done(ask, progress, card, art);
                } else {
                    let (lock, _) = &*worker;
                    let mut q = lock.lock().unwrap_or_else(|e| e.into_inner());
                    q.waiting.insert(0, ask);
                }
            }
        });
        Reader { queue }
    }

    pub fn request(&self, system: &str, rom: &Path) {
        let ask = (system.to_string(), rom.to_path_buf());
        let (lock, cv) = &*self.queue;
        let mut q = lock.lock().unwrap_or_else(|e| e.into_inner());
        q.waiting.retain(|old| old != &ask);
        q.waiting.push(ask);
        cv.notify_one();
    }
}

/// The line in the interface's language: each part looked up in the table ("8 badges" "8 Orden" "8 medallas"), joined
/// with " · ". A Pokémon's name is the game's own and stays as it is.
pub fn line(progress: &Progress) -> String {
    progress.parts().iter().map(|p| crate::i18n::tr(p)).collect::<Vec<_>>().join(" · ")
}

/// The line on one line of at most `w` pixels: as many of its parts as fit, from the first, never a part cut short
/// ("8 badges · Charizard Lv. 45" where "· game clock 31:12" has no room); only a first part wider than `w` alone is
/// shortened.
pub fn fit(text: &mut crate::text::Text, face: crate::text::Face, px: u32, line: &str, w: i32) -> String {
    let mut out = String::new();
    for part in line.split(" · ") {
        let longer = if out.is_empty() { part.to_string() } else { format!("{out} · {part}") };
        if text.width_plain(face, px, &longer) > w {
            break;
        }
        out = longer;
    }
    if out.is_empty() { text.fit_name(face, px, line.split(" · ").next().unwrap_or(line), w) } else { out }
}

/// The line broken into lines of at most `w` pixels between its parts, never inside one ("8 badges · Charizard Lv. 45"
/// over "game clock 31:12"); a part wider than `w` alone is shortened. At most two lines; the rest is left out.
pub fn lines(text: &mut crate::text::Text, face: crate::text::Face, px: u32, line: &str, w: i32) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut cur = String::new();
    for part in line.split(" · ") {
        let longer = if cur.is_empty() { part.to_string() } else { format!("{cur} · {part}") };
        if cur.is_empty() || text.width_plain(face, px, &longer) <= w {
            cur = longer;
        } else {
            out.push(std::mem::replace(&mut cur, part.to_string()));
        }
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out.truncate(2);
    out.into_iter().map(|l| text.fit_name(face, px, &l, w)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;
    use crate::case_knows::tests as saves;
    use crate::case_knows::Kind;

    fn dir(name: &str) -> crate::testutil::TestDir {
        crate::testutil::TestDir::new(name)
    }

    /// A ROM file that is the release `crc` names for the reader: the identify cache says so, as it would after its
    /// first run (no real ROM in the repository).
    fn rom_known_as(data: &Path, rom: &Path, system: &str, crc: u32) {
        std::fs::create_dir_all(rom.parent().unwrap()).unwrap();
        std::fs::write(rom, b"rom").unwrap();
        let at = stamp(rom).unwrap();
        std::fs::create_dir_all(data.join("identify")).unwrap();
        let line = format!("{system}\t{}\t{}\t{crc:08X}\t-\t{}\n", at.0, at.1, rom.display());
        let path = data.join("identify/checksums.tsv");
        let mut text = std::fs::read_to_string(&path).unwrap_or_default();
        text.push_str(&line);
        std::fs::write(path, text).unwrap();
    }

    #[test]
    fn a_document_host_names_its_private_save_and_uses_the_same_verified_reader() {
        let d = dir("case-knows-private-save");
        let data = d.join("data");
        let rom = d.join("direct-content/key/Pokemon Emerald.gba");
        rom_known_as(&data, &rom, "gba", 0x1F1C08FB);
        let save = d.join("private.srm");
        std::fs::write(&save, saves::gen3_save(Kind::Emerald, &[("TORCHIC", 12, false)], 1, (2, 5), 4)).unwrap();
        let mut r = Reading::new(&data);
        assert_eq!(r.progress("gba", &rom), None);
        assert_eq!(r.progress_from_save("gba", &rom, &save).unwrap().parts().join(" · "), "1 badge · Torchic Lv. 12 · game clock 2:05");
        assert_eq!(r.progress_from_save("gba", &rom, &d.join("missing.srm")), None, "a missing private save cannot invent progress");
    }

    #[test]
    fn r36s_secondary_case_reader_leaves_even_a_known_rom_until_the_game_ends() {
        let _lock = crate::covers::READER_TEST.lock().unwrap_or_else(|e| e.into_inner());
        let d = dir("pause");
        let (data, rom) = (d.join("data"), d.join("roms/gba/Pokemon Emerald.gba"));
        rom_known_as(&data, &rom, "gba", 0x1F1C08FB);
        let save = rom.with_extension("srm");
        std::fs::write(&save, saves::gen3_save(Kind::Emerald, &[("TORCHIC", 12, false)], 1, (2, 5), 4)).unwrap();
        let (tx, rx) = mpsc::channel();
        let reader = Reader::start(data, move |_, progress, _, _| { let _ = tx.send(progress); });
        let timeout = crate::testutil::timeout(std::time::Duration::from_secs(3));
        reader.request("gba", &rom);
        assert!(rx.recv_timeout(timeout).unwrap().is_some());
        crate::covers::set_game_on(true);
        reader.request("gba", &rom);
        let early = rx.recv_timeout(std::time::Duration::from_millis(350));
        crate::covers::set_game_on(false);
        assert!(matches!(early, Err(mpsc::RecvTimeoutError::Timeout)));
        assert!(rx.recv_timeout(timeout).unwrap().is_some());
    }

    #[test]
    fn the_save_beside_the_game_is_read_and_read_again_only_when_it_changes() {
        let d = dir("case-knows-beside");
        let (data, rom) = (d.join("data"), d.join("roms/gba/Pokemon Emerald.gba"));
        rom_known_as(&data, &rom, "gba", 0x1F1C08FB);
        let save = rom.with_extension("srm");
        std::fs::write(&save, saves::gen3_save(Kind::Emerald, &[("TORCHIC", 12, false)], 1, (2, 5), 4)).unwrap();
        let mut r = Reading::new(&data);
        assert_eq!(r.progress("gba", &rom).map(|p| p.parts().join(" · ")).as_deref(), Some("1 badge · Torchic Lv. 12 · game clock 2:05"));
        // Played on: the game saved again. The next look reads the new save.
        std::thread::sleep(std::time::Duration::from_millis(20));
        std::fs::write(&save, saves::gen3_save(Kind::Emerald, &[("COMBUSKEN", 22, false)], 3, (6, 40), 9)).unwrap();
        assert_eq!(r.progress("gba", &rom).map(|p| p.parts().join(" · ")).as_deref(), Some("3 badges · Combusken Lv. 22 · game clock 6:40"));
    }

    /// A DS game: known by its header's game code (the ROM is never read through), its DeSmuME `.dsv` beside it read.
    #[test]
    fn a_ds_game_is_known_by_its_header_and_its_dsv_is_read() {
        let d = dir("case-knows-ds");
        let data = d.join("data");
        let rom = d.join("roms/nds/Pokemon - Platinum Version (USA) (Rev 1).nds");
        std::fs::create_dir_all(rom.parent().unwrap()).unwrap();
        let header = |code: &[u8; 4]| {
            let mut h = vec![0u8; 0x1000];
            h[0x0C..0x10].copy_from_slice(code);
            let sum = h[..0x15E].iter().fold(0xFFFFu16, |mut c, &b| {
                c ^= b as u16;
                for _ in 0..8 {
                    c = if c & 1 != 0 { (c >> 1) ^ 0xA001 } else { c >> 1 };
                }
                c
            });
            h[0x15E..0x160].copy_from_slice(&sum.to_le_bytes());
            h
        };
        std::fs::write(&rom, header(b"CPUE")).unwrap();
        let team: &[(&str, u8, bool)] = &[("PIPLUP", 16, false)];
        let mut save = saves::gen4_save(Kind::Platinum, [Some(((2, 1), team, (0b111, 0), (12, 34))), None]);
        save.extend_from_slice(b"|<--Snip above here to create a raw sav by excluding this DeSmuME savedata footer:");
        std::fs::write(rom.with_extension("dsv"), &save).unwrap();
        let mut r = Reading::new(&data);
        assert_eq!(r.progress("nds", &rom).map(|p| p.parts().join(" · ")).as_deref(), Some("3 badges · Piplup Lv. 16 · game clock 12:34"));
        // DSperate and melonDS share the raw battery chip, without a DSV footer.
        std::fs::write(rom.with_extension("sav"), &save[..512 * 1024]).unwrap();
        std::fs::remove_file(rom.with_extension("dsv")).unwrap();
        assert_eq!(r.progress("nds", &rom).map(|p| p.parts().join(" · ")).as_deref(), Some("3 badges · Piplup Lv. 16 · game clock 12:34"));
        // A Japanese Platinum (and a hack made from one): another code, nothing.
        let jp = d.join("roms/nds/Pokemon Platinum (J).nds");
        std::fs::write(&jp, header(b"CPUJ")).unwrap();
        std::fs::write(jp.with_extension("sav"), &save).unwrap();
        assert_eq!(r.progress("nds", &jp), None);
    }

    #[test]
    fn a_hack_or_a_game_without_a_save_shows_nothing() {
        let d = dir("case-knows-hack");
        let data = d.join("data");
        // A FireRed hack: same size, its own checksum, a save that would read fine as FireRed's.
        let hack = d.join("roms/gba/Pokemon Unbound.gba");
        rom_known_as(&data, &hack, "gba", 0x0BADF00D);
        std::fs::write(hack.with_extension("srm"), saves::gen3_save(Kind::FireRedLeafGreen, &[("CHARIZARD", 50, false)], 8, (1, 1), 1)).unwrap();
        // Emerald, never saved in the game.
        let fresh = d.join("roms/gba/Emerald.gba");
        rom_known_as(&data, &fresh, "gba", 0x1F1C08FB);
        let mut r = Reading::new(&data);
        assert_eq!(r.progress("gba", &hack), None);
        assert_eq!(r.progress("gba", &fresh), None);
        // A game that isn't one of the releases (another system, another size) is never read through.
        let other = d.join("roms/nes/Zelda.nes");
        std::fs::create_dir_all(other.parent().unwrap()).unwrap();
        std::fs::write(&other, vec![0u8; 1 << 20]).unwrap();
        std::fs::write(other.with_extension("srm"), saves::zelda_save([Some((1, 0, 5, 1)), None, None])).unwrap();
        assert_eq!(r.progress("nes", &other), None);
    }

    /// `bytes` with its last four set so that its CRC-32 is `crc` (a made-up ROM that is a listed release).
    fn with_crc(mut bytes: Vec<u8>, crc: u32) -> Vec<u8> {
        let table: Vec<u32> = (0..256u32).map(|i| (0..8).fold(i, |c, _| if c & 1 != 0 { (c >> 1) ^ 0xEDB8_8320 } else { c >> 1 })).collect();
        let at = bytes.len() - 4;
        let before = !crc32fast::hash(&bytes[..at]);
        let wanted = (0..4).fold(!crc, |c, _| {
            let i = table.iter().position(|t| t >> 24 == c >> 24).unwrap();
            ((c ^ table[i]) << 8) | i as u32
        });
        bytes[at..].copy_from_slice(&(before ^ wanted).to_le_bytes());
        assert_eq!(crc32fast::hash(&bytes), crc);
        bytes
    }

    /// Every form a cartridge file comes in is the same release, found with nothing in the caches: an iNES header, a
    /// SNES copier header, an N64 ROM in either swapped order. The new NES sizes too (256 and 768 KiB).
    #[test]
    fn a_rom_with_a_header_or_in_another_byte_order_is_the_same_release() {
        let d = dir("case-knows-forms");
        let mut reader = Reading::new(&d.join("data"));
        let mut check = |system: &str, file: &str, bytes: &[u8], crc: u32| {
            let rom = d.join(system).join(file);
            std::fs::create_dir_all(rom.parent().unwrap()).unwrap();
            std::fs::write(&rom, bytes).unwrap();
            assert_eq!(reader.verified_release(system, &rom).map(|r| r.crc), Some(crc), "{system}/{file}");
            std::fs::remove_file(&rom).unwrap();
        };
        let headed = |header: Vec<u8>, rom: &[u8]| [header.as_slice(), rom].concat();
        const ZELDA: u32 = 0x3FE2_72FB;
        for kib in [256usize, 768] {
            let rom = with_crc(vec![0u8; kib << 10], ZELDA);
            check("nes", &format!("bare {kib}.nes"), &rom, ZELDA);
            for mapper in [0x10u8, 0x42] {
                let mut header = b"NES\x1a".to_vec();
                header.extend([8, 0, mapper, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
                check("nes", &format!("headed {kib} {mapper}.nes"), &headed(header, &rom), ZELDA);
            }
        }
        const SECRET_OF_MANA: u32 = 0xD017_6B24;
        let rom = with_crc(vec![0u8; 2 << 20], SECRET_OF_MANA);
        check("snes", "bare.sfc", &rom, SECRET_OF_MANA);
        check("snes", "copier.smc", &headed(vec![0x55; 512], &rom), SECRET_OF_MANA);
        let mario = case_knows::RELEASES.iter().find(|r| r.kind == Kind::Mario64 && r.name == "Super Mario 64 (USA)").unwrap().crc;
        let mut rom = vec![0u8; 8 << 20];
        rom[..4].copy_from_slice(&[0x80, 0x37, 0x12, 0x40]);
        let rom = with_crc(rom, mario);
        let swapped = |n: usize| rom.chunks(n).flat_map(|c| c.iter().rev().copied()).collect::<Vec<u8>>();
        check("n64", "native.z64", &rom, mario);
        check("n64", "swapped.v64", &swapped(2), mario);
        check("n64", "reversed.n64", &swapped(4), mario);
    }

    /// An update that unlocks or adds releases: a release kept by its key stays known whatever the signature, and a "no
    /// release" kept under another table is dropped and asked again.
    #[test]
    fn a_release_unlocked_by_an_update_is_found_after_the_cache_is_read_again() {
        let d = dir("case-knows-unlock");
        let (known, unknown) = (d.join("gba/Known.gba"), d.join("gba/Unknown.gba"));
        let emerald = 0x1F1C_08FBu32;
        for rom in [&known, &unknown] {
            rom_known_as(&d, rom, "gba", emerald);
        }
        let cache = |signature: u64| {
            let at = |p: &Path| stamp(p).unwrap();
            let (a, b) = (at(&known), at(&unknown));
            let text = format!(
                "{RELEASES_HEADER}{signature:016X}\n{}\t{}\t{emerald:08X}\t-\t\t{}\n{}\t{}\t-\t-\t\t{}\n",
                a.0, a.1, known.display(), b.0, b.1, unknown.display()
            );
            std::fs::write(cache_path(&d), text).unwrap();
            let mut r = Reading::new(&d);
            [&known, &unknown].map(|rom| r.verified_release("gba", rom).map(|r| r.crc))
        };
        let now = case_knows::releases_signature();
        assert_eq!(cache(now), [Some(emerald), None], "the same table: the answers kept are used");
        assert_eq!(cache(now ^ 1), [Some(emerald), Some(emerald)], "another table: only the refusal is asked again");
    }

    #[test]
    fn what_a_several_file_save_remembers_survives_a_restart() {
        let d = dir("case-knows-memory");
        let (data, rom) = (d.join("data"), d.join("roms/snes/Zelda - A Link to the Past.sfc"));
        rom_known_as(&data, &rom, "snes", 0x777AAC2F);
        let save = rom.with_extension("srm");
        let quest = |hearts| Progress::Quest { pendants: 1, crystals: 0, hearts, dark_world: false };
        std::fs::write(&save, saves::zelda_save([Some((1, 0, 9, 1)), None, None])).unwrap();
        let mut r = Reading::new(&data);
        assert_eq!(r.progress("snes", &rom), Some(quest(9)));
        r.keep();
        // pocket-ui restarts; the player saved a second file meanwhile.
        std::thread::sleep(std::time::Duration::from_millis(20));
        std::fs::write(&save, saves::zelda_save([Some((1, 0, 9, 1)), Some((1, 0, 4, 1)), None])).unwrap();
        let mut r = Reading::new(&data);
        assert_eq!(r.progress("snes", &rom), Some(quest(4)));
    }

    #[test]
    fn the_newest_save_wins_and_a_brick_or_android_folder_counts() {
        let d = dir("case-knows-places");
        let rom = d.join("roms/gb/Pokemon Red.gb");
        std::fs::create_dir_all(rom.parent().unwrap()).unwrap();
        std::fs::write(&rom, b"rom").unwrap();
        std::fs::write(rom.with_extension("sav"), b"old").unwrap();
        std::thread::sleep(std::time::Duration::from_millis(20));
        std::fs::write(rom.with_extension("srm"), b"new").unwrap();
        assert_eq!(save_of("gb", &rom).map(|s| s.0), Some(rom.with_extension("srm")));
        let places = save_places("gb", &rom);
        assert!(places.contains(&rom.with_extension("srm")) && places.contains(&rom.with_extension("sav")));
    }

    /// Puts `bytes` at `path`, last changed so many seconds after a fixed day.
    fn save_at(path: &Path, bytes: &[u8], second: u64) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, bytes).unwrap();
        let day = std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_700_000_000 + second);
        std::fs::File::options().write(true).open(path).unwrap().set_modified(day).unwrap();
    }

    /// The newest of `places` that is there.
    fn newest(places: Vec<PathBuf>) -> Option<PathBuf> {
        places.into_iter().filter_map(|p| Some((stamp(&p)?.1, p))).max().map(|(_, p)| p)
    }

    /// An N64 game's save in any file an emulator keeps it in, in small letters and capitals, in each of the three places:
    /// the newest is the one, whatever older ones lie beside it. No other system gets the N64's files.
    #[test]
    fn an_n64_save_is_found_under_every_ending_in_every_place() {
        let d = dir("case-knows-n64-places");
        let rom = d.join("roms/n64/Paper Mario (USA).z64");
        let (core, player) = (d.join("core"), d.join("player"));
        let find = |system: &str, patches: &[PathBuf]| save_places_in(system, &rom, patches, Some(&core), |system| player.join("states").join(system).join("Paper Mario (USA)"));
        let patch = d.join("roms/n64/Hard mode.ips");
        save_at(&patch, b"PATCH", 0);
        let stem = crate::softpatch::save_stem(&rom, std::slice::from_ref(&patch));
        assert_ne!(stem, "Paper Mario (USA)");
        for dir in [core.join("n64"), player.join("saves/n64"), d.join("roms/n64")] {
            for ext in ["srm", "SRM", "eep", "EEP", "sra", "SRA", "fla", "FLA"] {
                let older: Vec<PathBuf> = [core.join("n64"), player.join("saves/n64"), d.join("roms/n64")].iter().map(|dir| dir.join("Paper Mario (USA).srm")).collect();
                for path in &older {
                    save_at(path, b"older", 1);
                }
                let own = dir.join(format!("Paper Mario (USA).{ext}"));
                save_at(&own, b"newest", 9);
                assert_eq!(newest(find("n64", &[])), Some(own.clone()), "{}", own.display());
                // The patched game's save is another file, and the original's never stands in for it.
                assert_eq!(newest(find("n64", std::slice::from_ref(&patch))), None);
                let patched = dir.join(format!("{stem}.{ext}"));
                save_at(&patched, b"patched", 5);
                assert_eq!(newest(find("n64", std::slice::from_ref(&patch))), Some(patched.clone()));
                assert_eq!(newest(find("n64", &[])), Some(own.clone()));
                for path in older.iter().chain([&own, &patched]) {
                    let _ = std::fs::remove_file(path);
                }
            }
        }
        let n64 = find("n64", &[]);
        assert_eq!(n64.iter().collect::<std::collections::HashSet<_>>().len(), n64.len(), "each place once");
        for system in ["snes", "gb", "psx", "nds", "megadrive"] {
            let foreign = |p: &PathBuf| p.extension().is_some_and(|e| ["EEP", "sra", "SRA", "fla", "FLA"].iter().any(|n| e == *n));
            assert!(!find(system, &[]).iter().any(foreign), "{system}");
        }
    }

    /// The places that were looked at before are the same, in the same order.
    #[test]
    fn the_other_systems_places_and_their_order_stay() {
        let rom = Path::new("/roms/x/Game.bin");
        let places = |system: &str| -> Vec<String> {
            save_places_in(system, rom, &[], Some(Path::new("/core")), |system| Path::new("/player/states").join(system).join("Game")).iter().map(|p| p.display().to_string()).collect()
        };
        let beside = ["srm", "sav", "eep", "dsv", "SRM", "SAV", "DSV"].map(|e| format!("/roms/x/Game.{e}"));
        let with = |first: &[&str], last: &[&str]| -> Vec<String> { first.iter().map(|s| s.to_string()).chain(beside.clone()).chain(last.iter().map(|s| s.to_string())).collect() };
        assert_eq!(places("snes"), with(&["/core/snes/Game.srm", "/player/saves/snes/Game.srm"], &[]));
        assert_eq!(places("nds"), with(&["/core/nds/Game.sav", "/core/nds/Game.srm", "/player/saves/nds/Game.srm"], &[]));
        assert_eq!(
            places("psx"),
            with(
                &["/core/psx/Game.srm", "/core/psx/Game.mcr", "/core/psx/Game.mcd", "/core/psx/Game_1.mcd", "/player/saves/psx/Game.srm", "/player/saves/psx/Game.mcr", "/player/saves/psx/Game.mcd", "/player/saves/psx/Game_1.mcd"],
                &["/roms/x/Game.mcr", "/roms/x/Game.mcd", "/roms/x/Game.MCR", "/roms/x/Game.MCD", "/roms/x/Game_1.mcd"]
            )
        );
        assert!(places("n64").starts_with(&["/core/n64/Game.srm".to_string()]));
    }

    /// The games lie in the folder their saves are kept in: every file is looked at once, in the order of its first place.
    #[test]
    fn a_folder_of_games_and_saves_in_one_is_looked_through_once() {
        for (system, endings) in [
            ("n64", &[".srm", ".SRM", ".eep", ".EEP", ".sra", ".SRA", ".fla", ".FLA", ".sav", ".dsv", ".SAV", ".DSV"][..]),
            ("snes", &[".srm", ".sav", ".eep", ".dsv", ".SRM", ".SAV", ".DSV"]),
            ("nds", &[".sav", ".srm", ".eep", ".dsv", ".SRM", ".SAV", ".DSV"]),
            ("psx", &[".srm", ".mcr", ".mcd", "_1.mcd", ".sav", ".eep", ".dsv", ".SRM", ".SAV", ".DSV", ".MCR", ".MCD"]),
        ] {
            let dir = Path::new("/player/saves").join(system);
            let places = save_places_in(system, &dir.join("Game.bin"), &[], Some(Path::new("/player/saves")), |system| Path::new("/player/states").join(system).join("Game"));
            assert_eq!(places, endings.iter().map(|end| dir.join(format!("Game{end}"))).collect::<Vec<_>>(), "{system}");
        }
    }

    /// The files beside the ROM through the reader itself, on a game whose line is shown: each ending, small and in
    /// capitals, newer than an older save under another one.
    #[test]
    fn a_shown_n64_games_newest_save_is_the_line_whatever_its_ending() {
        let mario = case_knows::RELEASES.iter().find(|r| r.kind == Kind::Mario64 && r.name == "Super Mario 64 (USA)").unwrap();
        let (few, many) = (saves::mario_64_save(&[(0, 0b1, &[1])]), saves::mario_64_save(&[(0, 0b11, &[0x7F])]));
        assert_eq!([&few, &many].map(|s| case_knows::read(mario, s, None).0), [2, 9].map(|done| Some(Progress::Stars { done, of: 120 })));
        for ext in ["eep", "EEP", "sra", "SRA", "fla", "FLA", "srm", "SRM"] {
            let d = dir("case-knows-n64-endings");
            let (data, rom) = (d.join("data"), d.join("roms/n64/Game.z64"));
            rom_known_as(&data, &rom, "n64", mario.crc);
            let old = "sav";
            save_at(&rom.with_extension(old), &few, 1);
            let mut r = Reading::new(&data);
            assert_eq!(r.progress("n64", &rom), case_knows::read(mario, &few, None).0, "the older one alone");
            save_at(&rom.with_extension(ext), &many, 9);
            assert_eq!(r.progress("n64", &rom), case_knows::read(mario, &many, None).0, "{ext}");
            assert_eq!(save_of("n64", &rom).map(|s| s.0), Some(rom.with_extension(ext)));
            // A save named by its path is that one, not the newest.
            assert_eq!(r.progress_from_save("n64", &rom, &rom.with_extension(old)), case_knows::read(mario, &few, None).0);
            // Up to a megabyte is a save, a byte more is none, however good it starts.
            let mut long = many.clone();
            for (len, shown) in [(1 << 20, true), ((1 << 20) + 1, false)] {
                long.resize(len, 0);
                save_at(&rom.with_extension(ext), &long, 20 + shown as u64);
                assert_eq!(r.progress("n64", &rom).is_some(), shown, "{len} bytes");
            }
        }
    }

    /// The new releases are recognised from the file alone, in every form a cartridge file comes in, with nothing in the
    /// caches; kept over a restart; and none of them shows a line yet, however good the save.
    #[test]
    fn the_new_retro_releases_are_recognised_and_stay_dark() {
        let d = dir("case-knows-retro-forms");
        let swapped = |rom: &[u8], n: usize| rom.chunks(n).flat_map(|c| c.iter().rev().copied()).collect::<Vec<u8>>();
        let headed = |header: &[u8], rom: &[u8]| [header, rom].concat();
        let mut ines = b"NES\x1a".to_vec();
        ines.extend([16, 0, 0x12, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
        let mut n64 = vec![0u8; 16 << 20];
        n64[..4].copy_from_slice(&[0x80, 0x37, 0x12, 0x40]);
        let mut forms: Vec<(&str, &str, Vec<u8>, u32)> = Vec::new();
        let tooie = with_crc(n64, 0xBAB8_03EF);
        forms.push(("n64", "a.v64", swapped(&tooie, 2), 0xBAB8_03EF));
        forms.push(("n64", "a.n64", swapped(&tooie, 4), 0xBAB8_03EF));
        forms.push(("n64", "a.z64", tooie, 0xBAB8_03EF));
        for (kib, crc) in [(256usize, 0xCEBD_2A31u32), (768, 0xD779_4AFC)] {
            let rom = with_crc(vec![0u8; kib << 10], crc);
            forms.push(("nes", "headed.nes", headed(&ines, &rom), crc));
            forms.push(("nes", "bare.nes", rom, crc));
        }
        for (kib, crc) in [(512usize, 0xCD80_DB86u32), (1024, 0xEAC3_358D), (2048, 0xE2F9_2F84)] {
            let rom = with_crc(vec![0u8; kib << 10], crc);
            forms.push(("snes", "copier.smc", headed(&[0x55; 512], &rom), crc));
            forms.push(("snes", "bare.sfc", rom, crc));
        }
        for (system, kib, crc) in [("gb", 512usize, 0x40BE_3889u32), ("gb", 1024, 0x9C54_358D), ("gbc", 1024, 0x8106_9D53), ("gbc", 2048, 0x480D_0259), ("megadrive", 2048, 0xE82A_CDFC)] {
            forms.push((system, "bare.bin", with_crc(vec![0u8; kib << 10], crc), crc));
        }
        for (i, (system, file, bytes, crc)) in forms.into_iter().enumerate() {
            let data = d.join(format!("data{i}"));
            let rom = d.join(system).join(format!("{i}{file}"));
            save_at(&rom, &bytes, 3);
            let release = case_knows::release(crc, None).unwrap();
            let good = crate::case_knows_retro_tests::variants().into_iter().find(|v| v.key == crc).unwrap();
            let save = rom.with_extension("srm");
            save_at(&save, &good.save, 5);
            assert!(case_knows::read(release, &good.save, None).0.is_some());
            for restart in 0..2 {
                let mut r = Reading::new(&data);
                assert_eq!(r.release(system, &rom).map(|r| r.crc), Some(crc), "{system}/{file}, start {restart}");
                assert_eq!(r.verified_release(system, &rom).map(|r| r.crc), None);
                assert_eq!(r.progress_with_card(system, &rom), (None, None));
                assert_eq!(r.progress_from_save_with_card(system, &rom, &save), (None, None));
                r.keep();
            }
            // Another table kept "no release" for it: asked again.
            let at = stamp(&rom).unwrap();
            std::fs::write(cache_path(&data), format!("{RELEASES_HEADER}{:016X}\n{}\t{}\t-\t-\t\t{}\n", case_knows::releases_signature() ^ 1, at.0, at.1, rom.display())).unwrap();
            assert_eq!(Reading::new(&data).release(system, &rom).map(|r| r.crc), Some(crc));
            std::fs::remove_file(&rom).unwrap();
        }
    }

    /// The game's own clock and pocket-ui's time played are told apart: a game played elsewhere (its save says so) is
    /// never "Played: Not yet" under "game clock 31:12".
    #[test]
    fn a_game_played_elsewhere_is_never_called_not_played_yet() {
        let mut d = crate::game_card_model::CardData::default();
        assert_eq!(d.not_played(), "Not yet");
        let p = Progress::Pokemon { badges: 8, lead: None, hours: 31, minutes: 12, art: Default::default() };
        d.progress = Some(p.parts().join(" · "));
        assert_eq!(d.not_played(), "Not here yet");
        assert!(p.parts().iter().any(|x| x == "game clock 31:12"), "the clock says whose it is");
    }

    /// A narrow place (the info page on 640 x 480) leaves the last parts out instead of cutting one with "…".
    #[test]
    fn a_narrow_place_leaves_parts_out_instead_of_cutting_one() {
        use crate::text::{Face, Text};
        let mut t = Text::new();
        let line = "8 badges · Charizard Lv. 45 · game clock 31:12";
        let w = t.width_plain(Face::Body, 28, "8 badges · Charizard Lv. 45") + 2;
        assert_eq!(fit(&mut t, Face::Body, 28, line, w), "8 badges · Charizard Lv. 45");
        assert_eq!(fit(&mut t, Face::Body, 28, line, 10_000), line);
    }

    #[test]
    fn the_line_speaks_the_interface_language() {
        let p = Progress::Pokemon { badges: 8, lead: Some(("Glurak".into(), 45)), hours: 31, minutes: 12, art: Default::default() };
        let de = crate::i18n::Lang::De.table().unwrap();
        let es = crate::i18n::Lang::Es.table().unwrap();
        let parts = p.parts();
        let say = |t: &crate::i18n::Table| parts.iter().map(|s| t.translate(s).map_or(s.clone(), |x| x.into_owned())).collect::<Vec<_>>().join(" · ");
        assert_eq!(say(de), "8 Orden · Glurak Lv. 45 · Spieluhr 31:12");
        assert_eq!(say(es), "8 medallas · Glurak Nv. 45 · reloj del juego 31:12");
        for (p, de_line, es_line) in [
            (Progress::Items { percent: 62, hours: 4, minutes: 5 }, "62 % Items · Spieluhr 4:05", "62 % de objetos · reloj del juego 4:05"),
            (Progress::Exits { done: 43, of: 96 }, "43 von 96 Ausgängen", "43 de 96 salidas"),
            (Progress::Quest { pendants: 2, crystals: 0, hearts: 9, dark_world: false }, "2 von 3 Amuletten · 9 Herzen", "2 de 3 colgantes · 9 corazones"),
            (Progress::Quest { pendants: 3, crystals: 5, hearts: 15, dark_world: true }, "5 von 7 Kristallen · 15 Herzen", "5 de 7 cristales · 15 corazones"),
            (Progress::Pokemon { badges: 0, lead: None, hours: 0, minutes: 9, art: Default::default() }, "Noch keine Orden · Spieluhr 0:09", "Aún sin medallas · reloj del juego 0:09"),
            (Progress::Pokemon { badges: 1, lead: None, hours: 1, minutes: 0, art: Default::default() }, "1 Orden · Spieluhr 1:00", "1 medalla · reloj del juego 1:00"),
            (
                Progress::Chapter { chapter: Some("Chapter 7x".into()), lord: Some("Hector"), mode: Some("Hard mode"), hours: 14, minutes: 2 },
                "Kapitel 7x · Hector · Modus Schwer · Spieluhr 14:02",
                "Capítulo 7x · Hector · Modo difícil · reloj del juego 14:02",
            ),
            (Progress::Complete { percent: 62, of: 102, clock: Some((4, 5)) }, "62 % geschafft · Spieluhr 4:05", "62 % completado · reloj del juego 4:05"),
            (Progress::Shards { done: 5 }, "5 von 8 Spiegelscherben", "5 de 8 fragmentos del espejo"),
            (Progress::Chapter { chapter: Some("Prologue".into()), lord: None, mode: Some("Easy mode"), hours: 0, minutes: 9 }, "Prolog · Modus Leicht · Spieluhr 0:09", "Prólogo · Modo fácil · reloj del juego 0:09"),
        ] {
            let parts = p.parts();
            let say = |t: &crate::i18n::Table| parts.iter().map(|s| t.translate(s).map_or(s.clone(), |x| x.into_owned())).collect::<Vec<_>>().join(" · ");
            assert_eq!(say(de), de_line);
            assert_eq!(say(es), es_line);
        }
        let pt = crate::i18n::Lang::Pt.table().unwrap();
        for (p, pt_line) in [
            (Progress::Chapter { chapter: Some("Chapter 12".into()), lord: Some("Eirika"), mode: Some("Difficult mode"), hours: 9, minutes: 3 }, "Capítulo 12 · Eirika · Modo difícil · relógio do jogo 9:03"),
            (Progress::Complete { percent: 101, of: 101, clock: None }, "101 % concluído"),
            (Progress::Shards { done: 8 }, "8 de 8 fragmentos do espelho"),
        ] {
            let parts = p.parts();
            assert_eq!(parts.iter().map(|s| pt.translate(s).map_or(s.clone(), |x| x.into_owned())).collect::<Vec<_>>().join(" · "), pt_line);
        }
    }

    #[test]
    fn paused_case_knows_reader_parks_without_polling_and_wakes_on_unpause() {
        use std::sync::mpsc;
        use std::time::Duration;

        let _lock = crate::covers::READER_TEST.lock().unwrap_or_else(|e| e.into_inner());
        struct ClearGame;
        impl Drop for ClearGame {
            fn drop(&mut self) { crate::covers::set_game_on(false); }
        }
        let _clear = ClearGame;
        crate::covers::set_game_on(true);

        let dir = tempfile::tempdir().unwrap();
        let (tx, rx) = mpsc::channel();
        let reader = Reader::start(dir.path().to_path_buf(), move |ask, _, _, _| {
            let _ = tx.send(ask);
        });
        let rom = dir.path().join("missing.gba");
        reader.request("gba", &rom);

        assert!(matches!(rx.recv_timeout(Duration::from_millis(380)), Err(mpsc::RecvTimeoutError::Timeout)));
        let waits = reader.queue.0.lock().unwrap().pause_waits;
        assert!(
            waits <= 2,
            "case-knows reader should park on condvar instead of sleeping every 150 ms (saw {waits} pause waits)"
        );

        crate::covers::set_game_on(false);
        let got = rx.recv_timeout(crate::testutil::timeout(Duration::from_secs(2))).expect("woke on unpause");
        assert_eq!(got, ("gba".to_string(), rom));
    }
}
