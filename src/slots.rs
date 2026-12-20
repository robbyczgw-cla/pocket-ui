//! Save-state slots of pocket-core games, shared by pocket-ui's pause menu and pocket-core's hotkeys.
//!
//! Eight slots per game plus the auto-resume state. Slot 1 is the file pocket-core has always
//! written (`<stem>.pstate`), so existing saves stay where they are; slots 2 to 8 are
//! `<stem>.pstate1` … `<stem>.pstate7` (RetroArch counts its slots the same way: `.state`, `.state1`).
//! Every state has a `<file>.png` preview beside it. The slot a game last used is remembered in
//! `<data>/slots/<system>/<stem>`, so the menu and the hotkeys always agree.

use std::path::{Path, PathBuf};
use std::time::SystemTime;

use crate::image::{self, Image};

pub mod transaction;
pub mod undo;

pub const SLOTS: usize = 8;
pub const STATES_DIR: &str = "/storage/roms/savestates";

/// The folder of every game's states: `STATES_DIR` on the handhelds. `POCKETUI_STATES` moves it where there is no
/// pocket-core keep writing beside each other instead of into a folder that does not exist there.
pub fn states_dir() -> PathBuf {
    static DIR: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
    DIR.get_or_init(|| dir_from(std::env::var("POCKETUI_STATES").ok().as_deref())).clone()
}

fn dir_from(value: Option<&str>) -> PathBuf {
    match value.map(str::trim) {
        Some(v) if !v.is_empty() => PathBuf::from(v),
        _ => PathBuf::from(STATES_DIR),
    }
}

/// Whether the launcher moved the states folder (`POCKETUI_STATES` set to a real path): pocket-core's moments then
/// live in pocket-ui's own data even where the host owns the emulators, so `frozen::available` can use them there.
pub fn states_moved() -> bool {
    moved_from(std::env::var("POCKETUI_STATES").ok().as_deref())
}

fn moved_from(value: Option<&str>) -> bool {
    value.map(str::trim).is_some_and(|v| !v.is_empty())
}

/// `<states>/<system>/<stem>`: the common start of every file of one game. Prefer [`base_at`] where the ROM is known:
/// on Android two files with one name in a system are two games (`android_handheld::StateKeys`).
pub fn base(system: &str, stem: &str) -> PathBuf {
    resolved(system, stem, None)
}

/// [`base`] of the ROM at `rom`: the same folder on Linux; on Android the game of exactly this file, so a second
/// `Tetris.gb` on the card never shows the first one's moments.
pub fn base_at(system: &str, rom: &Path) -> PathBuf {
    resolved(system, rom.file_stem().and_then(|s| s.to_str()).unwrap_or_default(), Some(rom))
}

/// Moments for the selected core; DSperate never overwrites melonDS moments, armGBA never another core's.
pub fn base_for_core(system: &str, stem: &str, core: &str) -> PathBuf {
    for_core(base(system, stem), system, core)
}

/// [`base_for_core`] of the ROM at `rom` (see [`base_at`]).
pub fn base_for_core_at(system: &str, rom: &Path, core: &str) -> PathBuf {
    for_core(base_at(system, rom), system, core)
}

/// Applies the deterministic patch isolation key (`<stem>.patch-<8hex>`) to a state base path when `patches` is
/// non-empty, keeping each patch's save states, Continue, Before load, and Earlier history separate from the original.
pub fn apply_patch_key(base: PathBuf, patches: &[PathBuf]) -> PathBuf {
    let Some(key) = crate::softpatch::patch_key(patches) else { return base };
    let Some(name) = base.file_name().and_then(|n| n.to_str()) else { return base };
    base.with_file_name(crate::softpatch::stem_with_key(name, &key))
}

/// [`base_for_core_at`] isolated for `patches` (unchanged when `patches` is empty).
pub fn base_for_core_patched(system: &str, rom: &Path, core: &str, patches: &[PathBuf]) -> PathBuf {
    apply_patch_key(base_for_core_at(system, rom, core), patches)
}

/// [`for_core`] for a DS base, for tests: where a core's moments of the game at `base` live.
#[cfg(test)]
pub fn for_core_path_check(base: &Path, core: &str) -> PathBuf {
    for_core(base.to_path_buf(), "nds", core)
}

fn for_core(base: PathBuf, system: &str, core: &str) -> PathBuf {
    // Flycast owns the original Dreamcast paths, including on cards with both cores.
    if system == "dreamcast" && core == "nodosumi" {
        return base.parent().unwrap_or(Path::new("")).join(".cores/nodosumi")
            .join(base.file_name().unwrap_or_default());
    }
    if system=="nds" { return crate::ds::state_base(&base,core); }
    if system=="psx" { return crate::frozen_phone::swanstation_state_base(&base, core); }
    #[cfg(not(all(target_os = "android", not(feature = "handheld"))))]
    if crate::armgba::is_system(system) { return crate::armgba::state_base(&base, core); }
    base
}

/// What a resolver is asked: the system, the file's stem, and the ROM itself when the caller knows it.
pub type ResolverFn = dyn Fn(&str, &str, Option<&Path>) -> Option<PathBuf>;
type Resolver = Box<dyn Fn(&str, &str, Option<&Path>) -> Option<PathBuf> + Send + Sync>;
static RESOLVER: std::sync::OnceLock<Resolver> = std::sync::OnceLock::new();

fn resolved(system: &str, stem: &str, rom: Option<&Path>) -> PathBuf {
    base_with(RESOLVER.get().map(|f| &**f as &ResolverFn), system, stem, rom)
}

/// Before the first game is looked up: something else decides where a game's files are (Android's handheld view keeps them
/// in the player's `states/<key>/`, `android_handheld::StateKeys`). It answers None for a game it doesn't know.
pub fn set_resolver(resolver: impl Fn(&str, &str, Option<&Path>) -> Option<PathBuf> + Send + Sync + 'static) {
    let _ = RESOLVER.set(Box::new(resolver));
}

/// `base` with a resolver in front; None from it is Linux's folder.
pub fn base_with(resolver: Option<&dyn Fn(&str, &str, Option<&Path>) -> Option<PathBuf>>, system: &str, stem: &str, rom: Option<&Path>) -> PathBuf {
    resolver.and_then(|f| f(system, stem, rom)).unwrap_or_else(|| states_dir().join(system).join(stem))
}

fn with_suffix(base: &Path, suffix: &str) -> PathBuf {
    let mut p = base.as_os_str().to_owned();
    p.push(suffix);
    PathBuf::from(p)
}

