//! What "Delete from the card" on the game card takes away (docs/user/playing.md, "Hide or delete a game"): every file
//! of the game, and, only when the player asks for it, its saves and save states.
//!
//! * **The game.** One file, or the set a sheet holds together, as the shelf reads it (`library::scan`): a `.cue` or
//!   `.gdi` with the tracks it names, an `.m3u` with its discs and their tracks. Names are matched in the sheet's own
//!   folder, ignoring case, as the shelf does; a name with a folder in it is not followed. A game that is a folder
//!   (DOS, ScummVM) is the folder. A folder that only held the game (`Xenogears/Xenogears.m3u`) goes when it is empty
//!   afterwards; anything else in it stays.
//! * **Saves**: the files beside the game with its name and a save type (`.srm`, `.sav`, PS1 memory cards …,
//!   [`SAVE_EXTS`]). Kept unless asked for. Shared memory cards (PS2, GameCube) are never a game's.
//! * **States**: `savestates/<system>/` files named after the game (pocket-core's slots, auto and Before load,
//!   RetroArch's, Dolphin's and Azahar's own, with their pictures), [`is_state_of`]. PS2 states are named after the
//!   disc's serial and can't be told from the file; they stay. Kept unless asked for.
//! * Its box art, game pictures and kept frame (pocket-ui's own copies) always go with it.
//! * Its entry in the system folder's `gamelist.xml` (EmulationStation's), and the pictures, video and manual that entry
//!   names in the system folder and no other entry does (`gamelist::without_games`). The file is written whole and
//!   renamed into place; anything else in it stays as it was.
//! * Only where the game's folder can be written ([`can_delete`]): dArkOS shows the games read only, and on Android the
//!   games are in shared folders other apps use (pocket-ui has no copies of its own there), so the card offers no
//!   Delete there.
//!
//! Two games of one system with one file name share their states and pictures: neither takes them with it (`Places::shared`).
//!
//! [`plan`] only looks (sizes included) and runs on a thread; [`delete`] does what a plan says, and refuses a path that
//! is a system's folder or above it.

use std::fs;
use std::path::{Path, PathBuf};

/// Save types beside the games: the ones Sync shares (`sync::SAVES`) and the clock file of a cartridge with one.
pub const SAVE_EXTS: &[&str] = &["srm", "sav", "eep", "fla", "sra", "mcr", "mcd", "dsv", "rtc"];

/// Whether `path` is a save the Storage page and the card leave alone: a save type, a PS2 memory card
/// (`Mcd001.ps2`), a GameCube card (`MemoryCard A.USA.raw`, a `.gci`) or Azahar's save data.
pub fn is_save(path: &Path) -> bool {
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or_default();
    let ext = path.extension().and_then(|e| e.to_str()).map(str::to_ascii_lowercase).unwrap_or_default();
    SAVE_EXTS.contains(&ext.as_str())
        || ext == "gci"
        || (ext == "ps2" && name.starts_with("Mcd"))
        || (ext == "raw" && name.starts_with("MemoryCard"))
        || path.components().any(|c| c.as_os_str() == "azahar")
}

/// A file (or folder) and what it takes on the card.
#[derive(Clone, Debug, PartialEq)]
pub struct Item {
    pub path: PathBuf,
    pub bytes: u64,
}

/// What deleting a game would take away.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Plan {
    /// The game's own files (or its folder).
    pub game: Vec<Item>,
    /// Its saves beside it.
    pub saves: Vec<Item>,
    /// Its save states.
    pub states: Vec<Item>,
    /// Installed soft patches for this game (beside-ROM and `patches/<stem>/`): deleted when `with_saves` is true.
    pub patches: Vec<Item>,
    /// Older battery-save history files (`save_history`): deleted only when `with_saves` is true.
    pub history: Vec<Item>,
    /// (history_root, save_root, sram_path) to remove cleanly under `save_history`'s lock when `with_saves` is true.
    pub history_targets: Vec<(PathBuf, PathBuf, PathBuf)>,
    /// History root associated with this plan (used to serialize `with_saves` deletion against save-history restores).
    pub history_root: Option<PathBuf>,
    /// pocket-ui's data directory (used to clear any saved soft-patch choice for the deleted ROM).
    pub data_dir: Option<PathBuf>,
    /// The starts of its state names: nothing of it goes while one of them is locked (`moments::outside`), whether it has a
    /// state yet or not.
    pub bases: Vec<PathBuf>,
    /// pocket-ui's pictures of it (box art, game pictures, kept frame): always deleted with the game.
    pub pictures: Vec<PathBuf>,
    /// The folder the game had to itself, removed when nothing else is left in it.
    pub own_folder: Option<PathBuf>,
    /// The system folder the game is in: its `gamelist.xml` loses the game's entry.
    pub rom_dir: Option<PathBuf>,
}

/// Whether the card may offer "Delete from the card" for `path`: not on Android (shared folders, no copies of our own),
/// and only when its folder can be written (dArkOS binds the games read only into pocket-ui's view; a card that went
/// read only after an error).
pub fn can_delete(path: &Path) -> bool {
    !cfg!(target_os = "android") && path.parent().is_some_and(folder_writable)
}

/// `dir` is there, on a file system mounted for writing, and this process may write into it.
pub fn folder_writable(dir: &Path) -> bool {
    use std::os::unix::ffi::OsStrExt;
    let Ok(c) = std::ffi::CString::new(dir.as_os_str().as_bytes()) else { return false };
    // SAFETY: `c` is a valid NUL-terminated path for the duration of both calls; `st` is written by statvfs.
    unsafe {
        let mut st: libc::statvfs = std::mem::zeroed();
        libc::access(c.as_ptr(), libc::W_OK) == 0 && libc::statvfs(c.as_ptr(), &mut st) == 0 && st.f_flag & libc::ST_RDONLY == 0
    }
}

impl Plan {
    pub fn game_bytes(&self) -> u64 {
        self.game.iter().map(|i| i.bytes).sum()
    }

    /// Saves, states, patches, and battery-save history together.
    pub fn kept_bytes(&self) -> u64 {
        self.saves.iter().chain(&self.states).chain(&self.patches).chain(&self.history).map(|i| i.bytes).sum()
    }

    /// What the delete frees: the game, and the saves and states when they go too.
    pub fn freed(&self, with_saves: bool) -> u64 {
        self.game_bytes() + if with_saves { self.kept_bytes() } else { 0 }
    }

    /// Files it deletes (a folder counts as one).
    pub fn files(&self, with_saves: bool) -> usize {
        self.game.len() + if with_saves { self.saves.len() + self.states.len() + self.history.len() } else { 0 }
    }
}

/// Where a game's other files are: the states folder (`/storage/roms/savestates`), pocket-ui's data folder, and the
/// folders that must never go (the ROM folders of the systems and the folder above them).
pub struct Places<'a> {
    pub states: &'a Path,
    pub data: &'a Path,
    pub protected: &'a [PathBuf],
    /// Another game of the system has this file name: its states and pictures, named after that alone, are its too.
    pub shared: bool,
    /// Another game shares this game's battery save (e.g. `Game.gba` and `Game.zip` in the same
    /// folder, or any same-stem twin when `saves_dir` flattens saves centrally): neither its saves
    /// nor its battery-save history are deleted.
    pub shared_saves: bool,
    /// The folder the game's saves are in when it is not the game's own (the Brick's and dArkOS's
    /// `POCKET_CORE_SAVE_DIR/<system>`): `web::saves::save_dir`, the rule the web companion's saves and Pocket Sync
    /// use. None: beside the game.
    pub saves_dir: Option<PathBuf>,
    /// Optional `(history_root, save_root)` for battery-save history (`save_history`).
    pub history: Option<(PathBuf, PathBuf)>,
}