/// State file of a slot (0-based; slot 0 is shown as "Slot 1").
pub fn state_path(base: &Path, slot: usize) -> PathBuf {
    match slot {
        0 => with_suffix(base, ".pstate"),
        n => with_suffix(base, &format!(".pstate{n}")),
    }
}

/// The auto-resume state, written on every exit.
pub fn auto_path(base: &Path) -> PathBuf {
    with_suffix(base, ".pstate.auto.z")
}

/// Auto, taken after a start, and optionally the retired retry. Newest actual quit wins across a downgrade;
/// current quits precede crash recovery points. The same order drives Continue, Load and the shelf's preview.
pub fn auto_candidates(auto: &Path, include_retry: bool) -> Vec<PathBuf> {
    let mut groups = vec![auto.to_path_buf()];
    if let Some(old) = crate::state_file::legacy_path(auto) { groups.push(old); }
    let mut out = Vec::new();
    for stage in 0..if include_retry { 3 } else { 2 } {
        let mut paths: Vec<PathBuf> = groups.iter().map(|p| match stage {
            0 => p.clone(), 1 => taken_auto_path(p), _ => retry_auto_path(p),
        }).collect();
        paths.sort_by_key(|p| std::cmp::Reverse(std::fs::metadata(p).and_then(|m| m.modified()).ok()));
        out.extend(paths);
    }
    out
}

/// The ordinary Auto name of a taken/retry moment; the preview stays there. Keeps non-UTF-8 game names intact.
pub fn auto_root(path: &Path) -> PathBuf {
    use std::os::unix::ffi::{OsStrExt, OsStringExt};
    let bytes = path.as_os_str().as_bytes();
    let root = bytes.strip_suffix(b".taken.retry").or_else(|| bytes.strip_suffix(b".taken")).unwrap_or(bytes);
    std::ffi::OsString::from_vec(root.to_vec()).into()
}

/// Preview names in the same order as actual resume candidates, each namespace only once.
pub fn auto_previews(auto: &Path) -> Vec<PathBuf> {
    let mut seen = std::collections::HashSet::new();
    auto_candidates(auto, false).into_iter().map(|p| preview_path(&auto_root(&p))).filter(|p| seen.insert(p.clone())).collect()
}

/// "Previous quit" (`states::Target::Prev`): the Continue a new Auto replaced, one step back ([`prepare_prev`]).
pub fn prev_path(auto: &Path) -> PathBuf {
    with_suffix(auto, ".prev")
}

/// The Continue a new Auto replaces, set aside before the write ([`prepare_prev`]) and made Previous quit only once the new
/// Auto is on the card ([`commit_prev`]); a write that fails drops what was set aside ([`abort_prev`]). Nothing the next
/// start or Load relies on moves before then (a move first left a crash or a full card without a
/// Continue, or without the older Previous quit).
#[derive(Debug, PartialEq)]
pub struct PrevPlan {
    /// The Continue now: Auto itself, or the one this session started from (`taken_auto_path`, retry), or a raw Auto of an
    /// older version, which the write retires (`auto_written`).
    from: PathBuf,
    /// A hard link of `from` when the write replaces that very file.
    staged: Option<PathBuf>,
    /// A copy of its picture, which the write replaces.
    picture: Option<PathBuf>,
}

/// Where [`prepare_prev`] keeps a Continue and its picture until [`commit_prev`].
fn staged_prev(auto: &Path) -> PathBuf {
    with_suffix(&prev_path(auto), ".new")
}

/// A second name for `from` at `to`: a hard link, no bytes copied. A card without links (exFAT) gets none: a copy of a
/// state of up to 40 MB could take the room the new one needs, so Previous quit waits there.
pub fn second_name(from: &Path, to: &Path) -> std::io::Result<()> {
    let _ = std::fs::remove_file(to);
    std::fs::hard_link(from, to)
}

/// Before a session's first new Auto (Quit or sleep): sets aside the Continue it replaces (Auto, or the one this session
/// started from; never a retry, which may be a state that couldn't be read). None when there is none, or it couldn't be
/// set aside (then Previous quit stays as it is).
pub fn prepare_prev(auto: &Path) -> Option<PrevPlan> {
    let from = auto_candidates(auto, false).into_iter().find(|p| p.is_file())?;
    let staged = if from == auto {
        let to = staged_prev(auto);
        if let Err(e) = second_name(&from, &to) {
            eprintln!("previous quit: couldn't keep {}: {e}", from.display());
            return None;
        }
        Some(to)
    } else {
        None
    };
    let picture = with_suffix(&staged_prev(auto), ".png");
    let picture = std::fs::copy(crate::state_file::resolve(&preview_path(&auto_root(&from))), &picture).is_ok().then_some(picture);
    Some(PrevPlan { from, staged, picture })
}

/// [`prepare_prev`] for a Continue that comes from elsewhere (RomM's, `romm_states`) and replaces the one here by one
/// rename: on a card without links (exFAT) the one here is copied aside instead (synced, its size checked), since it is
/// this Pocket's own play and no other copy of it is left. None when there is none; an error when there is one and it
/// couldn't be kept (neither linked nor copied whole): then the one here must not be replaced.
pub fn prepare_prev_kept(auto: &Path) -> std::io::Result<Option<PrevPlan>> {
    if let Some(plan) = prepare_prev(auto) {
        return Ok(Some(plan));
    }
    if !auto.is_file() {
        return Ok(None);
    }
    let to = staged_prev(auto);
    let copied = std::fs::copy(auto, &to).and_then(|n| std::fs::File::open(&to)?.sync_all().map(|_| n)).and_then(|n| {
        let len = std::fs::metadata(auto)?.len();
        if len == n {
            Ok(())
        } else {
            Err(std::io::Error::new(std::io::ErrorKind::InvalidData, format!("copied {n} of {len} bytes")))
        }
    });
    if let Err(e) = copied {
        let _ = std::fs::remove_file(&to);
        return Err(e);
    }
    let picture = with_suffix(&staged_prev(auto), ".png");
    let picture = std::fs::copy(preview_path(auto), &picture).is_ok().then_some(picture);
    Ok(Some(PrevPlan { from: auto.to_path_buf(), staged: Some(to), picture }))
}

/// The new Auto is on the card: what [`prepare_prev`] set aside becomes Previous quit, with its picture (the Previous quit
/// before it goes). Call before `auto_written`, which retires the taken and raw ones.
pub fn commit_prev(auto: &Path, plan: PrevPlan) {
    let prev = prev_path(auto);
    crate::fsutil::crash_point("previous quit");
    let moved = match &plan.staged {
        Some(staged) => std::fs::rename(staged, &prev),
        None => crate::state_file::move_file(&plan.from, &prev),
    };
    // The new Auto replaced the Continue already: what was set aside is the only copy of it left, so it stays where it is
    // (with its picture), never removed.
    if let Err(e) = moved {
        let kept = plan.staged.as_deref().unwrap_or(&plan.from);
        eprintln!("previous quit: couldn't move {} to {}: {e}; it stays at {}", plan.from.display(), prev.display(), kept.display());
        return;
    }
    match plan.picture {
        Some(picture) => {
            let _ = std::fs::rename(picture, preview_path(&prev));
        }
        // A picture of the Previous quit before doesn't belong to this one.
        None => {
            let _ = std::fs::remove_file(preview_path(&prev));
        }
    }
}

/// The new Auto didn't reach the card: what was set aside goes; the Continue and Previous quit are as they were.
pub fn abort_prev(plan: PrevPlan) {
    for path in plan.staged.into_iter().chain(plan.picture) {
        let _ = std::fs::remove_file(path);
    }
}

/// A Quit that kept the Continue (`freeze_guard`): the one this session started from (`resumed`: taken, or its retry after
/// a crash, `libretro::Core::resumed_ok`; else the taken one on the card) is the next start's again, as if it had never
/// been taken. Nothing changes when an Auto exists (a sleep wrote one, or the session didn't start from it: then it is
/// still there). Its file time is kept, so `libretro::Core::resume` still sees a battery save of this session as the
/// newer one.
pub fn untake(auto: &Path, resumed: Option<&Path>) {
    let candidates = auto_candidates(auto, false);
    if candidates.iter().any(|p| p.is_file() && !is_taken(p)) {
        return;
    }
    let Some(taken) = resumed.filter(|p| p.is_file()).map(Path::to_path_buf).or_else(|| candidates.into_iter().find(|p| p.is_file())) else { return };
    let back = auto_root(&taken);
    if let Err(e) = crate::fsutil::rename_no_replace(&taken, &back) {
        eprintln!("kept Continue: couldn't put {} back: {e}", taken.display());
    }
}

fn is_taken(path: &Path) -> bool {
    auto_root(path) != path
}

/// "Before load": the state a Load replaced, kept until the next Quit (`clear_undo`).
pub fn undo_path(base: &Path) -> PathBuf {
    with_suffix(base, ".pstate.undo")
}

/// Drops the "Before load" state and its preview: a Quit ends it.
pub fn clear_undo(base: &Path) {
    let undo = undo_path(base);
    let _ = std::fs::remove_file(preview_path(&undo));
    let _ = std::fs::remove_file(undo);
}

/// What a Load came to (`load_keeping_undo`).
#[derive(Debug, PartialEq)]
pub enum Loaded {
    /// The file couldn't be read: nothing changed.
    Unreadable,
    /// Nothing was loaded: the running moment could not be kept for undo.
    UndoUnavailable,
    Loaded,
    /// The core refused it, why; the game is as it was (or back at Before load).
    Refused(String),
    /// Both the load and the rollback were refused.
    RecoveryRequired,
}

/// pocket-core's Load of any state file (a slot, Auto, Before load, an earlier state): the file is read first, what
/// runs now is kept as Before load (`keep` takes the running game's state and hands it on to be written to the path it
/// is given, returning those bytes), then the state goes in (`load`). A core that gave up after putting part of the
/// state in place (its battery save among it) goes back to the Before load just kept (`back`), review. Loading
/// Before load itself swaps the two: its file was read before it was replaced.
pub fn load_keeping_undo(
    base: &Path,
    state: &Path,
    keep: impl FnOnce(&Path) -> Option<Vec<u8>>,
    load: impl FnOnce(&[u8]) -> Result<(), (bool, String)>,
    back: impl FnOnce(&[u8]) -> Result<(), (bool, String)>,
) -> Loaded {
    let Ok(data) = crate::state_file::read(state) else { return Loaded::Unreadable };
    let before = keep(&undo_path(base));
    load_bytes_keeping_undo(&data, before.as_deref(), load, back)
}

/// [`load_keeping_undo`] once the state to load is read and what ran is kept (`before`, None: it couldn't be taken):
/// nothing is loaded without a Before load to go back to. pocket-core keeps `before` in memory until the writer thread
/// has it on the card (`state_writer::BEFORE_LOAD`), so a Load right after a Save doesn't hold the game for the write
/// (Brick 30.11.2026: PSP up to 14.5 s).
pub fn load_bytes_keeping_undo(
    data: &[u8],
    before: Option<&[u8]>,
    load: impl FnOnce(&[u8]) -> Result<(), (bool, String)>,
    back: impl FnOnce(&[u8]) -> Result<(), (bool, String)>,
) -> Loaded {
    let Some(before) = before else { return Loaded::UndoUnavailable };
    let mut load = Some(load);
    let mut back = Some(back);
    match transaction::apply(data, before, |bytes| {
        if let Some(load) = load.take() { load(bytes) }
        else { back.take().unwrap()(bytes) }
    }) {
        Ok(()) => Loaded::Loaded,
        Err(error) if error.recovery => Loaded::RecoveryRequired,
        Err(error) => Loaded::Refused(error.message),
    }
}

/// Where the auto-resume state goes once a start has loaded it (`libretro::Core::resume`), so a crash in
/// that session can't bring it back.
pub fn taken_auto_path(auto: &Path) -> PathBuf {
    with_suffix(auto, ".taken")
}

/// Where a taken state goes when the start after a crash tries it once more (`libretro::Core::resume`).
pub fn retry_auto_path(auto: &Path) -> PathBuf {
    with_suffix(auto, ".taken.retry")
}

/// A new auto-resume state `auto` is on disk: the taken ones are history now (and up to 40 MB each).
pub fn auto_written(auto: &Path) {
    let mut retired = false;
    for path in [taken_auto_path(auto), retry_auto_path(auto)] {
        crate::fsutil::crash_point("retiring an older moment");
        retired |= std::fs::remove_file(&path).is_ok();
    }
    // A downgraded player must start from its battery save, never a stale raw quit point. Its own later raw writes
    // cannot touch the separate compressed moment. Only retire raw Auto after the new durable save succeeded.
    if let Some(old) = crate::state_file::legacy_path(auto) {
        for path in [old.clone(), taken_auto_path(&old), retry_auto_path(&old)] {
            retired |= std::fs::remove_file(path).is_ok();
        }
        let _ = std::fs::remove_file(battery_unsaved_path(&old));
        retired |= std::fs::remove_file(preview_path(&old)).is_ok();
    }
    if retired {
        if let Some(dir) = auto.parent() {
            if let Ok(dir) = std::fs::File::open(dir) { let _ = dir.sync_all(); }
        }
    }
}