/// What deleting the game `path` of `system` would take, with sizes. Reads a sheet or two and lists two folders: run
/// it on a thread.
pub fn plan(system: &str, path: &Path, places: &Places) -> Result<Plan, String> {
    // A game in another folder of a merged shelf keeps that folder's states and pictures (`region_pairs`).
    let system = crate::region_pairs::own_system(system, path);
    if is_protected(path, places.protected) {
        return Err("This is a folder on the SD card, not a game.".into());
    }
    let meta = fs::symlink_metadata(path).map_err(|_| "The game's file is no longer on the SD card.".to_string())?;
    let mut plan = Plan {
        history_root: places.history.as_ref().map(|(hr, _)| hr.clone()),
        data_dir: Some(places.data.to_path_buf()),
        ..Plan::default()
    };
    if meta.is_dir() {
        plan.game.push(Item { path: path.to_path_buf(), bytes: tree_bytes(path) });
    } else {
        for f in files_of(path) {
            let bytes = fs::symlink_metadata(&f).map_or(0, |m| m.len());
            plan.game.push(Item { path: f, bytes });
        }
        let beside = match (&places.saves_dir, path.file_name()) {
            (Some(dir), Some(file)) => dir.join(file),
            _ => path.to_path_buf(),
        };
        // Protect battery saves and save history whenever another twin game shares the save path
        // (same folder beside the ROM, or any same-stem twin under a central `saves_dir`).
        let saves_shared = places.shared_saves || (places.shared && places.saves_dir.is_some());
        if !saves_shared {
            plan.saves = saves_of_game(&beside, path).into_iter().map(|p| item(&p)).collect();
            if let Some((hr, sr)) = &places.history {
                let mut candidates: Vec<PathBuf> = vec![beside.with_extension("srm"), beside.with_extension("sav")];
                // On Brick/dArkOS (`POCKET_CORE_SAVE_DIR`), pocket-core stores saves flat under `<save_root>/<system>/<stem>.<ext>`.
                if places.saves_dir.is_some() {
                    if let Some(stem) = path.file_stem().and_then(|s| s.to_str()) {
                        for ext in ["srm", "sav"] {
                            let flat = sr.join(system).join(format!("{stem}.{ext}"));
                            if !candidates.contains(&flat) {
                                candidates.push(flat);
                            }
                        }
                    }
                }
                for key_path in candidates {
                    let hfiles = crate::save_history::game_files_for_delete(hr, sr, &key_path);
                    if !hfiles.is_empty() {
                        for (hp, hb) in hfiles {
                            if !plan.history.iter().any(|x| x.path == hp) {
                                plan.history.push(Item { path: hp, bytes: hb });
                            }
                        }
                        if !plan.history_targets.iter().any(|(_, _, k)| k == &key_path) {
                            plan.history_targets.push((hr.clone(), sr.clone(), key_path));
                        }
                    }
                }
            }
        }
    }
    plan.bases = plan.game.iter().filter_map(|it| it.path.file_stem()).map(|stem| places.states.join(system).join(stem)).collect();
    if !places.shared {
        plan.states = states_of(system, path, places.states).into_iter().map(|p| item(&p)).collect();
        plan.pictures = pictures_of(system, path, places.data).into_iter().filter(|p| p.exists()).collect();
        if !meta.is_dir() {
            plan.patches = crate::softpatch::find_all(path)
                .into_iter()
                .flat_map(|e| e.files)
                .map(|p| item(&p))
                .collect();
        }
    }
    // A custom cover belongs to this exact file even when other games share the automatic artwork.
    plan.pictures.extend(crate::covers::custom::existing(places.data, system, path));
    plan.own_folder = own_folder(path, places.protected);
    plan.rom_dir = places.protected.iter().filter(|p| path.starts_with(p) && p.as_path() != path).max_by_key(|p| p.as_os_str().len()).cloned();
    Ok(plan)
}

fn item(p: &Path) -> Item {
    Item { path: p.to_path_buf(), bytes: fs::symlink_metadata(p).map_or(0, |m| m.len()) }
}

/// The game is one of the folders that must stay, or above one of them.
fn is_protected(path: &Path, protected: &[PathBuf]) -> bool {
    path.parent().is_none() || protected.iter().any(|p| p.starts_with(path))
}

/// The file and every file its sheet holds together: `.cue`/`.gdi` tracks, `.m3u` discs and their tracks, matched in
/// the same folder ignoring case. The game's own file first.
pub fn files_of(path: &Path) -> Vec<PathBuf> {
    let mut out = vec![path.to_path_buf()];
    let Some(dir) = path.parent() else { return out };
    let here: Vec<PathBuf> = fs::read_dir(dir).map(|r| r.flatten().map(|e| e.path()).filter(|p| p.is_file()).collect()).unwrap_or_default();
    let find = |name: &str| here.iter().find(|p| p.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.eq_ignore_ascii_case(name))).cloned();
    let mut i = 0;
    // A playlist names sheets, a sheet names tracks: two levels, never round in circles.
    while i < out.len() && i < 512 {
        for name in sheet_names(&out[i]) {
            if let Some(f) = find(&name).filter(|f| !out.contains(f)) {
                out.push(f);
            }
        }
        i += 1;
    }
    out
}

/// The file names a `.cue`, `.gdi` or `.m3u` names in its own folder; nothing for any other file.
fn sheet_names(path: &Path) -> Vec<String> {
    let kind = path.extension().and_then(|e| e.to_str()).map(str::to_ascii_lowercase).unwrap_or_default();
    if !matches!(kind.as_str(), "cue" | "m3u" | "gdi") || fs::metadata(path).map_or(true, |m| m.len() > 1 << 20) {
        return Vec::new();
    }
    let Ok(bytes) = fs::read(path) else { return Vec::new() };
    crate::library::sheet_references(&kind, &String::from_utf8_lossy(&bytes))
        .into_iter()
        .map(|n| n.strip_prefix("./").map(str::to_string).unwrap_or(n))
        .filter(|n| !n.contains(['/', '\\']))
        .collect()
}

/// The saves beside the game: its name with a save type (`Game.srm`, `Game.sav`, `Game.mcr`), any case, and those of its
/// patch editions (`Game.patch-0123abcd.srm`, [`Editions`]).
pub fn saves_of(path: &Path) -> Vec<PathBuf> {
    saves_of_game(path, path)
}

/// [`saves_of`] for saves kept apart from the game (`beside` is the game's name in the save folder): the patch editions
/// are the ones of `game`.
pub fn saves_of_game(beside: &Path, game: &Path) -> Vec<PathBuf> {
    let (Some(dir), Some(stem)) = (beside.parent(), beside.file_stem().and_then(|s| s.to_str())) else { return Vec::new() };
    let mut editions = Editions::of(game);
    let mut out: Vec<PathBuf> = fs::read_dir(dir)
        .map(|r| r.flatten().map(|e| e.path()).collect::<Vec<PathBuf>>())
        .unwrap_or_default()
        .into_iter()
        .filter(|p: &PathBuf| p.is_file() && *p != beside && *p != game)
        .filter(|p| {
            let ext = p.extension().and_then(|e| e.to_str()).map(str::to_ascii_lowercase).unwrap_or_default();
            SAVE_EXTS.contains(&ext.as_str())
                && p.file_stem().and_then(|s| s.to_str()).is_some_and(|s| {
                    s == stem || (crate::softpatch::is_patch_save_stem(s, stem) && editions.owns(&s[s.len() - KEY_LEN..], s))
                })
        })
        .collect();
    out.sort();
    out
}

/// Length of a patch edition's key in a file name (`patch-0123abcd`, `softpatch::patch_key`).
const KEY_LEN: usize = 14;

/// Which `<stem>.patch-<8hex>` files are the game's own: only those of a patch edition the game has on the card now, and
/// never when another game file beside it carries that whole name (`Mario.patch-0123abcd.sfc` is a game of its own, and
/// `Mario.patch-0123abcd.srm` is its save). Without that proof a file stays: deleting a game never takes another's save.
/// Worked out the first time a keyed name turns up.
pub struct Editions<'a> {
    game: &'a Path,
    keys: Option<Vec<String>>,
    beside: Option<Vec<String>>,
}

impl<'a> Editions<'a> {
    pub fn of(game: &'a Path) -> Self {
        Editions { game, keys: None, beside: None }
    }