/// An empty file beside the auto-resume state: the exit that wrote it couldn't write the battery save (a full or
/// failing card), so the state holds a newer one than the card (`libretro::Core::resume` lets it win then).
fn battery_unsaved_path(auto: &Path) -> PathBuf {
    with_suffix(auto, ".battery-unsaved")
}

/// After the auto-resume state `auto` was written: notes whether the battery save of that exit failed. Best effort
/// (an empty file needs no room for data); a note that can't be made leaves the old behaviour.
pub fn battery_unsaved(auto: &Path, unsaved: bool) {
    crate::fsutil::crash_point("battery note");
    let note = battery_unsaved_path(auto);
    if unsaved {
        let _ = std::fs::File::create(note);
    } else {
        let _ = std::fs::remove_file(note);
    }
}

/// Whether the exit that wrote `auto` couldn't write the battery save; the note is gone afterwards.
pub fn take_battery_unsaved(auto: &Path) -> bool {
    std::fs::remove_file(battery_unsaved_path(auto)).is_ok()
}

/// The newest state of the game that is already on the card (a slot, Before load, an Earlier or session-start state, the
/// one this session started from), for an exit that cannot write a new one (`exit_guard`). Empty files don't count.
pub fn newest_written(base: &Path) -> Option<PathBuf> {
    let mut candidates: Vec<PathBuf> = (0..SLOTS).map(|n| state_path(base, n)).collect();
    candidates.push(undo_path(base));
    // Earlier states exist only where pocket-core's timeline does (not in the Android player).
    #[cfg(not(target_os = "android"))]
    candidates.extend(crate::timeline::Name::all().map(|n| crate::timeline::path(base, n)));
    let auto = auto_path(base);
    candidates.push(taken_auto_path(&auto));
    if let Some(old) = crate::state_file::legacy_path(&auto) { candidates.push(taken_auto_path(&old)); }
    // A retry may be a failed or deliberately retired resume point. Never revive it.
    candidates
        .into_iter()
        .filter_map(|p| {
            let m = std::fs::metadata(&p).ok().filter(|m| m.is_file() && m.len() > 0)?;
            Some((m.modified().ok()?, p))
        })
        .max_by_key(|(at, _)| *at)
        .map(|(_, p)| p)
}

/// An exit save that cannot be written: the newest moment already on the card becomes the auto-resume state (a copy; the
/// slot stays what it is), unless that is the state the session started from, which the next start finds anyway
/// (`taken_auto_path`). Returns the file chosen.
pub fn resume_from_written(base: &Path) -> Option<PathBuf> {
    let auto = auto_path(base);
    if crate::state_file::exists(&auto) {
        return None;
    }
    let from = newest_written(base)?;
    if from == taken_auto_path(&auto) || from == retry_auto_path(&auto)
        || crate::state_file::legacy_path(&auto).is_some_and(|old| from == taken_auto_path(&old)) {
        return None;
    }
    // Open once: the background Earlier writer can atomically replace this path.
    // Bytes and timestamp must come from the same inode.
    use std::io::Read;
    let mut source = std::fs::File::open(&from).ok()?;
    let modified = source.metadata().ok()?.modified().ok()?;
    let mut data = Vec::new();
    source.read_to_end(&mut data).ok()?;
    data = crate::state_file::unpack(&from, data).ok()?;
    if data.is_empty() { return None; }
    // A stale failure marker must never make an older fallback authoritative.
    battery_unsaved(&auto, false);
    crate::state_file::write(&auto, &data).ok()?;
    // A copy is not a new capture. Preserve the clock used by Core::resume when
    // protecting newer battery saves. Keep the original resume as a fallback.
    use std::os::unix::fs::OpenOptionsExt;
    let stamp = std::fs::File::options().write(true).custom_flags(libc::O_NOFOLLOW).open(&auto)
        .and_then(|f| { f.set_modified(modified)?; f.sync_all() });
    if stamp.is_err() {
        let _ = std::fs::remove_file(&auto);
        return None;
    }
    if let Ok(png) = std::fs::read(preview_path(&from)) {
        let _ = crate::fsutil::replace_file(&preview_path(&auto), &png);
    }
    Some(from)
}

pub fn preview_path(state: &Path) -> PathBuf {
    with_suffix(state, ".png")
}

/// The saved picture of the save in `state` when it is that save's own: written with it (a card's clock may round it
/// up to 2 s below the save's). An older one is a picture an earlier save left behind (the new one couldn't be written):
/// it shows another moment, so None, as for a save without a picture. The pause menu and the lower display's deck both
/// show a slot's picture only through this.
pub fn own_preview(state: &Path) -> Option<PathBuf> {
    let modified = |p: &Path| std::fs::metadata(p).and_then(|m| m.modified()).ok();
    let pic = preview_path(state);
    let (saved, painted) = (modified(state)?, modified(&pic)?);
    (painted + std::time::Duration::from_secs(2) >= saved).then_some(pic)
}

/// When the slot was last written; None for an empty slot.
pub fn saved_at(base: &Path, slot: usize) -> Option<SystemTime> {
    std::fs::metadata(state_path(base, slot)).and_then(|m| m.modified()).ok()
}

/// Which of the slots hold a state.
pub fn filled(base: &Path) -> [bool; SLOTS] {
    std::array::from_fn(|i| state_path(base, i).exists())
}

/// A slot's preview image (None when it has none) and when it was saved; None for an empty slot.
pub fn load_preview(base: &Path, slot: usize) -> Option<(Option<Image>, SystemTime)> {
    let when = saved_at(base, slot)?;
    Some((image::load_png(&preview_path(&state_path(base, slot))), when))
}

/// Why Load can't take the pause menu's place `place` (the slots, then kept moments), as Linux's grey Load row says it
/// (`states::note`): an empty slot has nothing to load. None when there is a moment there. Android's player showed the
/// raw "No such file or directory (os error 2)" for an empty slot (13.11.2026).
pub fn load_refusal(filled: &[bool], place: usize) -> Option<String> {
    filled.get(place).is_some_and(|f| !f).then(|| format!("No save in slot {} yet", place + 1))
}