    /// Whether `key` (`patch-0123abcd`) in the file name stem `keyed_stem` (`Mario.patch-0123abcd`) is the game's.
    pub fn owns(&mut self, key: &str, keyed_stem: &str) -> bool {
        let game = self.game;
        let keys = self.keys.get_or_insert_with(|| {
            crate::softpatch::find_all(game).iter().filter_map(|e| crate::softpatch::patch_key(&e.files)).collect()
        });
        if !keys.iter().any(|k| k == key) {
            return false;
        }
        let beside = self.beside.get_or_insert_with(|| {
            let Some(dir) = game.parent() else { return Vec::new() };
            fs::read_dir(dir)
                .into_iter()
                .flatten()
                .flatten()
                .filter(|e| e.path() != game)
                .filter(|e| {
                    let ext = e.path().extension().and_then(|x| x.to_str()).map(str::to_ascii_lowercase).unwrap_or_default();
                    !SAVE_EXTS.contains(&ext.as_str())
                })
                .filter_map(|e| e.path().file_stem().and_then(|s| s.to_str()).map(str::to_string))
                .collect()
        });
        !beside.iter().any(|other| other == keyed_stem)
    }
}

/// The game's states in `<states>/<system>/`: files named after its file name without (pocket-core, RetroArch) or with
/// its type (Dolphin, Azahar), followed by a state's ending ([`is_state_of`]).
pub fn states_of(system: &str, path: &Path, states: &Path) -> Vec<PathBuf> {
    let (Some(stem), Some(file)) = (path.file_stem().and_then(|s| s.to_str()), path.file_name().and_then(|s| s.to_str())) else { return Vec::new() };
    let mut dirs = vec![states.join(system)];
    if system == "nds" {
        let dsperate_dir = states.join("nds").join(".cores").join("dsperate");
        if dsperate_dir.is_dir() {
            dirs.push(dsperate_dir);
        }
    }
    // armGBA's moments of a Game Boy game (`armgba::state_base`).
    #[cfg(not(all(target_os = "android", not(feature = "handheld"))))]
    if crate::armgba::is_system(system) {
        let armgba_dir = states.join(system).join(".cores").join(crate::armgba::CORE);
        if armgba_dir.is_dir() {
            dirs.push(armgba_dir);
        }
    }
    let mut editions = Editions::of(path);
    let mut out: Vec<PathBuf> = dirs
        .into_iter()
        .flat_map(|dir| fs::read_dir(&dir).into_iter().flatten().flatten().map(|e| e.path()))
        .filter(|p: &PathBuf| p.is_file())
        .filter(|p| {
            p.file_name().and_then(|n| n.to_str()).is_some_and(|n| {
                [stem, file].into_iter().any(|base| {
                    is_state_of(n, base)
                        && match edition_key(n, base) {
                            // A patch edition's state: only with proof that the edition is this game's.
                            Some(key) => editions.owns(key, &n[..base.len() + 1 + KEY_LEN]),
                            None => true,
                        }
                })
            })
        })
        .collect();
    out.sort();
    out
}

/// The patch edition key (`patch-0123abcd`) right after `base` in a state's name, if any.
fn edition_key<'n>(name: &'n str, base: &str) -> Option<&'n str> {
    let key = name.strip_prefix(base)?.strip_prefix('.')?.get(..KEY_LEN)?;
    (key.starts_with("patch-") && key[6..].bytes().all(|b| b.is_ascii_hexdigit())).then_some(key)
}

/// Whether `name` is a state of the game whose name (stem or file name) is `base`: `base` and then exactly a state's
/// ending, so "Mario.pstate" is not a state of "Mario. Bros". Endings: `.pstate`, `.pstate1`…, `.pstate.auto`
/// (`.taken`, `.retry`), `.pstate.undo`; `.state`, `.state1`…, `.state.auto`; `.s00`…`.s99`, `.pocket-auto`,
/// `.pocket-undo`; `.auto.cst`, `.undo.cst`; each also with `.png`.
pub fn is_state_of(name: &str, base: &str) -> bool {
    let Some(mut rest) = name.strip_prefix(base) else { return false };
    // Isolated soft-patch states carry `.patch-<8hex>` right after the ROM stem.
    if let Some(after) = rest.strip_prefix(".patch-") {
        if after.len() >= 8 && after.as_bytes()[..8].iter().all(|b| b.is_ascii_hexdigit()) {
            rest = &after[8..];
        }
    }
    let rest = rest.strip_suffix(".png").unwrap_or(rest);
    let digits = |s: &str| s.chars().all(|c| c.is_ascii_digit());
    if let Some(r) = rest.strip_prefix(".pstate") {
        let r = r.trim_start_matches(|c: char| c.is_ascii_digit());
        // Strip strictly `.parked-<digits>-<digits>` (and optional `.png` / `.battery-unsaved` before it)
        // created by save-history restore, never matching another game whose name happens to contain `.parked-`.
        let r = match r.rsplit_once(".parked-") {
            Some((head, tail)) if tail.split_once('-').is_some_and(|(a, b)| !a.is_empty() && digits(a) && !b.is_empty() && digits(b)) => head,
            _ => r,
        };
        let r = r.strip_suffix(".battery-unsaved").unwrap_or(r);
        let r = r.strip_suffix(".png").unwrap_or(r);
        return matches!(r, "" | ".auto" | ".auto.taken" | ".auto.taken.retry" | ".auto.z" | ".auto.z.taken" | ".auto.z.taken.retry" | ".undo");
    }
    if let Some(r) = rest.strip_prefix(".state") {
        let r = r.trim_start_matches(|c: char| c.is_ascii_digit());
        return matches!(r, "" | ".auto");
    }
    if let Some(n) = rest.strip_prefix(".s") {
        return n.len() == 2 && digits(n);
    }
    matches!(rest, ".pocket-auto" | ".pocket-undo" | ".auto.cst" | ".undo.cst")
}

/// pocket-ui's pictures of the game: box art, screenshot and title screen, the frame kept at Quit.
fn pictures_of(system: &str, path: &Path, data: &Path) -> Vec<PathBuf> {
    let mut out = vec![crate::covers::cover_path(data, system, path)];
    out.extend(crate::game_pictures::Kind::ALL.iter().map(|k| crate::game_pictures::path(data, *k, system, path)));
    let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("unknown");
    out.push(data.join("frames").join(system).join(format!("{stem}.png")));
    out
}

/// The folder a game sits in when it is not a system's folder itself: removed afterwards if nothing is left in it.
fn own_folder(path: &Path, protected: &[PathBuf]) -> Option<PathBuf> {
    let dir = path.parent()?;
    (!protected.iter().any(|p| p.starts_with(dir))).then(|| dir.to_path_buf())
}

/// Bytes of every file under `dir` (links not followed).
fn tree_bytes(dir: &Path) -> u64 {
    let mut total = 0;
    let mut todo = vec![(dir.to_path_buf(), 0)];
    while let Some((d, depth)) = todo.pop() {
        for e in fs::read_dir(&d).into_iter().flatten().flatten() {
            let Ok(m) = e.metadata() else { continue };
            if m.is_dir() && depth < 16 {
                todo.push((e.path(), depth + 1));
            } else if m.is_file() {
                total += m.len();
            }
        }
    }
    total
}

/// Deletes what `plan` lists: the game (a folder with everything in it, except files that look like saves unless
/// `with_saves`), its pictures, and with `with_saves` its saves and states; then its own folder when it is empty.
/// Returns the bytes freed. Stops at the first file that can't be deleted, saying which; what went before is gone.
pub fn delete(plan: &Plan, with_saves: bool, protected: &[PathBuf]) -> Result<u64, String> {
    if with_saves {
        let hr = plan.history_root.clone().unwrap_or_else(crate::save_history::default_root);
        return crate::save_history::guard_external_save_write(&hr, |why| why, |guard| {
            delete_inner(plan, true, protected, Some((&hr, guard)))
        });
    }
    delete_inner(plan, false, protected, None)
}

fn delete_inner(
    plan: &Plan,
    with_saves: bool,
    protected: &[PathBuf],
    history_guard: Option<(&Path, &crate::save_history::ExternalWriteGuard<'_>)>,
) -> Result<u64, String> {
    // Held until everything is gone: a game that plays keeps all of it, the file it was started from too.
    let mut games = plan.bases.clone();
    games.extend(plan.states.iter().filter_map(|it| crate::moments::outside::game_of(&it.path)));
    let _locks = match &plan.data_dir {
        Some(data) if !games.is_empty() => match crate::moments::outside::lock_all_soon(data, &games.iter().map(PathBuf::as_path).collect::<Vec<_>>()) {
            Ok(Some(locks)) => locks,
            Ok(None) => return Err(crate::i18n::tr(crate::save_copy::SAVES_IN_USE).into()),
            Err(e) => return Err(format!("{} could not be deleted ({e}).", name(&games[0]))),
        },
        _ => Vec::new(),
    };
    let mut freed = 0;
    for it in &plan.game {
        if is_protected(&it.path, protected) {
            return Err(format!("{} is a folder on the SD card, not a game. Nothing more was deleted.", it.path.display()));
        }
        let gone = if it.path.is_dir() { remove_folder(&it.path, with_saves) } else { fs::remove_file(&it.path).map(|()| it.bytes) };
        match gone {
            Ok(n) => freed += n,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(format!("{} could not be deleted ({e}).", name(&it.path))),
        }
    }
    if with_saves {
        for it in plan.saves.iter().chain(&plan.states).chain(&plan.patches) {
            match fs::remove_file(&it.path) {
                Ok(()) => freed += it.bytes,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => return Err(format!("{} could not be deleted ({e}).", name(&it.path))),
            }
        }
        // Remove now-empty `patches/<stem>/` (and `patches/` if empty) after deleting patch files.
        // Never attempt to remove a ROM system folder itself when a patch sat beside the ROM.
        for it in &plan.patches {
            if let Some(dir) = it.path.parent() {
                let is_patches_dir = dir.file_name().is_some_and(|n| n.eq_ignore_ascii_case(crate::softpatch::PATCHES_DIR));
                let in_patches_dir = dir.parent().and_then(|p| p.file_name()).is_some_and(|n| n.eq_ignore_ascii_case(crate::softpatch::PATCHES_DIR));
                if (is_patches_dir || in_patches_dir) && !is_protected(dir, protected) {
                    let _ = fs::remove_dir(dir);
                    if in_patches_dir {
                        if let Some(patches_root) = dir.parent().filter(|p| !is_protected(p, protected)) {
                            let _ = fs::remove_dir(patches_root);
                        }
                    }
                }
            }
        }
        for (hr, sr, sp) in &plan.history_targets {
            let removed = match history_guard {
                Some((locked_hr, guard)) if locked_hr == hr.as_path() => guard.delete_game_history(sr, sp),
                _ => crate::save_history::delete_game_history(hr, sr, sp),
            };
            match removed {
                Ok(n) => freed += n,
                Err(e) => return Err(format!("save history could not be deleted ({e}).")),
            }
        }
    }
    for p in &plan.pictures {
        let _ = fs::remove_file(p);
    }
    if let (Some(data), Some(rom)) = (&plan.data_dir, plan.game.first()) {
        crate::softpatch::set_selected_choice(data, &rom.path, None);
    }
    if let Some(dir) = &plan.rom_dir {
        forget_in_gamelist(dir, &plan.game.iter().map(|i| i.path.clone()).collect::<Vec<_>>());
    }
    if let Some(dir) = &plan.own_folder {
        // Only when empty: remove_dir refuses anything else.
        let _ = fs::remove_dir(dir);
    }
    Ok(freed)
}

/// `<dir>/gamelist.xml` without the entries of `games`, and the media only they named (in `dir`) deleted. A gamelist
/// that can't be read or written stays as it is: the game is gone either way, and ES drops entries whose file is gone.
fn forget_in_gamelist(dir: &Path, games: &[PathBuf]) {
    let file = dir.join("gamelist.xml");
    let Ok(text) = fs::read_to_string(&file) else { return };
    let Some((kept, media)) = crate::gamelist::without_games(&text, dir, games) else { return };
    let tmp = dir.join(".gamelist.xml.pocket-ui");
    if let Err(e) = fs::write(&tmp, kept).and_then(|()| fs::rename(&tmp, &file)) {
        eprintln!("library: {} not written: {e}", file.display());
        let _ = fs::remove_file(&tmp);
        return;
    }
    for m in media {
        if m.is_file() && !is_save(&m) {
            let _ = fs::remove_file(m);
        }
    }
}

/// A game's folder: every file but saves (unless `with_saves`), then the folders left empty. The bytes it freed.
fn remove_folder(dir: &Path, with_saves: bool) -> std::io::Result<u64> {
    if with_saves {
        let bytes = tree_bytes(dir);
        return fs::remove_dir_all(dir).map(|()| bytes);
    }
    let mut freed = 0;
    let mut dirs = vec![dir.to_path_buf()];
    let mut i = 0;
    while i < dirs.len() && dirs.len() < 100_000 {
        for e in fs::read_dir(&dirs[i])?.flatten() {
            let (p, m) = (e.path(), e.metadata()?);
            if m.is_dir() {
                dirs.push(p);
            } else if !is_save(&p) {
                fs::remove_file(&p)?;
                freed += m.len();
            }
        }
        i += 1;
    }
    // Deepest first; a folder with a save left in it stays.
    for d in dirs.iter().rev() {
        let _ = fs::remove_dir(d);
    }
    Ok(freed)
}

fn name(p: &Path) -> String {
    p.file_name().map_or_else(|| p.display().to_string(), |n| n.to_string_lossy().into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::TestDir;

    struct Tree(crate::testutil::TestDir);

    impl Tree {
        fn new(tag: &str) -> Tree {
            let d = TestDir::new(&format!("gamefiles-{tag}"));
            fs::create_dir_all(&d).unwrap();
            Tree(d)
        }
        fn put(&self, rel: &str, bytes: usize) -> PathBuf {
            let p = self.0.join(rel);
            fs::create_dir_all(p.parent().unwrap()).unwrap();
            fs::write(&p, vec![b'x'; bytes]).unwrap();
            p
        }
        fn text(&self, rel: &str, text: &str) -> PathBuf {
            let p = self.0.join(rel);
            fs::create_dir_all(p.parent().unwrap()).unwrap();
            fs::write(&p, text).unwrap();
            p
        }
        fn has(&self, rel: &str) -> bool {
            self.0.join(rel).exists()
        }
        fn protected(&self) -> Vec<PathBuf> {
            ["roms", "roms/psx", "roms/gba", "roms/dos", "roms/savestates"].iter().map(|r| self.0.join(r)).collect()
        }
    }


    fn names(items: &[Item]) -> Vec<String> {
        items.iter().map(|i| name(&i.path)).collect()
    }

    #[test]
    fn states_are_matched_by_their_exact_ending_never_by_a_longer_name() {
        for n in [
            "Mario.pstate",
            "Mario.pstate3",
            "Mario.pstate.auto",
            "Mario.pstate.auto.z",
            "Mario.pstate.auto.z.taken.retry",
            "Mario.pstate.auto.z.png",
            "Mario.pstate.auto.png",
            "Mario.pstate.auto.taken",
            "Mario.pstate.auto.taken.retry",
            "Mario.pstate.undo.png",
            "Mario.state",
            "Mario.state2.png",
            "Mario.state.auto",
            "Mario.s01",
            "Mario.pocket-auto",
            "Mario.auto.cst",
        ] {
            assert!(is_state_of(n, "Mario"), "{n}");
        }
        for n in ["Mario. Bros.pstate", "Mario Kart.pstate", "Mario.srm", "Mario.pstatex", "Mario.s1", "Mario.s001", "Mario.png", "Mario"] {
            assert!(!is_state_of(n, "Mario"), "{n}");
        }
    }

    #[test]
    fn a_cue_goes_with_its_tracks_and_an_m3u_with_its_discs_and_their_tracks() {
        let t = Tree::new("multi");
        let cue = t.text("roms/psx/Racer.cue", "FILE \"Racer (Track 1).bin\" BINARY\nFILE \"RACER (TRACK 2).BIN\" BINARY\n");
        t.put("roms/psx/Racer (Track 1).bin", 1000);
        t.put("roms/psx/Racer (Track 2).bin", 500);
        t.put("roms/psx/Other.bin", 70);
        let got: Vec<String> = files_of(&cue).iter().map(|p| name(p)).collect();
        assert_eq!(got, ["Racer.cue", "Racer (Track 1).bin", "Racer (Track 2).bin"], "case ignored, the other game untouched");

        let m3u = t.text("roms/psx/Saga/Saga.m3u", "Saga (Disc 1).cue\n# note\nSaga (Disc 2).chd\nCD3/elsewhere.cue\n");
        t.text("roms/psx/Saga/Saga (Disc 1).cue", "FILE \"Saga (Disc 1).bin\" BINARY\n");
        t.put("roms/psx/Saga/Saga (Disc 1).bin", 300);
        t.put("roms/psx/Saga/Saga (Disc 2).chd", 200);
        let got: Vec<String> = files_of(&m3u).iter().map(|p| name(p)).collect();
        assert_eq!(got, ["Saga.m3u", "Saga (Disc 1).cue", "Saga (Disc 2).chd", "Saga (Disc 1).bin"], "a name with a folder is not followed");
    }

    #[test]
    fn delete_keeps_saves_and_states_unless_asked_and_takes_every_disc() {
        let t = Tree::new("delete");
        let m3u = t.text("roms/psx/Saga/Saga.m3u", "Saga (Disc 1).cue\nSaga (Disc 2).cue\n");
        for d in ["1", "2"] {
            t.text(&format!("roms/psx/Saga/Saga (Disc {d}).cue"), &format!("FILE \"Saga (Disc {d}).bin\" BINARY\n"));
            t.put(&format!("roms/psx/Saga/Saga (Disc {d}).bin"), 1000);
        }
        t.put("roms/psx/Saga/Saga.srm", 8);
        t.put("roms/psx/Saga/Saga.mcr", 128);
        t.put("roms/savestates/psx/Saga.pstate", 50);
        t.put("roms/savestates/psx/Saga.pstate.auto", 60);
        t.put("roms/savestates/psx/Saga.pstate.auto.png", 5);
        t.put("roms/savestates/psx/Saga II.pstate", 50);
        t.put("data/covers/psx/Saga.png", 3);
        let protected = t.protected();
        let places = Places { states: &t.0.join("roms/savestates"), data: &t.0.join("data"), protected: &protected, shared: false, shared_saves: false, saves_dir: None, history: None };
        let plan = plan("psx", &m3u, &places).unwrap();
        assert_eq!(plan.game.len(), 5);
        assert_eq!(plan.game_bytes(), 2000 + fs::metadata(&m3u).unwrap().len() + 2 * fs::metadata(t.0.join("roms/psx/Saga/Saga (Disc 1).cue")).unwrap().len());
        assert_eq!(names(&plan.saves), ["Saga.mcr", "Saga.srm"]);
        assert_eq!(names(&plan.states), ["Saga.pstate", "Saga.pstate.auto", "Saga.pstate.auto.png"], "not Saga II's");
        assert_eq!(plan.kept_bytes(), 8 + 128 + 50 + 60 + 5);
        assert_eq!(plan.own_folder.as_deref(), Some(t.0.join("roms/psx/Saga").as_path()));

        let freed = delete(&plan, false, &protected).unwrap();
        assert_eq!(freed, plan.game_bytes());
        for gone in ["roms/psx/Saga/Saga.m3u", "roms/psx/Saga/Saga (Disc 2).bin", "data/covers/psx/Saga.png"] {
            assert!(!t.has(gone), "{gone}");
        }
        for kept in ["roms/psx/Saga/Saga.srm", "roms/psx/Saga/Saga.mcr", "roms/savestates/psx/Saga.pstate", "roms/savestates/psx/Saga.pstate.auto", "roms/savestates/psx/Saga II.pstate"] {
            assert!(t.has(kept), "{kept} kept");
        }
        assert!(t.has("roms/psx/Saga"), "the folder stays while a save is in it");
    }

    /// 21.11.: a deleted game kept its entry in EmulationStation's gamelist.xml and the scraped pictures in the system
    /// folder (`images/`), so ES's own list and the card's space were left with a ghost. A multi-disc game: every disc and
    /// its entry go, the other game's entry and a picture both name stay, the saves stay.
    #[test]
    fn a_deleted_games_gamelist_entry_and_its_own_scraped_media_go_too() {
        let t = Tree::new("gamelist");
        let m3u = t.text("roms/psx/Saga/Saga.m3u", "Saga (Disc 1).chd\nSaga (Disc 2).chd\n");
        t.put("roms/psx/Saga/Saga (Disc 1).chd", 1000);
        t.put("roms/psx/Saga/Saga (Disc 2).chd", 1000);
        t.put("roms/psx/Saga.srm", 8);
        t.put("roms/psx/Other.chd", 70);
        t.put("roms/psx/images/Saga-image.png", 30);
        t.put("roms/psx/videos/Saga-video.mp4", 40);
        t.put("roms/psx/images/shared-logo.png", 5);
        t.put("roms/psx/images/Other-image.png", 30);
        let xml = "<?xml version=\"1.0\"?>\n<gameList>\n\t<game>\n\t\t<path>./Saga/Saga.m3u</path>\n\t\t<name>Saga</name>\n\t\t<image>./images/Saga-image.png</image>\n\t\t<video>./videos/Saga-video.mp4</video>\n\t\t<marquee>./images/shared-logo.png</marquee>\n\t</game>\n\t<game>\n\t\t<path>./Other.chd</path>\n\t\t<name>Other &amp; Co</name>\n\t\t<image>./images/Other-image.png</image>\n\t\t<marquee>./images/shared-logo.png</marquee>\n\t</game>\n</gameList>\n";
        t.text("roms/psx/gamelist.xml", xml);
        let protected = t.protected();
        let places = Places { states: &t.0.join("roms/savestates"), data: &t.0.join("data"), protected: &protected, shared: false, shared_saves: false, saves_dir: None, history: None };
        let plan = plan("psx", &m3u, &places).unwrap();
        assert_eq!(plan.rom_dir.as_deref(), Some(t.0.join("roms/psx").as_path()), "the system folder, not the game's own");
        delete(&plan, false, &protected).unwrap();
        for gone in ["roms/psx/Saga/Saga.m3u", "roms/psx/Saga/Saga (Disc 1).chd", "roms/psx/Saga/Saga (Disc 2).chd", "roms/psx/images/Saga-image.png", "roms/psx/videos/Saga-video.mp4"] {
            assert!(!t.has(gone), "{gone}");
        }
        for kept in ["roms/psx/Saga.srm", "roms/psx/Other.chd", "roms/psx/images/shared-logo.png", "roms/psx/images/Other-image.png"] {
            assert!(t.has(kept), "{kept} kept");
        }
        let left = fs::read_to_string(t.0.join("roms/psx/gamelist.xml")).unwrap();
        assert_eq!(left, "<?xml version=\"1.0\"?>\n<gameList>\n\t<game>\n\t\t<path>./Other.chd</path>\n\t\t<name>Other &amp; Co</name>\n\t\t<image>./images/Other-image.png</image>\n\t\t<marquee>./images/shared-logo.png</marquee>\n\t</game>\n</gameList>\n");
        assert!(!t.has("roms/psx/.gamelist.xml.pocket-ui"), "no temporary file left");
    }

    /// The gamelist reader's damaged cases: missing, empty, cut off inside the game's entry, Latin-1 (not UTF-8). The game
    /// goes every time; a gamelist that can't be read whole is left exactly as it was, never half rewritten.
    #[test]
    fn a_damaged_or_odd_gamelist_is_left_alone_and_the_game_still_goes() {
        let cut = "<gameList>\n  <game>\n    <path>./Tiny.gba</path>\n    <name>Ti";
        let latin1: &[u8] = b"<gameList>\n  <game>\n    <path>./Tiny.gba</path>\n    <desc>Caf\xe9</desc>\n  </game>\n</gameList>\n";
        for (case, bytes) in [("missing", None), ("empty", Some(&b""[..])), ("cut", Some(cut.as_bytes())), ("latin1", Some(latin1))] {
            let t = Tree::new(&format!("gamelist-{case}"));
            let rom = t.put("roms/gba/Tiny.gba", 10);
            if let Some(b) = bytes {
                fs::write(t.0.join("roms/gba/gamelist.xml"), b).unwrap();
            }
            let protected = t.protected();
            let places = Places { states: &t.0.join("roms/savestates"), data: &t.0.join("data"), protected: &protected, shared: false, shared_saves: false, saves_dir: None, history: None };
            let plan = plan("gba", &rom, &places).unwrap();
            delete(&plan, false, &protected).unwrap();
            assert!(!t.has("roms/gba/Tiny.gba"), "{case}: the game goes");
            assert_eq!(fs::read(t.0.join("roms/gba/gamelist.xml")).ok().as_deref(), bytes, "{case}: the gamelist as it was");
            assert!(!t.has("roms/gba/.gamelist.xml.pocket-ui"), "{case}");
        }
    }

    /// The Brick (and dArkOS): pocket-core keeps the saves in `POCKET_CORE_SAVE_DIR/<system>/`, not beside the game. "Delete
    /// too" found none there before (21.11. review): the sheet said "None found" while the save stayed. Now the plan
    /// asks the rule the web companion's saves and Pocket Sync use (`web::saves::save_dir`): the save there and the
    /// game's states (a slot and the Continue state) go with "Delete too" and stay with "Keep".
    #[test]
    fn on_the_brick_delete_too_finds_the_saves_in_their_own_folder() {
        for with_saves in [false, true] {
            let t = Tree::new(if with_saves { "brick-delete-too" } else { "brick-keep" });
            let rom = t.put("roms/gba/Tiny.gba", 100);
            t.put("saves/gba/Tiny.srm", 32);
            t.put("saves/gba/Tiny.rtc", 16);
            t.put("saves/gba/Other.srm", 32);
            t.put("roms/savestates/gba/Tiny.pstate1", 50);
            t.put("roms/savestates/gba/Tiny.pstate.auto", 60);
            let mut roots = crate::web::files::Roots::under(&t.0.join("roms"));
            roots.saves = Some(t.0.join("saves"));
            let saves_dir = crate::web::saves::save_dir(&roots, &rom);
            assert_eq!(saves_dir.as_deref(), Some(t.0.join("saves/gba").as_path()), "the shared rule");
            let protected = t.protected();
            let places = Places { states: &roots.states, data: &t.0.join("data"), protected: &protected, shared: false, shared_saves: false, saves_dir, history: None };
            let plan = plan("gba", &rom, &places).unwrap();
            assert_eq!(names(&plan.saves), ["Tiny.rtc", "Tiny.srm"], "found in the saves folder, not Other's");
            assert_eq!(names(&plan.states), ["Tiny.pstate.auto", "Tiny.pstate1"]);
            assert_eq!(plan.kept_bytes(), 32 + 16 + 50 + 60, "the sheet's \"Delete too\" size counts them");
            delete(&plan, with_saves, &protected).unwrap();
            assert!(!t.has("roms/gba/Tiny.gba"));
            for f in ["saves/gba/Tiny.srm", "saves/gba/Tiny.rtc", "roms/savestates/gba/Tiny.pstate1", "roms/savestates/gba/Tiny.pstate.auto"] {
                assert_eq!(t.has(f), !with_saves, "{f} with_saves={with_saves}");
            }
            assert!(t.has("saves/gba/Other.srm"), "another game's save stays");
        }
    }

    /// The card offers Delete only where the game's folder can be written (dArkOS binds the games read only).
    #[test]
    fn delete_is_offered_only_where_the_games_folder_can_be_written() {
        let t = Tree::new("writable");
        let rom = t.put("roms/gba/Tiny.gba", 10);
        assert!(can_delete(&rom));
        assert!(!can_delete(&t.0.join("roms/nowhere/Gone.gba")), "a folder that isn't there");
        assert!(!folder_writable(Path::new("/proc/self/fdinfo/no-such")));
        // A folder without write permission (as dArkOS's view is for pocket-ui); root may write anyway, so only then.
        if unsafe { libc::geteuid() } != 0 {
            use std::os::unix::fs::PermissionsExt;
            let dir = t.0.join("roms/gba");
            fs::set_permissions(&dir, fs::Permissions::from_mode(0o555)).unwrap();
            assert!(!can_delete(&rom), "read only");
            fs::set_permissions(&dir, fs::Permissions::from_mode(0o755)).unwrap();
        }
    }

    #[test]
    fn with_saves_everything_of_the_game_goes_and_its_empty_folder_too() {
        let t = Tree::new("all");
        let cue = t.text("roms/psx/Solo/Solo.cue", "FILE \"Solo.bin\" BINARY\n");
        t.put("roms/psx/Solo/Solo.bin", 400);
        t.put("roms/psx/Solo/Solo.srm", 8);
        t.put("roms/savestates/psx/Solo.state.auto", 30);
        let gba = t.put("roms/gba/Tiny.gba", 100);
        t.put("roms/gba/Tiny.sav", 64);
        t.put("roms/gba/Other.gba", 100);
        let protected = t.protected();
        let places = Places { states: &t.0.join("roms/savestates"), data: &t.0.join("data"), protected: &protected, shared: false, shared_saves: false, saves_dir: None, history: None };
        let plan = plan("psx", &cue, &places).unwrap();
        assert_eq!(plan.freed(true), plan.game_bytes() + 8 + 30);
        delete(&plan, true, &protected).unwrap();
        assert!(!t.has("roms/psx/Solo"), "nothing left: the folder goes");
        assert!(!t.has("roms/savestates/psx/Solo.state.auto"));
        assert!(t.has("roms/psx"), "the system's folder stays");

        let plan = super::plan("gba", &gba, &places).unwrap();
        assert_eq!(plan.own_folder, None, "a game in the system's folder leaves the folder alone");
        delete(&plan, false, &protected).unwrap();
        assert!(!t.has("roms/gba/Tiny.gba") && t.has("roms/gba/Tiny.sav") && t.has("roms/gba/Other.gba"));
    }

    #[test]
    fn a_folder_game_goes_whole_but_its_saves_stay_unless_asked() {
        let t = Tree::new("folder");
        t.put("roms/dos/Keen/KEEN.EXE", 900);
        t.put("roms/dos/Keen/data/LEVEL1.DAT", 300);
        t.put("roms/dos/Keen/SAVEGAM1.sav", 10);
        let protected = t.protected();
        let places = Places { states: &t.0.join("roms/savestates"), data: &t.0.join("data"), protected: &protected, shared: false, shared_saves: false, saves_dir: None, history: None };
        let plan = plan("dos", &t.0.join("roms/dos/Keen"), &places).unwrap();
        assert_eq!(plan.game_bytes(), 1210);
        assert_eq!(delete(&plan, false, &protected).unwrap(), 1200);
        assert!(!t.has("roms/dos/Keen/KEEN.EXE") && !t.has("roms/dos/Keen/data") && t.has("roms/dos/Keen/SAVEGAM1.sav"));
        assert_eq!(delete(&super::plan("dos", &t.0.join("roms/dos/Keen"), &places).unwrap(), true, &protected).unwrap(), 10);
        assert!(!t.has("roms/dos/Keen") && t.has("roms/dos"));
    }

    #[test]
    fn a_system_folder_or_a_missing_game_is_refused() {
        let t = Tree::new("refuse");
        t.put("roms/gba/A.gba", 1);
        let protected = t.protected();
        let places = Places { states: &t.0.join("roms/savestates"), data: &t.0.join("data"), protected: &protected, shared: false, shared_saves: false, saves_dir: None, history: None };
        assert!(plan("gba", &t.0.join("roms/gba"), &places).is_err());
        assert!(plan("gba", &t.0.join("roms"), &places).is_err());
        assert!(plan("gba", &t.0.join("roms/gba/Gone.gba"), &places).unwrap_err().contains("no longer"));
        let bad = Plan { game: vec![Item { path: t.0.join("roms/gba"), bytes: 1 }], ..Default::default() };
        assert!(delete(&bad, true, &protected).is_err());
        assert!(t.has("roms/gba/A.gba"));
    }

    #[test]
    fn saves_and_cards_are_recognised() {
        for p in ["/r/gba/A.srm", "/r/nds/B.SAV", "/r/psx/C.mcr", "/r/ps2/Mcd001.ps2", "/r/bios/GC/MemoryCard A.USA.raw", "/r/bios/GC/USA/01-GALE.gci", "/r/3ds/azahar/sdmc/x.bin"] {
            assert!(is_save(Path::new(p)), "{p}");
        }
        for p in ["/r/gba/A.gba", "/r/ps2/Game.iso", "/r/psx/C.bin", "/r/bios/scph5501.bin"] {
            assert!(!is_save(Path::new(p)), "{p}");
        }
    }

    #[test]
    fn a_game_sharing_its_file_name_takes_no_states_or_pictures_with_it() {
        let t = Tree::new("shared");
        let a = t.put("roms/gba/Alpha/Game.gba", 5);
        t.text("roms/gba/Beta/Game.gba", "other");
        t.put("roms/gba/Alpha/Game.srm", 8);
        let (slot, auto, ra) = (t.put("roms/savestates/gba/Game.pstate", 4), t.put("roms/savestates/gba/Game.pstate.auto", 4), t.put("roms/savestates/gba/Game.state", 4));
        let cover = t.put("data/covers/gba/Game.png", 3);
        let protected = t.protected();
        let places = Places { states: &t.0.join("roms/savestates"), data: &t.0.join("data"), protected: &protected, shared: true, shared_saves: false, saves_dir: None, history: None };
        let plan = plan("gba", &a, &places).unwrap();
        assert!(plan.states.is_empty() && plan.pictures.is_empty());
        assert_eq!(names(&plan.saves), ["Game.srm"], "the battery save beside it is its own");
        delete(&plan, true, &protected).unwrap();
        assert!(!a.exists() && !t.has("roms/gba/Alpha/Game.srm"));
        assert!(slot.exists() && auto.exists() && ra.exists() && cover.exists());
        assert!(t.has("roms/gba/Beta/Game.gba"));
    }

    #[test]
    fn delete_with_saves_keeps_shared_battery_save_and_history_for_remaining_twin() {
        // Same-folder twin (`Game.gba` + `Game.zip`) shares `Game.srm` and its history.
        let t = Tree::new("shared-same-dir");
        let a = t.put("roms/gba/Game.gba", 100);
        let b = t.put("roms/gba/Game.zip", 90);
        let sram = t.put("roms/gba/Game.srm", 32);
        let hist = t.0.join("roms/backup/pocket-ui-history");
        let roms = t.0.join("roms");
        let lim = crate::save_history::Limits { min_free_bytes: 0, ..Default::default() };
        crate::save_history::capture(&hist, &roms, &sram, b"OLD-TWIN", None, None, crate::save_history::Reason::BeforeOverwrite, 1000, lim).unwrap();

        let protected = t.protected();
        let places = Places {
            states: &t.0.join("roms/savestates"),
            data: &t.0.join("data"),
            protected: &protected,
            shared: true,
            shared_saves: true,
            saves_dir: None,
            history: Some((hist.clone(), roms.clone())),
        };
        let p = plan("gba", &a, &places).unwrap();
        assert!(p.saves.is_empty(), "shared save must not be deleted");
        assert!(p.history.is_empty() && p.history_targets.is_empty(), "shared history must not be deleted");
        delete(&p, true, &protected).unwrap();
        assert!(!a.exists(), "deleted ROM goes");
        assert!(b.exists(), "twin ROM stays");
        assert!(sram.exists(), "shared battery save stays for remaining twin");
        assert!(!crate::save_history::list_entries(&hist, &roms, &sram).is_empty(), "shared history stays for remaining twin");

        // Central `saves_dir` twin (`Alpha/Game.gba` + `Beta/Game.gba`) also keeps shared save and history.
        let t2 = Tree::new("shared-central");
        let a2 = t2.put("roms/gba/Alpha/Game.gba", 100);
        let sram2 = t2.put("saves/gba/Game.srm", 32);
        let hist2 = t2.0.join("saves/backup/pocket-ui-history");
        let saves_root = t2.0.join("saves");
        crate::save_history::capture(&hist2, &saves_root, &sram2, b"OLD-CENTRAL", None, None, crate::save_history::Reason::BeforeOverwrite, 1000, lim).unwrap();
        let protected2 = t2.protected();
        let places2 = Places {
            states: &t2.0.join("roms/savestates"),
            data: &t2.0.join("data"),
            protected: &protected2,
            shared: true,
            shared_saves: false,
            saves_dir: Some(t2.0.join("saves/gba")),
            history: Some((hist2.clone(), saves_root.clone())),
        };
        let p2 = plan("gba", &a2, &places2).unwrap();
        assert!(p2.saves.is_empty() && p2.history.is_empty() && p2.history_targets.is_empty());
        delete(&p2, true, &protected2).unwrap();
        assert!(!a2.exists() && sram2.exists());
        assert!(!crate::save_history::list_entries(&hist2, &saves_root, &sram2).is_empty());
    }

    #[test]
    fn delete_keeps_save_history_unless_with_saves_is_chosen() {
        for with_saves in [false, true] {
            let t = Tree::new(if with_saves { "hist-del-yes" } else { "hist-del-no" });
            let rom = t.put("roms/gba/Hero.gba", 100);
            let sram = t.put("roms/gba/Hero.srm", 32);
            let hist = t.0.join("roms/backup/pocket-ui-history");
            let roms = t.0.join("roms");
            let lim = crate::save_history::Limits { min_free_bytes: 0, ..Default::default() };
            crate::save_history::capture(&hist, &roms, &sram, b"OLD-HERO", None, None, crate::save_history::Reason::BeforeOverwrite, 1000, lim).unwrap();

            let protected = t.protected();
            let places = Places {
                states: &t.0.join("roms/savestates"),
                data: &t.0.join("data"),
                protected: &protected,
                shared: false,
                shared_saves: false,
                saves_dir: None,
                history: Some((hist.clone(), roms.clone())),
            };
            let p = plan("gba", &rom, &places).unwrap();
            assert!(!p.history.is_empty(), "history counted in delete plan");
            assert!(p.kept_bytes() > 32, "kept_bytes includes history");
            delete(&p, with_saves, &protected).unwrap();
            assert!(!rom.exists());
            assert_eq!(crate::save_history::list_entries(&hist, &roms, &sram).is_empty(), with_saves);
        }
        assert!(is_state_of("Foo.pstate.auto.z.parked-1795852800-0", "Foo"));
        assert!(is_state_of("Foo.pstate.auto.z.png.parked-1795852800-1", "Foo"));
        assert!(!is_state_of("Foo.pstate.parked-demo.pstate", "Foo"), "must not match another game's state");

        // Deleting a game with saves is refused while a save-history restore journal is pending.
        let t = Tree::new("hist-del-pending");
        let rom = t.put("roms/gba/Hero.gba", 100);
        let sram = t.put("roms/gba/Hero.srm", 32);
        let hist = t.0.join("roms/backup/pocket-ui-history");
        let roms = t.0.join("roms");
        fs::create_dir_all(&hist).unwrap();
        fs::write(hist.join(".restore-tx.json"), b"{}").unwrap();
        let protected = t.protected();
        let places = Places {
            states: &t.0.join("roms/savestates"),
            data: &t.0.join("data"),
            protected: &protected,
            shared: false,
            shared_saves: false,
            saves_dir: None,
            history: Some((hist.clone(), roms.clone())),
        };
        let p = plan("gba", &rom, &places).unwrap();
        assert!(delete(&p, true, &protected).is_err());
        assert!(rom.exists() && sram.exists(), "neither ROM nor save deleted while restore pending");
    }

    /// "Delete with saves" of a patched game takes its own editions' saves and states, never those of another game whose
    /// file name only looks like an edition of it (`Mario.patch-1234abcd.sfc`), whether or not that name's key happens to
    /// be one of this game's editions.
    #[test]
    fn deleting_with_saves_never_takes_another_games_save_that_looks_like_an_edition() {
        for (case, foreign_is_own_key) in [("other-key", false), ("same-key", true)] {
            let t = Tree::new(&format!("edition-owner-{case}"));
            let rom = t.put("roms/snes/Mario.sfc", 100);
            t.text("roms/snes/Mario.ips", "PATCH\0\0\0\0\x01ZEOF");
            let key = crate::softpatch::patch_key(&crate::softpatch::find(&rom)).unwrap();
            let foreign_stem = if foreign_is_own_key { format!("Mario.{key}") } else { "Mario.patch-1234abcd".to_string() };
            assert_ne!(foreign_is_own_key, foreign_stem.ends_with("1234abcd"));
            let foreign_rom = t.put(&format!("roms/snes/{foreign_stem}.sfc"), 90);
            let foreign_save = t.put(&format!("roms/snes/{foreign_stem}.srm"), 8);
            let foreign_state = t.put(&format!("roms/savestates/snes/{foreign_stem}.pstate.auto"), 8);
            let foreign_slot = t.put(&format!("roms/savestates/snes/{foreign_stem}.pstate1"), 8);
            let own_save = t.put("roms/snes/Mario.srm", 8);
            let own_state = t.put("roms/savestates/snes/Mario.pstate.auto", 8);
            // The hack's own save and moment, when no other game holds that name.
            let hack = (!foreign_is_own_key).then(|| (t.put(&format!("roms/snes/Mario.{key}.srm"), 8), t.put(&format!("roms/savestates/snes/Mario.{key}.pstate.auto"), 8)));
            let data = t.0.join("data");
            fs::create_dir_all(&data).unwrap();
            let protected = t.protected();
            let places = Places {
                states: &t.0.join("roms/savestates"),
                data: &data,
                protected: &protected,
                shared: false,
                shared_saves: false,
                saves_dir: None,
                history: None,
            };
            let p = plan("snes", &rom, &places).unwrap();
            delete(&p, true, &protected).unwrap();
            assert!(!rom.exists() && !own_save.exists() && !own_state.exists(), "{case}: the game and its own files go");
            if let Some((hack_save, hack_state)) = hack {
                assert!(!hack_save.exists() && !hack_state.exists(), "{case}: the hack's own save and moment go with it");
            }
            for f in [&foreign_rom, &foreign_save, &foreign_state, &foreign_slot] {
                assert!(f.exists(), "{case}: {} belongs to another game and stays", f.display());
            }
        }
    }

    #[test]
    fn deleting_a_patched_game_clears_patch_choice_and_removes_patch_folder_with_saves() {
        for with_saves in [false, true] {
            let t = Tree::new(&format!("patch-del-{with_saves}"));
            let rom = t.put("roms/snes/Chrono.sfc", 100);
            let pfile = t.put("roms/snes/patches/Chrono/German.bps", 40);
            let data = t.0.join("data");
            fs::create_dir_all(&data).unwrap();
            assert!(crate::softpatch::set_selected_choice(&data, &rom, Some("patches/Chrono/German.bps")));
            let protected = t.protected();
            let places = Places {
                states: &t.0.join("roms/savestates"),
                data: &data,
                protected: &protected,
                shared: false,
                shared_saves: false,
                saves_dir: None,
                history: None,
            };
            let p = plan("snes", &rom, &places).unwrap();
            assert_eq!(p.patches.len(), 1);
            delete(&p, with_saves, &protected).unwrap();
            assert!(!rom.exists());
            assert_eq!(crate::softpatch::selected_choice(&data, &rom), None, "softpatches.json entry cleared");
            assert_eq!(pfile.exists(), !with_saves, "patch files removed when with_saves is true");
            if with_saves {
                assert!(!t.0.join("roms/snes/patches/Chrono").exists(), "empty patches/<stem>/ removed");
            }
        }
    }

    /// A game that runs keeps its file and every state of it. Afterwards exactly what the plan lists goes.
    #[test]
    fn a_delete_takes_only_what_was_chosen() {
        let t = Tree::new("chosen");
        let rom = t.put("roms/gba/Alpha.gba", 100);
        t.put("roms/gba/Alpha.srm", 32);
        t.put("roms/gba/Beta.srm", 32);
        for name in ["Alpha.pstate", "Alpha.pstate.auto.z", "Alpha.pstate.auto.z.prev", "Beta.pstate.auto.z", "Alpha 2.pstate.auto.z", "Alpha.pstate.auto.z.held", ".pui-0123456789abcdef-1.out"] {
            t.put(&format!("roms/savestates/gba/{name}"), 64);
        }
        let data = t.0.join("data");
        let all = |t: &Tree| {
            let mut found = Vec::new();
            for dir in ["roms/gba", "roms/savestates/gba"] {
                found.extend(fs::read_dir(t.0.join(dir)).unwrap().flatten().map(|e| e.path()));
            }
            found.sort();
            found
        };
        let before = all(&t);
        let (states, protected) = (t.0.join("roms/savestates"), t.protected());
        let places = Places { states: &states, data: &data, protected: &protected, shared: false, shared_saves: false, saves_dir: None, history: None };
        let plan = plan("gba", &rom, &places).unwrap();
        let playing = crate::moments::outside::lock(&data, &states.join("gba/Alpha")).unwrap().unwrap();
        assert_eq!(delete(&plan, true, &protected), Err(crate::i18n::tr(crate::save_copy::SAVES_IN_USE).into()));
        assert_eq!(all(&t), before, "a game that runs loses nothing");
        drop(playing);
        delete(&plan, true, &protected).unwrap();
        let chosen: Vec<PathBuf> = plan.game.iter().chain(&plan.saves).chain(&plan.states).map(|i| i.path.clone()).collect();
        let names: Vec<_> = chosen.iter().map(|p| p.file_name().unwrap().to_str().unwrap()).collect();
        assert_eq!(names, ["Alpha.gba", "Alpha.srm", "Alpha.pstate", "Alpha.pstate.auto.z"]);
        assert_eq!(all(&t), before.into_iter().filter(|p| !chosen.contains(p)).collect::<Vec<_>>());
        for name in ["Beta.pstate.auto.z", "Alpha 2.pstate.auto.z"] {
            assert!(t.has(&format!("roms/savestates/gba/{name}")), "{name} is another game's");
        }
    }


    /// A game that plays keeps the file it was started from and its battery save, whether it has a state or not, with or
    /// without a patch.
    #[test]
    fn a_game_without_a_state_is_not_deleted_while_it_runs() {
        for (saves, playing) in [(false, "gba/Alpha"), (true, "gba/Alpha"), (true, "gba/Alpha.patch-0123abcd"), (true, "gba/.cores/armgba/Alpha")] {
            let t = Tree::new(&format!("lock-{saves}-{}", playing.len()));
            let rom = t.put("roms/gba/Alpha.gba", 100);
            t.put("roms/gba/Beta.gba", 100);
            if saves {
                t.put("roms/gba/Alpha.srm", 32);
            }
            let (states, data, protected) = (t.0.join("roms/savestates"), t.0.join("data"), t.protected());
            let places = Places { states: &states, data: &data, protected: &protected, shared: false, shared_saves: false, saves_dir: None, history: None };
            let plan = plan("gba", &rom, &places).unwrap();
            crate::moments::tests::locks::waits("delete", &data, &states.join(playing), &[&t.0.join("roms")], &mut || delete(&plan, saves, &protected).is_ok());
            assert!(!t.has("roms/gba/Alpha.gba") && !t.has("roms/gba/Alpha.srm") && t.has("roms/gba/Beta.gba"));
        }
    }
}