/// `slot` moved by `delta`, wrapping around the eight slots.
pub fn step(slot: usize, delta: i32) -> usize {
    (slot as i32 + delta).rem_euclid(SLOTS as i32) as usize
}

fn current_file(data_dir: &Path, system: &str, stem: &str) -> PathBuf {
    data_dir.join("slots").join(system).join(stem)
}

/// The slot this game used last (0-based); slot 1 for a game without one.
pub fn current(data_dir: &Path, system: &str, stem: &str) -> usize {
    std::fs::read_to_string(current_file(data_dir, system, stem)).ok().and_then(|s| s.trim().parse::<usize>().ok()).filter(|n| *n < SLOTS).unwrap_or(0)
}

pub fn set_current(data_dir: &Path, system: &str, stem: &str, slot: usize) {
    let file = current_file(data_dir, system, stem);
    let _ = crate::fsutil::write_atomic(&file, slot.to_string().as_bytes());
}

fn last_loaded_file(data_dir: &Path, system: &str, stem: &str) -> PathBuf {
    data_dir.join("slots").join(system).join(format!("{stem}.load"))
}

/// Wire name of the state this game loaded last ("auto", "undo", "prev", or "1".."8"); None if never recorded.
pub fn last_loaded_raw(data_dir: &Path, system: &str, stem: &str) -> Option<String> {
    std::fs::read_to_string(last_loaded_file(data_dir, system, stem))
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

/// Remembers the state this game loaded last so the pause menu's Load row can reopen on it.
pub fn set_last_loaded_raw(data_dir: &Path, system: &str, stem: &str, value: &str) {
    let file = last_loaded_file(data_dir, system, stem);
    let _ = crate::fsutil::write_atomic(&file, value.as_bytes());
}

/// The manual slot (0-based) this game loaded last, when the last load was a numbered slot.
pub fn last_loaded_slot(data_dir: &Path, system: &str, stem: &str) -> Option<usize> {
    let n = last_loaded_raw(data_dir, system, stem)?.parse::<usize>().ok()?;
    (1..=SLOTS).contains(&n).then_some(n - 1)
}

/// Remembers a numbered slot (0-based) as the last loaded state for this game.
pub fn set_last_loaded_slot(data_dir: &Path, system: &str, stem: &str, slot: usize) {
    if slot < SLOTS {
        set_last_loaded_raw(data_dir, system, stem, &(slot + 1).to_string());
    }
}

fn last_earlier_file(data_dir: &Path, system: &str, stem: &str) -> PathBuf {
    data_dir.join("slots").join(system).join(format!("{stem}.earlier"))
}

/// Wire name of the Earlier state this game loaded last (e.g. "earlier2", "started1").
pub fn last_earlier_raw(data_dir: &Path, system: &str, stem: &str) -> Option<String> {
    std::fs::read_to_string(last_earlier_file(data_dir, system, stem))
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

/// Remembers the Earlier state this game loaded last.
pub fn set_last_earlier_raw(data_dir: &Path, system: &str, stem: &str, value: &str) {
    let file = last_earlier_file(data_dir, system, stem);
    let _ = crate::fsutil::write_atomic(&file, value.as_bytes());
}

/// After a load by the shortcut (HOME + L1, one button from Save's HOME + R1): what was loaded, and the way back to what
/// ran just before (pause menu → Load → Before load). `slot`: 0-based.
pub fn quick_loaded(slot: usize) -> String {
    format!("Loaded slot {}. By mistake? Pause menu › Load › Before load takes you back.", slot + 1)
}

#[cfg(test)]
mod tests {
    /// 0.9 (#7): a load by the shortcut names the way back, in the pause menu's own words.
    #[test]
    fn a_load_by_the_shortcut_says_the_way_back() {
        let said = super::quick_loaded(1);
        assert_eq!(said, "Loaded slot 2. By mistake? Pause menu › Load › Before load takes you back.");
        assert!(!said.contains('!'));
    }
    use super::*;
    use crate::testutil::TestDir;

    /// Load on an empty slot of Android's pause menu showed "No such file or directory (os error 2)" (13.11.2026): an
    /// empty slot can't be loaded and says so, as Linux's grey Load row does; a filled slot and a kept moment can.
    #[test]
    fn an_empty_slot_can_t_be_loaded_and_says_so() {
        let mut filled = [false; SLOTS];
        filled[0] = true;
        assert_eq!(load_refusal(&filled, 1).as_deref(), Some("No save in slot 2 yet"));
        assert_eq!(load_refusal(&filled, 0), None, "a filled slot loads");
        assert_eq!(load_refusal(&filled, SLOTS), None, "a kept moment (after the slots) loads");
        assert_eq!(load_refusal(&filled, 1), Some(crate::states::note(crate::states::Target::Slot(2), None, false)), "Linux's words");
    }

    #[test]
    fn dreamcast_core_change_preserves_every_moment_and_its_preview() {
        use crate::timeline::{Kind, Name};
        let dir = TestDir::new("dreamcast-moments");
        let legacy = dir.join("roms/savestates/dreamcast/Game");
        let select = |core| for_core(legacy.clone(), "dreamcast", core);
        let files = |base: &Path| {
            let mut files: Vec<_> = (0..SLOTS).map(|i| state_path(base, i)).collect();
            files.extend([auto_path(base), prev_path(&auto_path(base)), undo_path(base),
                crate::timeline::path(base, Name { kind: Kind::Every, n: 1 })]);
            files
        };
        for (base, progress) in [(&legacy, "Flycast"), (&select("nodosumi"), "Nodosumi")] {
            for (i, path) in files(base).iter().enumerate() {
                crate::state_file::write(path, format!("{progress} {i}").as_bytes()).unwrap();
                std::fs::write(preview_path(path), progress).unwrap();
            }
        }
        for (core, progress) in [("flycast", "Flycast"), ("nodosumi", "Nodosumi")] {
            for (i, path) in files(&select(core)).iter().enumerate() {
                let expected = format!("{progress} {i}");
                if i == 0 { assert_eq!(std::fs::read(path).unwrap(), expected.as_bytes()); }
                assert_eq!(crate::state_file::read(path).unwrap(), expected.as_bytes());
                assert_eq!(std::fs::read(preview_path(path)).unwrap(), progress.as_bytes());
            }
        }
    }

    #[test]
    fn slot_one_is_the_file_that_always_existed() {
        let b = Path::new("/storage/roms/savestates/gbc/uCity");
        assert_eq!(state_path(b, 0), Path::new("/storage/roms/savestates/gbc/uCity.pstate"));
        assert_eq!(state_path(b, 1), Path::new("/storage/roms/savestates/gbc/uCity.pstate1"));
        assert_eq!(state_path(b, 7), Path::new("/storage/roms/savestates/gbc/uCity.pstate7"));
        assert_eq!(auto_path(b), Path::new("/storage/roms/savestates/gbc/uCity.pstate.auto.z"));
        assert_eq!(undo_path(b), Path::new("/storage/roms/savestates/gbc/uCity.pstate.undo"));
        assert_eq!(taken_auto_path(&auto_path(b)), Path::new("/storage/roms/savestates/gbc/uCity.pstate.auto.z.taken"));
        assert_eq!(retry_auto_path(&auto_path(b)), Path::new("/storage/roms/savestates/gbc/uCity.pstate.auto.z.taken.retry"));
        assert_eq!(preview_path(&state_path(b, 2)), Path::new("/storage/roms/savestates/gbc/uCity.pstate2.png"));
    }

    #[test]
    fn a_stuck_exit_resumes_from_the_newest_moment_on_the_card() {
        use std::time::{Duration, SystemTime};
        let dir = TestDir::new("stuck-exit");
        let b = dir.join("Game");
        let put = |p: PathBuf, bytes: &[u8], ago: u64| {
            std::fs::write(&p, bytes).unwrap();
            std::fs::File::options().write(true).open(&p).unwrap().set_modified(SystemTime::now() - Duration::from_secs(ago)).unwrap();
        };
        // The state this session started from (old), a slot saved in the session, an empty file (doesn't count).
        put(taken_auto_path(&auto_path(&b)), b"started", 600);
        put(state_path(&b, 0), b"slot1", 60);
        put(state_path(&b, 1), b"", 5);
        put(preview_path(&state_path(&b, 0)), b"png", 60);
        assert_eq!(newest_written(&b), Some(state_path(&b, 0)));
        assert_eq!(resume_from_written(&b), Some(state_path(&b, 0)));
        assert_eq!(crate::state_file::read(&auto_path(&b)).unwrap(), b"slot1");
        assert_eq!(std::fs::read(preview_path(&auto_path(&b))).unwrap(), b"png");
        // Both original recovery points stay; a second call changes nothing.
        assert!(state_path(&b, 0).exists() && taken_auto_path(&auto_path(&b)).exists());
        assert_eq!(std::fs::metadata(auto_path(&b)).unwrap().modified().unwrap(),
            std::fs::metadata(state_path(&b, 0)).unwrap().modified().unwrap());
        assert_eq!(resume_from_written(&b), None);
    }

    #[test]
    fn a_stuck_exit_does_not_revive_a_retired_retry_or_temporary_write() {
        let dir = TestDir::new("stuck-exit-retired");
        let b = dir.join("Game");
        std::fs::write(retry_auto_path(&auto_path(&b)), b"retired").unwrap();
        std::fs::write(dir.join("Game.pstate.123-0.tmp"), b"partial").unwrap();
        assert_eq!(newest_written(&b), None);
        assert_eq!(resume_from_written(&b), None);
    }

    #[test]
    fn a_stuck_exit_leaves_the_state_the_session_started_from_to_the_next_start() {
        let dir = TestDir::new("stuck-exit-taken");
        let b = dir.join("Game");
        std::fs::write(taken_auto_path(&auto_path(&b)), b"started").unwrap();
        assert_eq!(resume_from_written(&b), None);
        assert!(taken_auto_path(&auto_path(&b)).exists() && !auto_path(&b).exists());
        // Nothing at all: nothing to do.
        assert_eq!(resume_from_written(&dir.join("Other")), None);
    }

    #[test]
    fn a_quit_ends_before_load_but_leaves_every_slot_and_the_auto_state() {
        let dir = TestDir::new("undo");
        let b = dir.join("Game");
        for f in [undo_path(&b), preview_path(&undo_path(&b)), state_path(&b, 0), preview_path(&state_path(&b, 0)), auto_path(&b)] {
            std::fs::write(f, b"x").unwrap();
        }
        clear_undo(&b);
        assert!(!undo_path(&b).exists() && !preview_path(&undo_path(&b)).exists());
        assert!(state_path(&b, 0).exists() && preview_path(&state_path(&b, 0)).exists() && auto_path(&b).exists());
        clear_undo(&b);
    }

    /// A made-up machine: its state is a byte string; `refuse` makes the next load fail after (`true`) or before taking
    /// part of the state.
    struct Machine {
        state: std::cell::RefCell<Vec<u8>>,
        refuse: Option<bool>,
    }

    impl Machine {
        fn load_file(&self, base: &Path, file: &Path) -> Loaded {
            load_keeping_undo(
                base,
                file,
                |undo| std::fs::write(undo, &*self.state.borrow()).is_ok().then(|| self.state.borrow().clone()),
                |data| match self.refuse {
                    Some(reached) => {
                        if reached {
                            self.state.borrow_mut().truncate(1);
                        }
                        Err((reached, "the core refused it".into()))
                    }
                    None => {
                        *self.state.borrow_mut() = data.to_vec();
                        Ok(())
                    }
                },
                |before| { *self.state.borrow_mut() = before.to_vec(); Ok(()) },
            )
        }
    }

    #[test]
    fn save_safety_failed_undo_capture_blocks_any_mutating_load() {
        let dir = TestDir::new("load-no-undo");
        let target = dir.join("old");
        std::fs::write(&target, b"old progress").unwrap();
        let state = std::cell::RefCell::new(b"current progress".to_vec());
        let result = load_keeping_undo(&dir.join("Game"), &target, |_| None,
            |data| { *state.borrow_mut() = data.to_vec(); Ok(()) }, |_| panic!("nothing was loaded"));
        assert_eq!(*state.borrow(), b"current progress", "a full card must never permit an irreversible load");
        assert_ne!(result, Loaded::Loaded);
    }

    /// Brick 30.11.2026: a Load right after a Save held a PSP game 14.5 s, the synchronous Before load 5-10 s of it.
    /// Before load is now handed to the writer thread: the Load goes on with what ran in hand (it can be undone at once),
    /// before the card has it; the file lands afterwards, whole, with what ran.
    #[test]
    fn save_safety_a_load_goes_on_while_before_load_is_still_on_its_way() {
        use crate::state_writer::{Job, StateWriter, BEFORE_LOAD};
        use std::sync::atomic::{AtomicBool, Ordering};
        use std::sync::Arc;
        let dir = TestDir::new("load-undo-async");
        let b = dir.join("Game");
        let slot = state_path(&b, 0);
        std::fs::write(&slot, b"the slot's moment").unwrap();
        let hold = Arc::new(AtomicBool::new(true));
        let card = hold.clone();
        let w = StateWriter::start_with(move |j: &Job| {
            while card.load(Ordering::SeqCst) {
                std::thread::sleep(std::time::Duration::from_millis(2));
            }
            crate::state_writer::write(&j.path, &j.state, None)
        });
        let running = std::cell::RefCell::new(b"what ran".to_vec());
        let kept = std::cell::RefCell::new(None);
        let loaded = load_keeping_undo(&b, &slot,
            |undo| {
                let now = running.borrow().clone();
                w.submit(Job { path: undo.to_path_buf(), state: now.clone(), preview: None, slot: BEFORE_LOAD });
                *kept.borrow_mut() = Some(now.clone());
                Some(now)
            },
            |data| { *running.borrow_mut() = data.to_vec(); Ok(()) },
            |before| { *running.borrow_mut() = before.to_vec(); Ok(()) });
        assert_eq!(loaded, Loaded::Loaded, "the Load doesn't wait for the card");
        assert_eq!(*running.borrow(), b"the slot's moment");
        assert!(!undo_path(&b).exists() && w.pending(&undo_path(&b)), "Before load is still on its way");
        assert_eq!(kept.borrow().as_deref(), Some(&b"what ran"[..]), "what ran is in hand before the load");
        hold.store(false, Ordering::SeqCst);
        w.wait();
        assert_eq!(crate::state_file::read(&undo_path(&b)).unwrap(), b"what ran", "Before load lands whole");
        let done = w.finished();
        assert!(done.len() == 1 && done[0].slot == BEFORE_LOAD && done[0].result.is_ok(), "{done:?}");
    }

    #[test]
    fn every_load_keeps_what_ran_as_before_load_an_earlier_state_too() {
        let dir = TestDir::new("load-undo");
        let b = dir.join("Game");
        let earlier = crate::timeline::path(&b, crate::timeline::Name { kind: crate::timeline::Kind::Every, n: 2 });
        std::fs::write(&earlier, b"twelve minutes ago").unwrap();
        let m = Machine { state: std::cell::RefCell::new(b"now".to_vec()), refuse: None };
        assert_eq!(m.load_file(&b, &earlier), Loaded::Loaded);
        assert_eq!(*m.state.borrow(), b"twelve minutes ago");
        assert_eq!(std::fs::read(undo_path(&b)).unwrap(), b"now", "Before load holds what ran");
        // Load → Before load goes back, and the earlier moment is Before load now (a swap).
        assert_eq!(m.load_file(&b, &undo_path(&b)), Loaded::Loaded);
        assert_eq!(*m.state.borrow(), b"now");
        assert_eq!(std::fs::read(undo_path(&b)).unwrap(), b"twelve minutes ago");
        // A core that gives up half-way goes back to the moment just kept; one that refuses at once is left alone.
        let m = Machine { state: std::cell::RefCell::new(b"playing".to_vec()), refuse: Some(true) };
        assert_eq!(m.load_file(&b, &earlier), Loaded::Refused("the core refused it".into()));
        assert_eq!(*m.state.borrow(), b"playing");
        // A file that can't be read changes nothing, Before load included.
        let before = std::fs::read(undo_path(&b)).unwrap();
        assert_eq!(m.load_file(&b, &dir.join("gone")), Loaded::Unreadable);
        assert_eq!(std::fs::read(undo_path(&b)).unwrap(), before);
    }

    #[test]
    fn the_states_folder_moves_only_with_pocketui_states() {
        assert_eq!(dir_from(None), Path::new("/storage/roms/savestates"), "the handhelds keep their folder");
        assert_eq!(dir_from(Some("  ")), Path::new("/storage/roms/savestates"), "an empty value moves nothing");
        assert_eq!(dir_from(Some("/data/pocket-ui/savestates")), Path::new("/data/pocket-ui/savestates"));
        assert_eq!(states_dir(), Path::new(STATES_DIR), "no variable in the test process");
        assert!(!moved_from(None) && !moved_from(Some("  ")), "unset or empty: not moved");
        assert!(moved_from(Some("/data/pocket-ui/savestates")), "a custom launcher's value: moved");
    }

    #[test]
    fn dots_in_game_names_stay_in_the_name() {
        let b = base("snes", "Super Mario World (U) [!].v1.1");
        assert_eq!(state_path(&b, 3).file_name().unwrap(), "Super Mario World (U) [!].v1.1.pstate3");
    }

    #[test]
    fn stepping_wraps_both_ways() {
        assert_eq!(step(0, -1), 7);
        assert_eq!(step(7, 1), 0);
        assert_eq!(step(3, 1), 4);
        assert_eq!(step(3, -1), 2);
    }

    #[test]
    fn current_slot_survives_and_bad_files_mean_slot_one() {
        let dir = TestDir::new("slots");
        assert_eq!(current(&dir, "gbc", "Game"), 0);
        set_current(&dir, "gbc", "Game", 5);
        assert_eq!(current(&dir, "gbc", "Game"), 5);
        assert_eq!(current(&dir, "gba", "Game"), 0, "per console");
        assert_eq!(current(&dir, "gbc", "Other"), 0, "per game");
        std::fs::write(dir.join("slots/gbc/Game"), "42").unwrap();
        assert_eq!(current(&dir, "gbc", "Game"), 0, "out of range");
        std::fs::write(dir.join("slots/gbc/Game"), "junk").unwrap();
        assert_eq!(current(&dir, "gbc", "Game"), 0);
    }

    #[test]
    fn filled_and_saved_at_follow_the_files() {
        let dir = TestDir::new("slotfiles");
        let b = dir.join("Game");
        assert_eq!(filled(&b), [false; SLOTS]);
        assert!(saved_at(&b, 0).is_none() && load_preview(&b, 0).is_none());
        std::fs::write(state_path(&b, 0), b"x").unwrap();
        std::fs::write(state_path(&b, 4), b"x").unwrap();
        let f = filled(&b);
        assert!(f[0] && f[4] && !f[1] && !f[7]);
        assert!(saved_at(&b, 4).is_some());
        let (img, _) = load_preview(&b, 4).expect("a filled slot loads even without a preview");
        assert!(img.is_none());
    }

    /// Previous quit: the Continue a new Auto replaces goes one step back with its picture, only once the new Auto is on
    /// the card; a write that fails (or a crash before it) leaves the Continue and the older Previous quit as they were.
    #[test]
    fn previous_quit_follows_only_a_written_auto() {
        let dir = TestDir::new("prev-rotate");
        let auto = auto_path(&dir.join("Game"));
        let prev = prev_path(&auto);
        assert_eq!(prepare_prev(&auto), None, "no Continue yet: nothing to keep");
        crate::state_file::write(&auto, b"monday").unwrap();
        std::fs::write(preview_path(&auto), b"monday png").unwrap();
        crate::state_file::write(&prev, b"sunday").unwrap();

        // The write fails (a full card): everything stays.
        let plan = prepare_prev(&auto).unwrap();
        assert_eq!(crate::state_file::read(&auto).unwrap(), b"monday", "nothing moved before the write");
        abort_prev(plan);
        assert_eq!(crate::state_file::read(&auto).unwrap(), b"monday");
        assert_eq!(crate::state_file::read(&prev).unwrap(), b"sunday", "the older Previous quit stays");
        assert!(!staged_prev(&auto).exists());

        // The write goes through (it replaces Auto, as state_writer's atomic write does): monday is Previous quit now.
        let plan = prepare_prev(&auto).unwrap();
        crate::state_file::write(&auto, b"tuesday").unwrap();
        std::fs::write(preview_path(&auto), b"tuesday png").unwrap();
        commit_prev(&auto, plan);
        auto_written(&auto);
        assert_eq!(crate::state_file::read(&prev).unwrap(), b"monday");
        assert_eq!(std::fs::read(preview_path(&prev)).unwrap(), b"monday png");
        assert_eq!(crate::state_file::read(&auto).unwrap(), b"tuesday");

        // The session started from it (taken): that one becomes Previous quit after the write, and the taken name goes.
        std::fs::rename(&auto, taken_auto_path(&auto)).unwrap();
        let plan = prepare_prev(&auto).unwrap();
        assert!(taken_auto_path(&auto).exists(), "a crash now still finds the taken Continue");
        crate::state_file::write(&auto, b"wednesday").unwrap();
        commit_prev(&auto, plan);
        auto_written(&auto);
        assert_eq!(crate::state_file::read(&prev).unwrap(), b"tuesday");
        assert_eq!(std::fs::read(preview_path(&prev)).unwrap(), b"tuesday png", "the taken one's picture, kept before the write replaced it");
        assert!(!taken_auto_path(&auto).exists());
        let set = crate::states::StateSet::pocket_core(&dir.join("Game"));
        assert_eq!(set.path(crate::states::Target::Prev), Some(prev.as_path()));
    }

    /// The new Auto is on the card but what was set aside can't become Previous quit (something in the way): it stays where
    /// it is, the only copy of the Continue before, never removed.
    #[test]
    fn a_previous_quit_that_cant_move_in_is_never_removed() {
        let dir = TestDir::new("prev-kept-on-failed-move");
        let auto = auto_path(&dir.join("Game"));
        crate::state_file::write(&auto, b"monday").unwrap();
        std::fs::write(preview_path(&auto), b"monday png").unwrap();
        let monday = std::fs::read(&auto).unwrap();
        let plan = prepare_prev(&auto).unwrap();
        crate::state_file::write(&auto, b"tuesday").unwrap();
        let prev = prev_path(&auto);
        std::fs::create_dir_all(prev.join("in the way")).unwrap();
        commit_prev(&auto, plan);
        assert_eq!(std::fs::read(staged_prev(&auto)).ok(), Some(monday), "monday is still on the card");
        assert_eq!(crate::state_file::read(&auto).unwrap(), b"tuesday");
    }

    /// A Quit that kept the Continue: the taken one is Continue's again, with its time; an Auto already there wins.
    #[test]
    fn untake_gives_continue_back_its_moment() {
        let dir = TestDir::new("prev-untake");
        let auto = auto_path(&dir.join("Game"));
        crate::state_file::write(&auto, b"good").unwrap();
        let old = std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_700_000_000);
        std::fs::File::options().write(true).open(&auto).unwrap().set_modified(old).unwrap();
        std::fs::rename(&auto, taken_auto_path(&auto)).unwrap();
        untake(&auto, None);
        assert_eq!(crate::state_file::read(&auto).unwrap(), b"good");
        assert!(!taken_auto_path(&auto).exists());
        assert_eq!(std::fs::metadata(&auto).unwrap().modified().unwrap(), old, "its time stays: a newer battery save still wins");
        // A sleep wrote an Auto in this session: that one is newer and stays.
        std::fs::rename(&auto, taken_auto_path(&auto)).unwrap();
        crate::state_file::write(&auto, b"slept").unwrap();
        untake(&auto, None);
        assert_eq!(crate::state_file::read(&auto).unwrap(), b"slept");
        assert!(taken_auto_path(&auto).exists());
        // A session that started from the retry after a crash: that one comes back.
        std::fs::remove_file(&auto).unwrap();
        std::fs::remove_file(taken_auto_path(&auto)).unwrap();
        crate::state_file::write(&retry_auto_path(&auto), b"retried").unwrap();
        untake(&auto, Some(&retry_auto_path(&auto)));
        assert_eq!(crate::state_file::read(&auto).unwrap(), b"retried");
        assert!(!retry_auto_path(&auto).exists());
    }

    #[test]
    fn last_loaded_slot_and_earlier_remember_per_game_and_stay_isolated() {
        let dir = TestDir::new("last-loaded-per-game");
        assert_eq!(last_loaded_slot(&dir, "snes", "Chrono"), None);
        assert_eq!(last_earlier_raw(&dir, "snes", "Chrono"), None);
        set_last_loaded_slot(&dir, "snes", "Chrono", 4);
        set_last_earlier_raw(&dir, "snes", "Chrono", "earlier3");
        assert_eq!(last_loaded_slot(&dir, "snes", "Chrono"), Some(4));
        assert_eq!(last_earlier_raw(&dir, "snes", "Chrono").as_deref(), Some("earlier3"));
        // Different game or system stays isolated.
        assert_eq!(last_loaded_slot(&dir, "snes", "Mario"), None);
        assert_eq!(last_loaded_slot(&dir, "gba", "Chrono"), None);
        assert_eq!(last_earlier_raw(&dir, "snes", "Mario"), None);
    }
}
