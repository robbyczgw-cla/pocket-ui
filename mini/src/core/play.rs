//! The player's run: `pocket-mini --play --core <so> --rom <game> --title <name> --system <tag>`, started by the shelf
//! in its own place (`exec`). The core is opened and the game loaded before anything is shown; whatever fails there
//! hands the game to the system's own launcher ([`plan`], [`fallback`]) as if the player were off.
//!
//! Each frame: the buttons read without waiting ([`Pad`]: MENU let go alone opens the pause menu, MENU + R2 turns
//! fast forward on and off, MENU held with other buttons is the system's (volume, brightness) and reaches neither the
//! game nor us), one `retro_run` (two or three when fast-forwarding, only the last one's picture made), the picture
//! scaled onto the screen and the frame paced to the core's rate. The sound goes to the player process of the UI
//! sounds' way (`sound::Stream`), resampled to the device's rate, its speed nudged by how full the pipe is (at most
//! half a percent) so it never runs dry or over; none in the pause menu or while fast-forwarding.
//!
//! The battery save is written whenever the game changed it (looked at every five seconds), when the game ends,
//! and on SIGTERM or SIGINT (power off), never over a file it could not read whole (`saves::Sram`). With it a resume
//! point of our own (`core_rewind::AutoResumeStore`, bound to this game file and this core build), loaded at the next
//! start when it is newer than the battery save; RetroArch's `.state.auto` is RetroArch's alone and never touched.
//! Every state that goes into the core ([`load_state_guarded`]) has the core's state and battery memory saved first:
//! one the core refuses leaves the game as it was (or restarted from its battery save), never with half a state.
//! Back to the shelf: this program again, in the player's place.
//!
//! A start that falls over (a core crashing) is told apart at the next start by a mark written before the core is
//! opened ([`Phase`], `play-running`; the app's `launch.sh` brings the shelf back and keeps the mark as
//! `play-crashed`): a game whose core fell over while loading goes to the system's launcher once, one that fell over
//! on its resume point starts from its battery save.

use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering::Relaxed;
use std::time::{Duration, Instant};

use pocket_ui::gfx::Canvas;

use super::clock::GameClock;
use super::host::{self, pad, Core, Dirs, Refusal};
use super::menu::{self, Action, Look, Pause};
use super::saves::{self, Paths, Sram};
use super::Prefs;
use crate::core_registry;
use crate::core_rewind::{self, AutoIdentity, AutoRefusal, AutoResumeStore, MicroRewind};
use crate::core_video::BlitPlan;
use crate::input::{Event, Key};
use crate::savecare::{Battery, SavePrompt};

/// What the shelf hands the player: the core, the game and what the shelf knows of it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Request {
    pub core: PathBuf,
    pub rom: PathBuf,
    pub title: String,
    pub system: String,
    pub cover: Option<PathBuf>,
    /// The card, when the shelf was given one (`--sd`; the host's simulations).
    pub sd: Option<String>,
}

impl Request {
    /// The player's arguments, the program's name not included.
    pub fn args(&self) -> Vec<String> {
        let mut a = vec![super::PLAY_ARG.to_string()];
        let mut put = |k: &str, v: String| {
            a.push(k.to_string());
            a.push(v);
        };
        put("--core", self.core.display().to_string());
        put("--rom", self.rom.display().to_string());
        put("--title", self.title.clone());
        put("--system", self.system.clone());
        if let Some(c) = &self.cover {
            put("--cover", c.display().to_string());
        }
        if let Some(sd) = &self.sd {
            put("--sd", sd.clone());
        }
        a
    }

    pub fn parse(args: &[String]) -> Option<Request> {
        let get = |k: &str| crate::arg(args, k);
        let rom = PathBuf::from(get("--rom")?);
        // No title given: the game's file name, never an empty header.
        let title = get("--title").filter(|t| !t.trim().is_empty()).unwrap_or_else(|| rom.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default());
        Some(Request {
            core: PathBuf::from(get("--core")?),
            rom,
            title,
            system: get("--system").unwrap_or_default(),
            cover: get("--cover").map(PathBuf::from),
            sd: get("--sd"),
        })
    }
}

/// The RetroPad bit of a button.
fn bit(k: Key) -> u16 {
    let id = match k {
        Key::Up => pad::UP,
        Key::Down => pad::DOWN,
        Key::Left => pad::LEFT,
        Key::Right => pad::RIGHT,
        Key::A => pad::A,
        Key::B => pad::B,
        Key::X => pad::X,
        Key::Y => pad::Y,
        Key::L => pad::L,
        Key::R => pad::R,
        Key::L2 => pad::L2,
        Key::R2 => pad::R2,
        Key::Start => pad::START,
        Key::Select => pad::SELECT,
        Key::Menu | Key::Power => return 0,
    };
    1 << id
}

/// What a button event asks of the player besides the game's buttons.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PadOut {
    None,
    Pause,
    FastForward,
    Rewind,
}

/// The buttons as the game sees them, and MENU's meaning (as on the shelf: alone it is ours, with others the system's).
#[derive(Clone, Debug, Default)]
pub struct Pad {
    held: u16,
    menu_down: bool,
    combo: bool,
    l2_rewind: bool,
    pressed: u32,
}

impl Pad {
    pub fn fresh(&mut self, e: Event) -> bool {
        let bit = 1u32 << e.key as u32;
        match e.value {
            1 => {
                self.pressed |= bit;
                true
            }
            0 => {
                self.pressed &= !bit;
                true
            }
            _ => self.pressed & bit != 0 && matches!(e.key, Key::Up | Key::Down | Key::Left | Key::Right),
        }
    }

    pub fn feed(&mut self, e: Event) -> PadOut {
        match (e.key, e.value) {
            (Key::Power, _) => PadOut::None,
            (Key::Menu, 1) => {
                self.menu_down = true;
                self.combo = false;
                self.l2_rewind = false;
                PadOut::None
            }
            (Key::Menu, 0) => {
                let alone = self.menu_down && !self.combo;
                self.menu_down = false;
                self.l2_rewind = false;
                if alone { PadOut::Pause } else { PadOut::None }
            }
            (Key::Menu, _) => PadOut::None,
            (k, v) if self.menu_down => {
                if v == 0 {
                    self.held &= !bit(k);
                    if k == Key::L2 {
                        self.l2_rewind = false;
                    }
                    return PadOut::None;
                }
                if v == 1 {
                    self.combo = true;
                    if k == Key::R2 {
                        return PadOut::FastForward;
                    }
                    if k == Key::L2 {
                        self.l2_rewind = true;
                        return PadOut::Rewind;
                    }
                }
                PadOut::None
            }
            (k, 0) => {
                self.held &= !bit(k);
                PadOut::None
            }
            (k, _) => {
                self.held |= bit(k);
                PadOut::None
            }
        }
    }

    /// True while MENU + L2 is held for continuous rewind.
    pub fn rewinding(&self) -> bool {
        self.menu_down && self.l2_rewind
    }

    /// What the game gets: nothing while MENU is held.
    pub fn bits(&self) -> u16 {
        if self.menu_down { 0 } else { self.held }
    }

    /// Everything let go (after the pause menu, after the handheld slept).
    pub fn release_all(&mut self) {
        *self = Pad::default();
    }
}

/// Linear resampling of interleaved stereo, carried across frames.
#[derive(Default)]
pub struct Resampler {
    pos: f64,
    prev: [i16; 2],
    pub out: Vec<i16>,
}

impl Resampler {
    /// `input` resampled with `step` input frames per output frame, into `self.out`.
    pub fn run(&mut self, input: &[i16], step: f64) {
        self.out.clear();
        let n = input.len() / 2;
        if n == 0 || step <= 0.0 {
            return;
        }
        let at = |i: isize, ch: usize| -> f64 { if i < 0 { self.prev[ch] as f64 } else { input[i as usize * 2 + ch] as f64 } };
        if self.pos < -1.0 {
            self.pos = -1.0;
        }
        while self.pos < (n - 1) as f64 {
            let i = self.pos.floor();
            let f = self.pos - i;
            let i = i as isize;
            for ch in 0..2 {
                let (a, b) = (at(i, ch), at(i + 1, ch));
                self.out.push((a + (b - a) * f).round().clamp(-32768.0, 32767.0) as i16);
            }
            self.pos += step;
        }
        self.pos -= n as f64;
        self.prev = [input[(n - 1) * 2], input[(n - 1) * 2 + 1]];
    }
}

/// A game being played: the core with its files, and what was last shown.
pub struct Session {
    pub core: Core,
    /// The core's file.
    pub core_file: PathBuf,
    pub system: String,
    pub rom: PathBuf,
    pub paths: Paths,
    pub sram: Sram,
    pub av: host::AvInfo,
    /// The game went on from its resume point.
    pub resumed: bool,
    pending: Option<PathBuf>,
    /// Optional non-blocking BIOS warning (e.g. PS1 running HLE BIOS), shown once in the pause menu.
    pub bios_warning: Option<String>,
    /// The battery save could not be read whole and is kept as it is: said in the pause menu, opened at the start.
    pub save_warning: Option<String>,
    /// This game file on this core build (the resume point's and the slots' key).
    pub identity: AutoIdentity,
    /// The player's lock (`<data>/player.lock`), held for the whole session: no second writer of saves, copies or
    /// resume points.
    _lock: super::saves::FlockGuard,
}

/// How far a start got: written before each step, so the next start knows where the last one fell over.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    /// The core opened and the game loaded (the core's own code runs from `dlopen` on).
    Load,
    /// The resume point went into the core, the game not yet run a while.
    Resume,
    /// Playing.
    Play,
}

impl Phase {
    fn word(self) -> &'static str {
        match self {
            Phase::Load => "load",
            Phase::Resume => "resume",
            Phase::Play => "play",
        }
    }

    fn parse(w: &str) -> Option<Phase> {
        match w.trim() {
            "load" => Some(Phase::Load),
            "resume" => Some(Phase::Resume),
            "play" => Some(Phase::Play),
            _ => None,
        }
    }
}

/// The mark of a running player (its phase, core and game), removed when it ends cleanly.
pub fn running_mark(data: &Path) -> PathBuf {
    data.join("play-running")
}

/// A running mark the app's `launch.sh` kept when the player fell over (killed by a signal).
pub fn crashed_mark(data: &Path) -> PathBuf {
    data.join("play-crashed")
}

pub fn mark(data: &Path, phase: Phase, req: &Request) -> Result<(), Refusal> {
    let text = format!("{}\n{}\n{}\n", phase.word(), req.core.display(), req.rom.display());
    saves::write_atomic(&running_mark(data), text.as_bytes()).map_err(|e| Refusal::UnsafeSave(e.to_string()))?;
    if let Some(path) = std::env::var_os("POCKET_MINI_SESSION") {
        std::fs::write(path, std::process::id().to_string()).map_err(|e| Refusal::UnsafeSave(e.to_string()))?;
    }
    Ok(())
}

pub fn unmark(data: &Path) {
    if let Some(path) = std::env::var_os("POCKET_MINI_SESSION") {
        let _ = std::fs::remove_file(path);
    }
    let _ = std::fs::remove_file(running_mark(data));
}

/// The phase the last start of this same game on this same core fell over in (a mark left behind), once: the marks
/// are removed. None: the last start ended cleanly, or was another game's.
pub fn take_crash(data: &Path, req: &Request) -> Option<Phase> {
    let (core, rom) = (req.core.display().to_string(), req.rom.display().to_string());
    let mut found = None;
    for p in [crashed_mark(data), running_mark(data)] {
        let Ok(b) = saves::read_bounded(&p, 64 << 10) else { continue };
        let t = String::from_utf8_lossy(&b);
        let mut l = t.lines();
        let phase = l.next().and_then(Phase::parse);
        if found.is_none() && l.next() == Some(core.as_str()) && l.next() == Some(rom.as_str()) {
            found = phase;
        }
        let _ = std::fs::remove_file(&p);
    }
    found
}

/// The largest battery memory or clock copied aside before a state load (the Mini's cores have 8 to 512 KiB); a
/// bigger one is not copied, and a refused state then keeps the battery save as it is.
pub const MAX_SNAPSHOT_MEMORY: usize = 2 << 20;

/// `state` into the core without ever losing the battery save: the core's state and its battery memories (each at
/// most [`MAX_SNAPSHOT_MEMORY`]) are kept first. Taken: the memories may now be older than the files
/// (`Sram::state_loaded`: the file is kept as `.prev` before it is next written). Refused: the core goes back to the
/// state it had and gets its memories back; when that is not sure (no way back to its state, a memory too big to have
/// been kept, one that came or changed size), nothing is written to the battery save or the clock for the rest of the
/// session.
pub fn load_state_guarded(core: &mut Core, sram: &mut Sram, state: &[u8]) -> Result<(), String> {
    if !crate::memory::state(state.len()) { return Err("Low memory for state and rollback".into()); }
    if state.is_empty() || state.len() > host::MAX_STATE_BYTES {
        return Err(format!("a state of {} bytes", state.len()));
    }
    let ids = [host::MEMORY_SAVE_RAM, host::MEMORY_RTC];
    let mut kept: [Option<Vec<u8>>; 2] = [None, None];
    let mut sure = true;
    for (i, id) in ids.into_iter().enumerate() {
        match core.memory(id) {
            Some(m) if m.len() <= MAX_SNAPSHOT_MEMORY => kept[i] = Some(m.to_vec()),
            Some(_) => sure = false,
            None => {}
        }
    }
    let before = core.serialize();
    if core.unserialize(state) {
        sram.state_loaded();
        return Ok(());
    }
    let back = before.as_deref().is_some_and(|b| core.unserialize(b));
    if !back {
        core.reset();
    }
    for (i, id) in ids.into_iter().enumerate() {
        match (core.memory(id), &kept[i]) {
            (Some(cur), Some(m)) if cur.len() == m.len() => cur.copy_from_slice(m),
            (None, None) => {}
            _ => sure = false,
        }
    }
    if !back || !sure {
        sram.lock_all("a state the core refused left its battery memory unsure: kept as it is");
        return Err(if back { "the core refused it; the battery save is kept as it is for this session" } else { "the core refused it and could not go back; the battery save is kept as it is for this session" }.into());
    }
    Err("the core refused it; the game goes on as it was".into())
}

/// What a slot of ours says about itself (`<slot>.meta`): the game file and core build it was saved with, and the
/// state file's size and CRC-32 (a slot RetroArch wrote over since no longer matches).
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct SlotMeta {
    pub schema: u32,
    /// The session's identity without the game's path (a game moved to another folder keeps its slots).
    pub identity: AutoIdentity,
    pub file_len: usize,
    pub file_crc32: u32,
    pub thumbnail: Option<[u8; 32]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub previous: Option<(usize, u32)>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub previous_thumbnail: Option<[u8; 32]>,
}

pub fn slot_meta_path(slot: &Path) -> PathBuf {
    saves::with_suffix(slot, ".meta")
}

fn slot_identity(id: &AutoIdentity) -> AutoIdentity {
    AutoIdentity { rom_path: PathBuf::new(), ..id.clone() }
}

/// The `.meta` beside a slot just written: this session's game file and core build, the file's size and CRC-32.
#[cfg(test)]
pub fn write_slot_meta(slot: &Path, bytes: &[u8], identity: &AutoIdentity) -> std::io::Result<()> {
    let meta = SlotMeta {
        previous: None,
        previous_thumbnail: None,
        thumbnail: None,
        schema: 1,
        identity: slot_identity(identity),
        file_len: bytes.len(),
        file_crc32: core_rewind::crc32(bytes),
    };
    saves::write_atomic(&slot_meta_path(slot), &serde_json::to_vec(&meta).unwrap_or_default())
}

/// Whether the slot file `bytes` (its state `state`) may go into this core. Only a slot this player saved: its `.meta`
/// must be there and readable, schema 1, name this game file and core build, and match the file's size and CRC-32.
/// Anything else (no `.meta`, RetroArch's slot, ours written over since, or a save cut off between the slot and its
/// `.meta`) is refused before the core sees a byte. A slot that fits still goes through [`load_state_guarded`].
pub fn slot_fits(slot: &Path, bytes: &[u8], state: &[u8], identity: &AutoIdentity, core_state_size: usize) -> Result<(), String> {
    if state.len() != core_state_size {
        return Err(format!("its state has {} bytes, this core's {core_state_size}", state.len()));
    }
    let raw = saves::read_bounded(&slot_meta_path(slot), 64 << 10).map_err(|e| format!("not saved here (no slot details: {e})"))?;
    let m: SlotMeta = serde_json::from_slice(&raw).map_err(|e| format!("its slot details are unreadable: {e}"))?;
    if m.schema != 1 {
        return Err(format!("its slot details have schema {}, not 1", m.schema));
    }
    let stamp = (bytes.len(), core_rewind::crc32(bytes));
    if (m.file_len, m.file_crc32) != stamp && m.previous != Some(stamp) {
        return Err("the slot changed since it was saved here".into());
    }
    if m.identity != slot_identity(identity) {
        return Err("saved with another game file or core build".into());
    }
    Ok(())
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum SaveChoice { Copy, Start, System, Cancel }

impl SaveChoice {
    pub fn press(event: Event, prompt: SavePrompt) -> Option<Self> {
        if event.value != 1 { return None; }
        match event.key {
            Key::A if prompt.battery == Battery::Copy => Some(Self::Copy),
            // Every question keeps a way to play in mini: a fresh start never touches the card's files.
            Key::Y if prompt.battery != Battery::Copy => Some(Self::Start),
            Key::X => Some(Self::System),
            Key::B | Key::Menu => Some(Self::Cancel),
            _ => None,
        }
    }
}

#[cfg(test)]
pub fn open(req: &Request, sd: &Path, data: &Path) -> Result<Session, Refusal> {
    open_with_choice(req, sd, data, |_| SaveChoice::Cancel)
}

/// No frame runs until the user has chosen what to do with a shared save.
pub fn open_with_choice(req: &Request, sd: &Path, data: &Path, choose: impl FnOnce(SavePrompt) -> SaveChoice) -> Result<Session, Refusal> {
    // One player at a time writes saves, copies, marks and resume points: a second one touches nothing.
    let lock = match crate::savecare::lock(sd, data) {
        Ok(l) => l,
        Err(e) => {
            crate::log(&format!("player: {}: {e}", data.join("player.lock").display()));
            return Err(Refusal::Busy);
        }
    };
    crate::savecare::recover_locked(sd, data).map_err(Refusal::UnsafeSave)?;
    let bios_dir = sd.join("BIOS");
    let bios = core_registry::check_system_bios(&bios_dir, &req.system);
    if !bios.missing.is_empty() && bios.mandatory {
        crate::log(&format!(
            "player: missing required BIOS ({}) in {}: handing game to the system launcher",
            bios.missing.join(", "),
            bios_dir.display()
        ));
        return Err(Refusal::MissingBios(bios.missing));
    }
    let bios_warning = if !bios.missing.is_empty() {
        crate::log(&format!(
            "player: optional BIOS missing ({}) in {}: running with core fallback",
            bios.missing.join(", "),
            bios_dir.display()
        ));
        Some(format!("BIOS missing: {}", bios.missing[0]))
    } else {
        None
    };
    // The last start of this game on this core fell over: while loading, the system's launcher plays it this once;
    // on its resume point, it starts from its battery save.
    let crashed = take_crash(data, req);
    if crashed == Some(Phase::Load) {
        crate::log(&format!("player: {} fell over loading {} last time", req.core.display(), req.rom.display()));
        return Err(Refusal::FellOver);
    }
    // Before the core's code runs at all (its constructors run in dlopen).
    if let Err(e) = mark(data, Phase::Load, req) {
        unmark(data);
        return Err(e);
    }
    let r = open_core(req, sd, data, bios_dir, bios_warning, crashed, lock, choose);
    if r.is_err() {
        unmark(data);
    }
    r
}

#[allow(clippy::too_many_arguments)]
fn open_core(req: &Request, sd: &Path, data: &Path, bios_dir: PathBuf, bios_warning: Option<String>, crashed: Option<Phase>, lock: super::saves::FlockGuard, choose: impl FnOnce(SavePrompt) -> SaveChoice) -> Result<Session, Refusal> {
    let mut core = Core::open(&req.core)?;
    let core_name = core_registry::normalize_core_name(&req.core.to_string_lossy());
    super::resolver::remember(data, &req.core, &core.info.name).map_err(Refusal::UnsafeSave)?;
    let paths = super::resolver::Resolver::focused(sd, data, true, &[&req.rom])
        .and_then(|r| r.resolve(&req.rom, &core.info.name))
        .map_err(Refusal::UnsafeSave)?;
    crate::savecare::directory(sd, &paths.saves, true).map_err(Refusal::UnsafeSave)?;
    let shared = crate::savecare::shared_save(&paths, &req.core).map_err(Refusal::UnsafeSave)?;
    let options = super::build_options(sd, &core_name, &core.info.name, &req.system, &req.rom);
    let dirs = Dirs { system: bios_dir, save: paths.saves.clone(), unpack: data.join("play-tmp"), options };
    let av = core.load(&req.rom, dirs)?;
    if !crate::memory::room(16 << 20) {
        core.close();
        return Err(Refusal::UnsafeSave("Low memory for saves".into()));
    }
    if let Some(source) = &shared {
        let prompt = source.prompt(&mut core);
        match choose(prompt) {
            SaveChoice::Cancel => return Err(Refusal::Cancelled),
            SaveChoice::System => return Err(Refusal::SystemLauncher),
            SaveChoice::Start if prompt.battery == Battery::Absent => {
                // A game without battery memory can still create private scenes.
                saves::write_atomic(&paths.saves.join("states-acknowledged"), b"1")
                    .map_err(|e| Refusal::UnsafeSave(e.to_string()))?;
            }
            SaveChoice::Start if prompt.battery == Battery::Incompatible => {
                // The card's save stays where it is, unread; this game's save in mini starts empty and is its own
                // from now on, so the question is not asked again (`savecare::FRESH_START`).
                saves::write_atomic(&paths.saves.join(crate::savecare::FRESH_START), b"1")
                    .map_err(|e| Refusal::UnsafeSave(e.to_string()))?;
            }
            SaveChoice::Start => return Err(Refusal::UnsafeSave("Shared save present".into())),
            SaveChoice::Copy if prompt.battery != Battery::Copy => return Err(Refusal::UnsafeSave("Incompatible shared save".into())),
            SaveChoice::Copy => {
                let current = super::resolver::Resolver::focused(sd, data, true, &[&req.rom])
                    .and_then(|r| r.resolve(&req.rom, &core.info.name)).map_err(Refusal::UnsafeSave)?;
                if current.saves != paths.saves { return Err(Refusal::UnsafeSave("Profile changed".into())); }
                source.import(&current).map_err(Refusal::UnsafeSave)?;
            }
        }
    }
    let mut sram = Sram::load(&mut core, &paths);
    if shared.is_some() {
        sram.confirmed(&paths).map_err(Refusal::UnsafeSave)?;
        if !sram.locked().is_empty() { return Err(Refusal::UnsafeSave("Cannot load copied save".into())); }
    }
    let (rom_size, rom_fingerprint) = core_rewind::rom_fingerprint(&req.rom).unwrap_or_default();
    let (core_size, core_mtime_ns) = core_rewind::size_and_mtime_ns(&req.core);
    let identity = AutoIdentity {
        rom_path: req.rom.clone(),
        rom_size,
        rom_fingerprint,
        core_sha256: core_rewind::rom_fingerprint(&req.core).map(|v| v.1).unwrap_or_default(),
        core_name: core_name.clone(),
        core_size,
        core_mtime_ns,
        core_library: core.info.name.clone(),
        core_version: core.info.version.clone(),
        state_size: core.serialize_size(),
    };
    let prefs = Prefs::load(data);
    let mut pending = None;
    let resumed = if shared.is_some() || identity.rom_fingerprint.is_empty() || identity.core_sha256.is_empty() || !prefs.auto_resume || !sram.locked().is_empty() {
        crate::log("player: auto-resume is off: starting from the battery save");
        false
    } else if crashed == Some(Phase::Resume) {
        crate::log("player: the last start fell over on its resume point: the game starts from its battery save");
        false
    } else {
        mark(data, Phase::Resume, req)?;
        resume(&mut core, &mut sram, &paths, data, &identity, &mut pending)
    };
    if !resumed {
        mark(data, Phase::Play, req)?;
    }
    // After the resume point: a state the core refused may have kept the battery save as it is too.
    let locked = sram.locked();
    for l in &locked {
        crate::log(&format!("player: battery save {l}"));
    }
    let save_warning = (!locked.is_empty()).then(save_kept_note);
    Ok(Session {
        core,
        core_file: req.core.clone(),
        system: req.system.clone(),
        rom: req.rom.clone(),
        paths,
        sram,
        av,
        resumed,
        pending,
        bios_warning,
        save_warning,
        identity,
        _lock: lock,
    })
}

/// What the pause menu says while the battery save is kept as it is.
pub fn save_kept_note() -> String {
    crate::words::t("Save kept as is, not written")
}

/// Auto-resume directory under `<data>/resume-v5`.
pub fn auto_resume_store(data: &Path) -> AutoResumeStore {
    AutoResumeStore::new(data.join("resume-v5"))
}

/// Our resume point into the core: only one saved for exactly this game file on exactly this core build (its
/// `cards.json` matched before the state is read), only when it is newer than the battery save (one older would take
/// the game back behind a save made since, in RetroArch or by RomM), and only through [`load_state_guarded`]. A state
/// the core refuses is the end of it: no other state is tried.
fn resume(core: &mut Core, sram: &mut Sram, paths: &Paths, data: &Path, identity: &AutoIdentity, pending: &mut Option<PathBuf>) -> bool {
    if !crate::memory::state(identity.state_size) { return false; }
    let store = auto_resume_store(data);
    let loaded = match store.load_matching(identity) {
        Ok(l) => l,
        Err(AutoRefusal::None) => return false,
        Err(AutoRefusal::Mismatch(why)) => {
            crate::log(&format!("player: the resume point in {} is for {why}: not loaded", store.dir().display()));
            return false;
        }
        Err(AutoRefusal::Damaged(why)) => {
            crate::log(&format!("player: the resume point is damaged ({why}): not loaded"));
            return false;
        }
    };
    if !loaded.meta.current(paths) || sram.confirmed(paths).ok() != loaded.meta.battery {
        return false;
    }
    // A generation is armed only once until it has survived actual play. A crash
    // or a restore refusal leaves the guard in place across other game launches.
    let guard = store.guard(&loaded.meta);
    if !matches!(saves::write_new(&guard, b"pending"), Ok(true)) {
        return false;
    }
    *pending = Some(guard);
    match load_state_guarded(core, sram, &loaded.state) {
        Ok(()) => {
            crate::log(&format!("player: resume point ({} bytes) loaded", loaded.state.len()));
            true
        }
        Err(e) => {
            *pending = None;
            crate::log(&format!("player: resume point not loaded: {e}"));
            false
        }
    }
}

/// How the game goes on when the player cannot play it.
#[derive(Debug)]
pub enum Plan {
    /// Allium's own start (`launch::Allium::start`).
    Allium(crate::launch::GameInfo, crate::launch::Way),
    /// OnionOS's runtime starts it after we end (`launch::Onion::start`): the line it will run.
    Onion(String),
    /// Nobody can: back to the shelf, and why.
    Shelf(String),
}

/// What the system's launcher would do with the game, as the shelf does it with the player off.
pub fn plan(req: &Request, sd: &Path, os: crate::os::Os, handover: crate::config::Handover) -> Plan {
    match os {
        crate::os::Os::Onion => match crate::launch::Onion::new(sd).command(&req.rom) {
            Ok(line) => Plan::Onion(line),
            Err(e) => Plan::Shelf(e),
        },
        _ => {
            let a = crate::launch::Allium::new(sd);
            match a.game_info(&req.title, &req.rom, req.cover.as_deref(), &crate::launch::now_rfc3339()) {
                Some(info) => {
                    let way = a.way(&info, handover);
                    Plan::Allium(info, way)
                }
                None => Plan::Shelf(format!("no core for {} in Allium's consoles.toml/cores.toml", req.rom.display())),
            }
        }
    }
}

/// Hands the game to the system's launcher (or back to the shelf when there is none). Never returns. When the system's
/// launcher cannot start it either, the shelf says so at once for exactly this game (`back_failed`), never a quiet return.
pub fn fallback(req: &Request, sd: &Path, os: crate::os::Os, cfg: &crate::config::Config, why: &str, args: &[String]) -> ! {
    crate::log(&format!("player: {why}: {} goes to the system's launcher", req.rom.display()));
    let not_started = match plan(req, sd, os, cfg.handover) {
        Plan::Onion(line) => match crate::launch::Onion::new(sd).start(&req.rom, cfg.dry) {
            Ok(()) => {
                crate::log(&format!("player: OnionOS runs {line} after us"));
                std::process::exit(0)
            }
            Err(e) => {
                crate::log(&format!("player: OnionOS did not take it: {e}"));
                "OnionOS could not start the game"
            }
        },
        Plan::Allium(info, way) => {
            let a = crate::launch::Allium::new(sd);
            if !cfg.dry {
                if let Some(note) = a.ensure_indexed(&info, cfg.handover) {
                    crate::log(&note);
                }
            }
            // Indexed now: the way may be the hand-over.
            let way = if cfg.dry { way } else { a.way(&info, cfg.handover) };
            let e = a.start(&info, &way, cfg.dry, cfg.orig_fd);
            crate::log(&format!("player: Allium did not start it: {e}"));
            "Allium could not start the game"
        }
        Plan::Shelf(e) => {
            crate::log(&format!("player: {e}"));
            crate::launch::no_start_reason(os, sd, &req.rom)
        }
    };
    back_failed(req, not_started, true, args)
}

/// The shelf again, told why `req`'s game did not start: its page names this game, says why and what the Game check
/// finds missing (`ui::App::recover`). `system_tried`: the system's launcher failed too, so the page offers it no more.
pub fn back_failed(req: &Request, why: &str, system_tried: bool, args: &[String]) -> ! {
    std::env::set_var("POCKET_MINI_FAILURE", why);
    let game = crate::ui::FailedGame { rom: req.rom.clone(), system: req.system.clone(), title: req.title.clone(), system_tried };
    for (k, v) in game.env_pairs() {
        std::env::set_var(k, v);
    }
    back_to_shelf(args)
}

/// The shelf again, in this process's place, told that a game just ended (its time counts).
pub fn back_to_shelf(args: &[String]) -> ! {
    use std::os::unix::process::CommandExt;
    let mut c = std::process::Command::new(std::env::current_exe().unwrap_or_else(|_| PathBuf::from("/proc/self/exe")));
    if let Some(sd) = crate::arg(args, "--sd") {
        c.arg("--sd").arg(sd);
    }
    c.env_remove("POCKET_MINI_TRANSFER").env(BACK_ENV, "1");
    let e = c.exec();
    crate::log(&format!("player: could not start the shelf again: {e}"));
    std::process::exit(0)
}

/// Set for the shelf started by the player as a game ends (`main::started_right_after_game`).
pub const BACK_ENV: &str = "POCKET_MINI_BACK_FROM_PLAYER";

/// How a game ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Exit {
    Shelf,
}

/// The playing: the session, the screen and the pause menu (the buttons and the sound are the loop's, [`main`]).
pub struct Player {
    pub s: Session,
    pub fb: crate::fb::Framebuffer,
    pub pw: usize,
    pub ph: usize,
    pub picture: Vec<u32>,
    plan: Option<BlitPlan>,
    rect: (usize, usize, usize, usize),
    pub prefs: Prefs,
    /// 1: normal speed; 2 or 3: fast forward.
    pub speed: u8,
    pub pause: Option<Pause>,
    prefs_dirty: bool,
    retry: bool,
    pub cards: Option<crate::cards::Cards>,
    leaflet: Option<(String, usize)>,
    pub target: Option<AutoIdentity>,
    look: Option<Look>,
    pub settings: crate::settings::Settings,
    pub title: String,
    look_scope: super::video::LookScope,
    clock: GameClock,
    pub rewind: MicroRewind,
    rewind_buf: Vec<u8>,
    data: PathBuf,
    pub sd: Option<PathBuf>,
    pub battery: crate::battery::Battery,
    pub pwm: Option<PathBuf>,
    pub brightness: Option<u8>,
    /// A frame with a picture came from the core since the start.
    pub seen_picture: bool,
    /// The low-battery warning (`battery::LowWatch`), its notice over the game and until when it shows.
    pub low: crate::battery::LowWatch,
    pub low_note: Option<(menu::Pill, Instant)>,
    low_poll: Instant,
    /// The game's "Where was I?" line on the keyboard (X in the pause menu, `whereami`): every button goes to it.
    pub note_kb: Option<pocket_ui::keyboard::Keyboard>,
}

/// How long the low-battery notice stays over the game.
pub const LOW_NOTE_FOR: Duration = Duration::from_secs(4);

/// `pill` into the game's rectangle (`rect_w` x `rect_h`) at its top right, `margin` from both edges, row by row through
/// `put(dy, x, row)` as `fb::Rows::put` takes them: only each row's painted span, the rounded corners left to the
/// game. A rectangle too small for it gets nothing.
pub fn overlay_pill(pill: &menu::Pill, rect_w: usize, rect_h: usize, margin: usize, put: &mut dyn FnMut(usize, usize, &[u32])) {
    if pill.w + 2 * margin > rect_w || pill.h + 2 * margin > rect_h {
        return;
    }
    let x = rect_w - margin - pill.w;
    for (y, &(x0, x1)) in pill.spans.iter().enumerate() {
        put(margin + y, x + x0, &pill.px[y * pill.w + x0..y * pill.w + x1]);
    }
}


impl Player {
    pub fn new(s: Session, fb: crate::fb::Framebuffer, pw: usize, ph: usize, settings: crate::settings::Settings, title: &str, data: &Path) -> Player {
        Self::with_clock(s, fb, pw, ph, settings, title, data, GameClock::device())
    }

    pub(super) fn with_clock(s: Session, fb: crate::fb::Framebuffer, pw: usize, ph: usize, settings: crate::settings::Settings, title: &str, data: &Path, mut clock: GameClock) -> Player {
        let prefs = Prefs::load_for(data, &s.system);
        let look_scope = super::video::LookScope::of(&s.system);
        clock.play(look_scope, prefs.look);
        let state_size = s.core.serialize_size();
        let (rewind, rewind_buf) = if prefs.rewind {
            Self::init_rewind(state_size)
        } else {
            (MicroRewind::default(), Vec::new())
        };
        let pwm = crate::system::duty_file();
        let brightness = pwm.as_deref().and_then(crate::system::level);
        Player {
            s,
            fb,
            pw,
            ph,
            picture: Vec::new(),
            plan: None,
            rect: (0, 0, pw, ph),
            prefs,
            speed: 1,
            pause: None,
            prefs_dirty: false,
            retry: false,
            cards: None,
            leaflet: None,
            target: None,
            look: None,
            settings,
            title: title.to_string(),
            look_scope,
            clock,
            rewind,
            rewind_buf,
            data: data.to_path_buf(),
            sd: None,
            battery: crate::battery::Battery::default(),
            pwm,
            brightness,
            seen_picture: false,
            low: crate::battery::LowWatch::default(),
            low_note: None,
            low_poll: Instant::now(),
            note_kb: None,
        }
    }

    /// Once a second while the game runs: the battery read on its own steps (`Battery::poll`, every 30 s, never
    /// waiting), and a reading that calls for it shows the low-battery notice over the game for [`LOW_NOTE_FOR`].
    pub fn watch_battery(&mut self) {
        let now = Instant::now();
        if now < self.low_poll {
            return;
        }
        self.low_poll = now + Duration::from_secs(1);
        self.battery.poll();
        if let Some(alert) = self.low.look(&self.battery) {
            crate::log(&format!("player: battery low, {} %{}", alert.percent, if alert.urgent { ", the second warning" } else { "" }));
            self.show_low(alert);
        }
        if self.low_note.as_ref().is_some_and(|(_, until)| now >= *until) {
            self.low_note = None;
        }
    }

    /// The notice for `alert`, made in the player's look (the pause menu's letters, made for it when not there yet
    /// and given back after).
    pub fn show_low(&mut self, alert: crate::battery::LowAlert) {
        let had = self.look.is_some();
        let look = self.look.get_or_insert_with(|| Look::new(self.pw as u32, self.ph as u32, self.settings.clone()));
        let pill = look.battery_pill(alert.percent, alert.urgent);
        if !had && self.pause.is_none() {
            self.look = None;
        }
        self.low_note = Some((pill, Instant::now() + LOW_NOTE_FOR));
    }

    fn init_rewind(state_size: usize) -> (MicroRewind, Vec<u8>) {
        if state_size == 0 || state_size > core_rewind::MAX_RAW_STATE_BYTES || !crate::memory::room(8 << 20) {
            return (MicroRewind::default(), Vec::new());
        }
        let budget = core_rewind::DEFAULT_MAX_BYTES.saturating_sub(state_size);
        let mut rw = MicroRewind::new(budget, core_rewind::DEFAULT_FRAME_INTERVAL);
        if rw.configure(state_size) {
            (rw, vec![0u8; state_size])
        } else {
            (MicroRewind::default(), Vec::new())
        }
    }

    /// Total heap memory held by the rewind subsystem (`MicroRewind` ring + serialization scratch buffer).
    /// Strictly `<= 3 MiB` (`DEFAULT_MAX_BYTES`), and `0` when disabled (e.g. PS1 states `> 512 KiB`).
    pub fn rewind_ram_bytes(&self) -> usize {
        self.rewind.ram_bytes() + self.rewind_buf.capacity()
    }

    /// Captures one rewind snapshot into the ring buffer (zero heap allocations in steady state).
    pub fn capture_rewind(&mut self) {
        if !self.prefs.rewind {
            if self.rewind.enabled() || !self.rewind_buf.is_empty() {
                self.rewind.clear();
                self.rewind_buf = Vec::new();
            }
            return;
        }
        let sz = self.s.core.serialize_size();
        if sz == 0 || sz > core_rewind::MAX_RAW_STATE_BYTES {
            if self.rewind.enabled() || !self.rewind_buf.is_empty() {
                self.rewind.clear();
                self.rewind_buf = Vec::new();
            }
            return;
        }
        if sz != self.rewind_buf.len() || !self.rewind.enabled() {
            // The old ring and buffer go before the new ones are made: never both budgets at once.
            self.rewind = MicroRewind::default();
            self.rewind_buf = Vec::new();
            let (rw, buf) = Self::init_rewind(sz);
            self.rewind = rw;
            self.rewind_buf = buf;
            if !self.rewind.enabled() {
                return;
            }
        }
        if self.s.core.serialize_into(&mut self.rewind_buf) {
            self.rewind.push(&self.rewind_buf);
        }
    }

    /// Steps back one rewind snapshot (approx. 10 frames) and refreshes the screen with the rewound frame.
    pub fn rewind_step(&mut self) -> bool {
        if !self.prefs.rewind || !self.rewind.enabled() || self.rewind.depth() == 0 || self.rewind_buf.len() != self.rewind.state_size() {
            return false;
        }
        if !self.rewind.pop(&mut self.rewind_buf) {
            return false;
        }
        if let Err(e) = load_state_guarded(&mut self.s.core, &mut self.s.sram, &self.rewind_buf) {
            crate::log(&format!("player: rewind: {e}"));
            self.rewind.reset_history();
            if !self.s.sram.locked().is_empty() {
                self.s.save_warning = Some(save_kept_note());
            }
            return false;
        }
        // Render one visual frame at the restored state, then re-apply the exact snapshot so the core does not drift
        // forward: through the same guard. A state the core took a moment ago and refuses now: the core cannot be
        // trusted with the battery save any more.
        self.s.core.run(0, true);
        if let Err(e) = load_state_guarded(&mut self.s.core, &mut self.s.sram, &self.rewind_buf) {
            crate::log(&format!("player: rewind, again: {e}"));
            self.s.sram.lock_all("the core refused a rewind state it had just taken: kept as it is");
            self.s.save_warning = Some(save_kept_note());
            self.rewind.reset_history();
            return false;
        }
        let fresh = host::with(|s| s.fresh);
        if fresh {
            self.show_game();
        }
        true
    }

    /// Ensures the precomputed [`BlitPlan`] matches the current frame geometry, rotation, fit, and look;
    /// clears borders and marks a full present only when the plan changes.
    fn ensure_plan(&mut self) -> Option<(crate::core_video::PixelFormat, bool)> {
        let (fw, fh, fmt, rot) = host::with(|s| (s.raw.w, s.raw.h, s.raw.pixel_format(), s.raw.rotation_enum()));
        if fw == 0 || fh == 0 {
            return None;
        }
        let raw_aspect = self.s.av.geometry.aspect_ratio;
        let eff_aspect = if rot.swaps_axes() && raw_aspect > 0.01 { 1.0 / raw_aspect } else { raw_aspect };
        let scale = self.prefs.fit.scale_mode();
        let pic_look = self.prefs.look.for_scope(self.look_scope);
        let core_look = pic_look.core_look_for_system(&self.s.system, self.prefs.pt_strength);
        let gba_lcd = pic_look.gba_lcd_colours_for_system(&self.s.system);
        let needs_rebuild = !self.plan.as_ref().is_some_and(|p| {
            p.matches(fw, fh, eff_aspect, self.pw as u32, self.ph as u32, scale, core_look, gba_lcd, rot)
        });
        if needs_rebuild {
            let plan = BlitPlan::prepare_rotated(fw, fh, eff_aspect, self.pw as u32, self.ph as u32, scale, core_look, gba_lcd, rot);

            let r = plan.rect();
            self.rect = (r.x as usize, r.y as usize, r.w as usize, r.h as usize);
            self.plan = Some(plan);
        }
        Some((fmt, needs_rebuild))
    }

    /// The core's last frame scaled into the picture via [`BlitPlan`] (0 heap allocations per frame): for the pause
    /// menu, which is painted over it. The game's own frames go out with [`Self::show_game`].
    fn draw_game(&mut self) {
        self.picture.resize(self.pw * self.ph, 0);
        self.picture.fill(crate::core_video::BLACK);
        let Some((fmt, _)) = self.ensure_plan() else { return };
        let (Some(plan), picture, pw) = (self.plan.as_ref(), &mut self.picture, self.pw) else { return };
        host::with(|s| plan.blit_to_xrgb8888(&s.raw.bytes, s.raw.pitch, fmt, picture, pw));
    }

    /// The core's last frame onto the screen: scaled row by row straight into the framebuffer's hidden page (only
    /// the game's rectangle; the black around it is the framebuffer's to keep), then the flip. One pass over the
    /// picture instead of two (scaling into a 750 x 560 canvas, then copying that canvas into the page).
    fn show_game(&mut self) {
        let Some((fmt, _)) = self.ensure_plan() else { return };
        let (pw, ph, rect) = (self.pw as u32, self.ph as u32, self.rect);
        let margin = (self.ph / 40).max(6);
        let (Some(plan), fb, note) = (self.plan.as_ref(), &mut self.fb, self.low_note.as_ref()) else { return };
        host::with(|s| {
            fb.present_rows(pw, ph, rect, |rows| {
                let shared = &*rows;
                // SAFETY: `blit_rows_shared` hands each picture row to exactly one thread, once, and has joined its
                // second core when it returns.
                plan.blit_rows_shared(&s.raw.bytes, s.raw.pitch, fmt, &|dy, x, row| unsafe { shared.put_shared(dy, x, row) });
                // The low-battery notice over the game's picture, in the same pass (a few rows, a few seconds).
                if let Some((pill, _)) = note {
                    overlay_pill(pill, rect.2, rect.3, margin, &mut |dy, x, row| rows.put(dy, x, row));
                }
            })
        });
    }

    /// One step of the game with `pad` held: `speed` frames, the last one shown. The geometry may change on the way.
    /// How long the core took, and the picture (scaled and sent).
    pub fn frame(&mut self, pad: u16) -> (Duration, Duration) {
        let t0 = Instant::now();
        let n = self.speed.max(1);
        for i in 0..n {
            self.s.core.run(pad, i + 1 == n);
            if self.prefs.rewind && self.rewind.tick_should_capture() {
                self.capture_rewind();
            }
        }
        let t1 = Instant::now();
        let (fresh, changed) = host::with(|s| (s.fresh, std::mem::take(&mut s.av_changed)));
        if changed {
            self.s.av = host::with(|s| s.av);
        }
        self.seen_picture |= fresh;
        if fresh {
            self.show_game();
        }
        (t1 - t0, t1.elapsed())
    }

    /// The pause menu over the game, as it is now.
    pub fn open_pause(&mut self) {
        self.clock.pause();
        self.brightness = self.pwm.as_deref().and_then(crate::system::level);
        self.battery.poll();
        self.flush();
        let mut p = Pause::new(Vec::new());
        p.where_line = crate::whereami::read(&self.data, &self.s.rom);
        if let Some(warn) = self.s.save_warning.take().or_else(|| self.s.bios_warning.take()) {
            p.note = Some(warn);
        }
        self.pause = Some(p);
        if self.look.is_none() {
            self.look = Some(Look::new(self.pw as u32, self.ph as u32, self.settings.clone()));
        }
        self.paint_pause();
    }

    pub fn paint_pause(&mut self) {
        self.draw_game();
        let (Some(pause), Some(look)) = (&self.pause, &mut self.look) else { return };
        menu::dim(&mut self.picture, &look.pal());
        let mut c = Canvas::new(&mut self.picture, self.pw as u32, self.ph as u32);
        let status = menu::Status {
            battery: self.battery.now(),
            clock: crate::settings::clock_text(self.settings.clock),
            brightness: self.brightness,
        };
        if self.retry {
            look.message(
                &mut c,
                pause.note.as_deref().unwrap_or("Save failed"),
                &[("A", "Retry".into()), ("X", "Leave anyway".into()), ("B", "Back".into())],
            );
        } else if let Some(kb) = &self.note_kb {
            look.note_keyboard(&mut c, &self.title, kb);
        } else if let Some(cards) = &self.cards {
            look.cards(&mut c, cards);
        } else if let Some((text, top)) = &mut self.leaflet {
            look.leaflet(&mut c, text, top);
        } else {
            menu::paint(
                look,
                &mut c,
                pause,
                &self.title,
                self.prefs.fit,
                self.prefs.look,
                self.prefs.pt_strength,
                self.look_scope,
                self.speed,
                self.rewind.depth(),
                &status,
            );
        }
        self.fb.present(&self.picture, self.pw as u32, self.ph as u32);
    }

    /// Back to the game: its picture as it was, the menu's memory given back.
    pub fn resume(&mut self) {
        self.pause = None;
        self.clock.play(self.look_scope, self.prefs.look);
        self.note_kb = None;
        self.save_prefs();
        self.draw_game();
        self.fb.present(&self.picture, self.pw as u32, self.ph as u32);
        self.picture = Vec::new();
    }

    fn save_prefs(&mut self) {
        if std::mem::take(&mut self.prefs_dirty) {
            self.prefs.save_for(&self.data, &self.s.system);
        }
    }

    /// A button in the pause menu; `Some` when the game ends.
    pub fn pause_key(&mut self, k: Key) -> Option<Exit> {
        if self.retry {
            return match k {
                Key::A => self.try_exit(),
                Key::X => {
                    self.target = None;
                    self.save_prefs();
                    Some(Exit::Shelf)
                }
                Key::B | Key::Menu => {
                    self.retry = false;
                    self.target = None;
                    if let Some(p) = &mut self.pause {
                        p.note = None;
                    }
                    self.paint_pause();
                    None
                }
                _ => None,
            };
        }
        if let Some(kb) = &mut self.note_kb {
            use pocket_ui::keyboard::Outcome;
            match crate::whereami::press(kb, k) {
                None => return None,
                Some(Outcome::Editing) => {}
                Some(Outcome::Cancelled) => self.note_kb = None,
                Some(Outcome::Done(text)) => {
                    self.note_kb = None;
                    let kept = crate::whereami::write(&self.data, &self.s.rom, &text);
                    if let Some(p) = &mut self.pause {
                        match kept {
                            Ok(()) => p.where_line = Some(crate::whereami::clean(&text)).filter(|l| !l.is_empty()),
                            Err(e) => p.note = Some(format!("{}: {e}", crate::words::t("Not saved"))),
                        }
                    }
                }
            }
            self.paint_pause();
            return None;
        }
        if let Some(cards) = &mut self.cards {
            match k {
                Key::B | Key::Menu | Key::Select => self.cards = None,
                Key::A => {
                    self.target = cards.selected().map(|card| card.id.clone());
                    if self.target.is_some() {
                        self.cards = None;
                        return self.try_exit();
                    }
                }
                _ => cards.navigate(k),
            }
            self.paint_pause();
            return None;
        }
        if let Some((_, top)) = &mut self.leaflet {
            match k {
                Key::B | Key::Menu | Key::Y => self.leaflet = None,
                Key::Up => *top = top.saturating_sub(1),
                Key::Down => *top += 1,
                _ => return None,
            }
            self.paint_pause();
            return None;
        }
        // X: the game's "Where was I?" line on the keyboard, from the menu's first page.
        if k == Key::X && self.pause.as_ref().is_some_and(|p| matches!(p.view, menu::View::Main(_))) {
            if let Some(p) = &mut self.pause {
                p.cancel_confirmation();
                self.note_kb = Some(crate::whereami::keyboard(p.where_line.as_deref()));
            }
            self.paint_pause();
            return None;
        }
        if matches!(k, Key::Select | Key::Y) {
            if let Some(p) = &mut self.pause {
                p.cancel_confirmation();
            }
            if k == Key::Y {
                self.leaflet = crate::guides::pinned(&self.data, &self.s.rom).map(|t| (t, 0));
                if self.leaflet.is_none() {
                    if let Some(p) = &mut self.pause {
                        p.note = Some("Pin a guide with Y".into());
                    }
                }
            } else if let Some(sd) = &self.sd {
                self.cards = Some(crate::cards::Cards::read(&self.data, sd, true, Some(&self.s.identity)));
            }
            self.paint_pause();
            return None;
        }
        let (fit, pic_look, pt_strength, look_scope, speed) = (self.prefs.fit, self.prefs.look, self.prefs.pt_strength, self.look_scope, self.speed);
        let Some(pause) = self.pause.as_mut() else { return None };
        if k == Key::A && matches!(pause.view, menu::View::Main(1 | 2)) {
            pause.slots = saves::slots(&self.s.paths, &self.s.identity);
        }
        match pause.key(k, fit, pic_look, pt_strength, look_scope, speed) {
            Action::None => {}
            Action::Moved => {
                if matches!(pause.view, menu::View::Main(_)) {
                    pause.slots = Vec::new();
                }
                self.paint_pause();
            }
            Action::Resume => self.resume(),
            Action::Fit(f) => {
                self.prefs.fit = f;
                self.prefs_dirty = true;
                self.paint_pause();
            }
            Action::Look(l) => {
                self.prefs.look = l.for_scope(self.look_scope);
                self.prefs_dirty = true;
                self.paint_pause();
            }
            Action::PtStrength(s) => {
                self.prefs.pt_strength = s;
                self.prefs_dirty = true;
                self.paint_pause();
            }
            Action::Speed(n) => {
                self.speed = n;
                if n > 1 {
                    self.prefs.speed = n;
                    self.prefs_dirty = true;
                }
                self.paint_pause();
            }
            Action::Brightness(dir) => {
                if let Some(f) = self.pwm.clone() {
                    let now = self.brightness.or_else(|| crate::system::level(&f)).unwrap_or(5);
                    let to = (i32::from(now) + i32::from(dir)).clamp(1, 10) as u8;
                    if to != now {
                        match crate::system::set_level(&f, to) {
                            Ok(()) => {
                                self.brightness = Some(to);
                                let seen = self.sd.as_deref().and_then(|s| crate::system::allium_brightness(&crate::ui::allium_base(s)));
                                self.settings.light = Some((to, seen));
                                self.settings.save();
                            }
                            Err(e) => crate::log(&format!("player: brightness not set: {e}")),
                        }
                    }
                    self.paint_pause();
                }
            }
            Action::SaveSlot(n) => {
                let note = match self.save_state(n) {
                    Ok(()) => format!("{} · {} {n}", crate::words::t("Saved"), crate::words::t("Slot")),
                    Err(e) => {
                        crate::log(&format!("player: state {n} not saved: {e}"));
                        crate::words::t("Not saved")
                    }
                };
                if let Some(p) = self.pause.as_mut() {
                    p.slots = saves::slots(&self.s.paths, &self.s.identity);
                    p.note = Some(note);
                }
                self.paint_pause();
            }
            Action::LoadSlot(n) => match {
                let locked_before = self.s.sram.locked().len();
                self.load_state(n).map_err(|e| (e, self.s.sram.locked().len() > locked_before))
            } {
                Ok(()) => {
                    self.rewind.reset_history();
                    self.resume();
                }
                Err((e, kept)) => {
                    crate::log(&format!("player: state {n} not loaded: {e}"));
                    // The save note only when this very load made the battery save kept as it is.
                    if let Some(p) = self.pause.as_mut() {
                        p.note = Some(if kept { save_kept_note() } else { crate::words::t("Not loaded") });
                    }
                    self.paint_pause();
                }
            },
            Action::Restart => {
                self.s.core.reset();
                self.rewind.reset_history();
                // Our own resume point of this game goes, so a power-off right now does not jump back before the restart.
                // RetroArch's `.state.auto` is RetroArch's: left as it is.
                let store = auto_resume_store(&self.data);
                let _ = store.remove(&self.s.identity);
                self.resume();
            }
            Action::Quit => return self.try_exit(),
        }
        None
    }

    /// The core's state into slot `n`, with the picture of the moment beside it.
    pub fn save_state(&mut self, n: u8) -> Result<(), String> {
        if self.s.identity.rom_fingerprint.is_empty() || self.s.identity.core_sha256.is_empty() || !(1..=saves::SLOTS).contains(&n) {
            return Err("Invalid slot".into());
        }
        if !crate::memory::state(saves::MAX_STATE_FILE as usize) { return Err("Low memory for slots".into()); }
        let data = self.s.core.serialize().ok_or("the core gives no state")?;
        crate::savecare::directory(&self.s.paths.private.as_ref().ok_or("Unknown card")?.sd, &self.s.paths.states, true)?;
        let slot = self.s.paths.slot(n);
        let found = saves::inspect(&self.s.paths, n, &self.s.identity, false);
        let selected = self.pause.as_ref().and_then(|p| p.slots.get(n as usize - 1));
        if found.protected
            || selected.is_some_and(|s| s.protected)
            || selected.and_then(|s| s.when) != found.when
            || selected.and_then(|s| s.checksum) != found.checksum
        {
            return Err("The slot changed or is read only".into());
        }
        // The raw slot rename commits the generation. Until then the sidecar also
        // authenticates the previous bytes. A failed sidecar write changes nothing.
        let previous = if found.when.is_some() {
            let old = saves::read_bounded(&slot, saves::MAX_STATE_FILE).map_err(|e| e.to_string())?;
            slot_fits(
                &slot,
                &old,
                saves::state_bytes(&old).ok_or("Invalid slot")?,
                &self.s.identity,
                self.s.core.serialize_size(),
            )?;
            let crc = core_rewind::crc32(&old);
            if Some(crc) != found.checksum {
                return Err("The slot changed".into());
            }
            Some((old.len(), crc))
        } else {
            None
        };
        use sha2::Digest;
        let gba_lcd = self.prefs.look.for_scope(self.look_scope).gba_lcd_colours_for_system(&self.s.system);
        let picture = host::with(|s| saves::encode_raw_thumb_png(&s.raw, gba_lcd)).ok().filter(|v| !v.is_empty());
        let thumb = self.s.paths.thumb(n);
        let previous_thumbnail = if previous.is_some() && !saves::vacant(&thumb) {
            let bytes = saves::read_bounded(&thumb, saves::MAX_THUMB_FILE).map_err(|e| e.to_string())?;
            Some(sha2::Sha256::digest(bytes).into())
        } else { None };
        let meta = SlotMeta {
            previous_thumbnail,
            thumbnail: picture.as_ref().map(|b| sha2::Sha256::digest(b).into()),
            schema: 1,
            identity: slot_identity(&self.s.identity),
            file_len: data.len(),
            file_crc32: core_rewind::crc32(&data),
            previous,
        };
        let details = serde_json::to_vec(&meta).map_err(|e| e.to_string())?;
        let commit = |path: &Path, bytes: &[u8]| -> Result<(), String> {
            if previous.is_some() {
                saves::write_atomic(path, bytes).map_err(|e| e.to_string())
            } else if saves::write_new(path, bytes).map_err(|e| e.to_string())? {
                Ok(())
            } else {
                Err("Slot in use".into())
            }
        };
        commit(&slot_meta_path(&slot), &details)?;
        if previous.is_some() && !saves::vacant(&thumb) {
            std::fs::remove_file(&thumb).map_err(|e| e.to_string())?;
        }
        commit(&slot, &data)?;
        if let Some(png) = picture { let _ = saves::write_new(&thumb, &png); }
        crate::log(&format!("player: state saved in {}", self.s.paths.slot(n).display()));
        Ok(())
    }

    pub fn load_state(&mut self, n: u8) -> Result<(), String> {
        if self.s.identity.rom_fingerprint.is_empty() || self.s.identity.core_sha256.is_empty() {
            return Err("Cannot verify this game or core".into());
        }
        if !crate::memory::state(saves::MAX_STATE_FILE as usize) { return Err("Low memory for slots".into()); }
        let path = self.s.paths.slot(n);
        let bytes = saves::read_bounded(&path, saves::MAX_STATE_FILE).map_err(|e| format!("{}: {e}", path.display()))?;
        let state = saves::state_bytes(&bytes).ok_or("not a state")?;
        slot_fits(&path, &bytes, state, &self.s.identity, self.s.core.serialize_size())?;
        load_state_guarded(&mut self.s.core, &mut self.s.sram, state)?;
        crate::log(&format!("player: state loaded from {}", path.display()));
        Ok(())
    }

    /// The battery save written when the game changed it (`force`: whatever the core holds that differs from the file).
    pub fn flush(&mut self) -> bool {
        let ok = match self.s.sram.flush(&mut self.s.core, &self.s.paths, false) {
            Ok(_) => self.s.sram.locked().is_empty(),
            Err(e) => {
                crate::log(&format!("player: battery save not written: {e}"));
                false
            }
        };
        if !ok {
            self.s.save_warning = Some(save_kept_note());
        }
        ok
    }

    /// Only a usable history enters the rewind loop. A held key can
    /// keep the notice on screen, but never consumes an invalid snapshot.
    pub fn begin_rewind(&mut self, pad: &mut Pad) -> bool {
        if !self.prefs.rewind {
            pad.l2_rewind = false;
            return false;
        }
        let available = self.rewind.enabled() && self.rewind.head().is_some();
        let moved = available && self.rewind.depth() > 0 && self.rewind_step();
        if !moved || self.rewind.depth() == 0 {
            self.rewind_notice(available && (moved || self.rewind.head().is_some()));
        }
        moved
    }

    fn rewind_notice(&mut self, at_start: bool) {
        self.draw_game();
        let look = self
            .look
            .get_or_insert_with(|| Look::new(self.pw as u32, self.ph as u32, self.settings.clone()));
        let mut c = Canvas::new(&mut self.picture, self.pw as u32, self.ph as u32);
        look.notice(&mut c, if at_start { "Start reached" } else { "Not available here" });
        self.fb.present(&self.picture, self.pw as u32, self.ph as u32);
        self.picture = Vec::new();
    }

    pub fn wake(&mut self, pad: &mut Pad) {
        pad.release_all();
        self.speed = 1;
        // After sleep the battery warnings start over (`LowWatch::restart`), and no old notice comes back.
        self.low.restart(&self.battery);
        self.low_note = None;
        self.fb.invalidate();
        if let Some(p) = &mut self.pause {
            p.cancel_confirmation();
            self.paint_pause();
        } else {
            self.open_pause();
        }
    }

    fn try_exit(&mut self) -> Option<Exit> {
        match self.checkpoint() {
            Ok(()) => {
                self.save_prefs();
                Some(Exit::Shelf)
            }
            Err(e) => {
                self.retry = true;
                if let Some(p) = &mut self.pause {
                    p.note = Some(e.into());
                }
                self.paint_pause();
                None
            }
        }
    }

    /// The game has run a while: a start from its resume point came back (the session mark says so).
    pub fn settled(&mut self) {
        let req = Request {
            core: self.s.core_path(),
            rom: self.s.rom.clone(),
            ..Default::default()
        };
        if mark(&self.data, Phase::Play, &req).is_ok() {
            if let Some(p) = self.s.pending.take() {
                let _ = std::fs::remove_file(p);
            }
        }
    }

    /// The game ends: its battery save, our own resume point (bound to this game file and core build), the core
    /// closed, the session mark removed. RetroArch's `.state.auto` is never written. Too little memory for the resume
    /// point is an error like any other: the player is asked (`try_exit`), the one from before stays as it was.
    fn checkpoint(&mut self) -> Result<(), &'static str> {
        if !self.flush() {
            return Err("Battery save failed");
        }
        if self.s.identity.rom_fingerprint.is_empty() || self.s.identity.core_sha256.is_empty() || (!self.prefs.auto_resume && self.target.is_none()) {
            return Ok(());
        }
        if !crate::memory::room(self.s.core.serialize_size() as u64 + (4 << 20)) {
            return Err("Low memory for resume");
        }
        let state = self.s.core.serialize().ok_or("No resume state")?;
        let gba = self.prefs.look.for_scope(self.look_scope).gba_lcd_colours_for_system(&self.s.system);
        let preview = host::with(|s| {
            let r = &s.raw;
            if r.w == 0 || r.h == 0 {
                return None;
            }
            let px = crate::core_video::make_thumbnail_ex(&r.bytes, r.pitch, r.pixel_format(), r.w, r.h, 128, 96, r.rotation_enum(), gba);
            Some(
                px.iter()
                    .flat_map(|&p| (((p >> 8 & 0xf800) | (p >> 5 & 0x7e0) | (p >> 3 & 31)) as u16).to_le_bytes())
                    .collect::<Vec<_>>(),
            )
        });
        let store = auto_resume_store(&self.data);
        let stamp = self.s.sram.confirmed(&self.s.paths).map_err(|_| "Save check failed")?;
        store
            .commit(
                &self.s.identity,
                &self.s.system,
                pocket_ui::play_time::now_secs(),
                &state,
                preview.as_deref(),
                Some(stamp),
                self.target.as_ref(),
            )
            .map_err(|e| {
                crate::log(&e);
                "Resume save failed"
            })?;
        Ok(())
    }

    pub fn finish(mut self) {
        self.clock.pause();
        self.save_prefs();
        if let Err(e) = self.checkpoint() {
            crate::log(e);
        }
        self.abort();
    }

    /// The game ends without anything written (the core broke the rules: OpenGL asked late, no picture): the battery
    /// save stays as it was last written, the core closed, the session mark removed.
    pub fn abort(mut self) {
        self.clock.pause();
        self.fb.clear_and_settle();
        self.s.core.close();
        unmark(&self.data);
    }
}

impl Session {
    /// The game unloaded, the core ended and the player's lock given back (nothing written).
    pub fn close(self) {
        self.core.close();
    }

    /// The core file this session plays with (for the session mark).
    pub fn core_path(&self) -> PathBuf {
        self.core_file.clone()
    }
}

fn ask_save(cfg: &crate::config::Config, args: &[String], data: &Path, title: &str, prompt: SavePrompt) -> std::io::Result<SaveChoice> {
    let mut fb = crate::fb::Framebuffer::open(&cfg.fb, crate::probe::setup(cfg))?;
    let (fw, fh) = fb.size();
    let (w, h) = if std::env::var_os("POCKET_MINI_SIZE").is_some() { crate::size_of(args) } else { crate::ui::picture_for(fw, fh) };
    let mut buttons = crate::input::Buttons::open(&cfg.inputs, crate::input::Keymap::new(&cfg.keys), true)?;
    let mut picture = vec![0; (w * h) as usize];
    let mut look = Look::new(w, h, crate::settings::Settings::load(data));
    look.save_choices(&mut Canvas::new(&mut picture, w, h), title, prompt);
    fb.present(&picture, w, h);
    let (mut raw, mut events) = (Vec::new(), Vec::new());
    while !crate::QUIT.load(Relaxed) {
        buttons.wait_any(500);
        if crate::RESUMED.swap(false, Relaxed) {
            buttons.flush();
            fb.present(&picture, w, h);
            continue;
        }
        buttons.poll_events(&mut raw, &mut events);
        if let Some(choice) = events.iter().find_map(|e| SaveChoice::press(*e, prompt)) {
            return Ok(choice);
        }
    }
    Ok(SaveChoice::Cancel)
}

/// How many frames a core may run without giving a single picture (15 seconds at 60 frames a second).
pub const NO_PICTURE_FRAMES: u64 = 900;

/// Frame times for the log.
#[derive(Default)]
struct Stats {
    frames: u64,
    run: Duration,
    show: Duration,
    worst: Duration,
    dropped: u64,
}

/// `pocket-mini --play …`. Never returns: the shelf again, the system's launcher, or the end (power off).
pub fn main(args: &[String]) -> ! {
    let _ = crate::T0.set(Instant::now());
    let cfg = crate::config::Config::from_env();
    crate::handle(libc::SIGCONT, crate::on_cont);
    crate::handle(libc::SIGTERM, crate::on_term);
    crate::handle(libc::SIGINT, crate::on_term);
    let Some(req) = Request::parse(args) else {
        crate::log("player: no game given");
        back_to_shelf(args)
    };
    let sd = crate::sd_of(args);
    let os = crate::os::detect(&sd);
    let data = crate::data_dir(&sd);
    crate::log(&format!("player: pocket-mini {} ({}), pid {}, {} with {}", env!("CARGO_PKG_VERSION"), option_env!("POCKET_MINI_COMMIT").unwrap_or("dev"), std::process::id(), req.rom.display(), req.core.display()));
    let t = Instant::now();
    if !crate::savecare::on_card(&sd, &data) { back_to_shelf(args); }
    let opened = open_with_choice(&req, &sd, &data, |prompt| {
        ask_save(&cfg, args, &data, &req.title, prompt).unwrap_or(SaveChoice::Cancel)
    });
    // Game check (`gamecheck`): the cause of this game's last failed start, in words a player understands.
    match &opened {
        Ok(_) => crate::gamecheck::clear_problem(&data, &req.rom),
        Err(Refusal::Busy | Refusal::Cancelled | Refusal::SystemLauncher) => {}
        Err(r) => crate::gamecheck::note_problem(&data, &req.rom, &crate::gamecheck::cause_of(r)),
    }
    let session = match opened {
        Ok(s) => s,
        Err(Refusal::Cancelled) => {
            let _ = std::fs::remove_file(data.join("playing.json"));
            back_to_shelf(args)
        }
        Err(Refusal::SystemLauncher) => fallback(&req, &sd, os, &cfg, "shared save selected", args),
        Err(Refusal::UnsafeSave(e)) => {
            crate::log(&e);
            back_failed(&req, "Save path unavailable", false, args)
        }
        Err(Refusal::Busy) => {
            crate::log("player: another player holds the saves: back to the shelf, nothing touched");
            back_to_shelf(args)
        }
        Err(_) if std::env::var_os("POCKET_MINI_TRANSFER").is_some() => {
            back_failed(&req, "Game could not start", false, args)
        }
        Err(Refusal::FellOver) => {
            back_failed(&req, "Core stopped during launch", false, args)
        }
        Err(r) => fallback(&req, &sd, os, &cfg, &r.to_string(), args),
    };
    let info = &session.core.info;
    crate::log(&format!(
        "player: {} {} loaded in {} ms: {}x{} (aspect {:.3}), {:.2} fps, {:.0} Hz, saves {}{}",
        info.name,
        info.version,
        t.elapsed().as_millis(),
        session.av.geometry.base_width,
        session.av.geometry.base_height,
        session.av.geometry.aspect_ratio,
        session.av.timing.fps,
        session.av.timing.sample_rate,
        session.paths.saves.display(),
        if session.resumed { ", went on from its resume point" } else { "" }
    ));
    let mut fb = match crate::fb::Framebuffer::open(&cfg.fb, crate::probe::setup(&cfg)) {
        Ok(f) => f,
        Err(e) => {
            crate::log(&format!("player: framebuffer {}: {e}", cfg.fb));
            let s = session;
            drop(s);
            unmark(&data);
            back_to_shelf(args)
        }
    };
    // Paced by the core's own clock, never by a wait for the panel's blank of our own (that would wait twice). On the
    // Mini's "MStar FB0" the pan itself still waits for the blank (fb.rs): a frame is then core + picture + the rest of
    // the period, which is why the picture has to stay well under one period.
    fb.vsync = crate::fb::Vsync::Off;
    let (fw, fh) = fb.size();
    let (pw, ph) = if std::env::var_os("POCKET_MINI_SIZE").is_some() { crate::size_of(args) } else { crate::ui::picture_for(fw, fh) };
    let mut buttons = match crate::input::Buttons::open(&cfg.inputs, crate::input::Keymap::new(&cfg.keys), true) {
        Ok(b) => b,
        Err(e) => {
            crate::log(&format!("player: buttons {:?}: {e}", cfg.inputs));
            Player::new(session, fb, pw as usize, ph as usize, Default::default(), &req.title, &data).finish();
            back_to_shelf(args)
        }
    };
    buttons.trace = cfg.trace;
    let settings = crate::settings::Settings::load(&data);
    crate::words::set(settings.lang.unwrap_or_else(|| crate::words::allium_lang(&crate::ui::allium_base(&sd))));
    let mut player = Player::new(session, fb, pw as usize, ph as usize, settings, &req.title, &data);
    player.sd = Some(sd.clone());
    player.battery = crate::battery::Battery::polling();
    player.battery.poll();
    // Reopen the audio helper after a pipe loss or sleep.
    let dsp = std::env::var("POCKET_MINI_DSP").unwrap_or_else(|_| "/dev/dsp".into());
    let has_fifo = dsp == "/dev/dsp" && crate::sound::has_audio_fifo(Path::new(crate::sound::AUDIO_FIFO_DIR));
    let ways = crate::sound::ways_for(
        std::env::var("POCKET_MINI_SOUND_PRELOAD").ok().as_deref(),
        has_fifo,
        crate::sound::has_padsp(&sd),
    );
    let open_audio = || match crate::sound::PlayerCmd::this_program(&dsp, ways.clone()).map(crate::sound::Stream::open) {
        Some(Ok(s)) => {
            crate::log(&format!("player: sound {} at {} Hz", s.way, s.rate));
            Some(s)
        }
        Some(Err(e)) => {
            crate::log(&format!("player: no sound ({e})"));
            None
        }
        None => None,
    };
    let mut audio = open_audio();
    let mut retry_audio = Instant::now() + Duration::from_secs(5);
    let (pacer, note) = crate::timing::probe();
    crate::log(&note);
    let mut rs = Resampler::default();
    let mut pad = Pad::default();
    let mut raw = Vec::with_capacity(64);
    let mut events = Vec::with_capacity(64);
    let mut next = Instant::now();
    let mut last_flush = Instant::now();
    let mut stats = Stats::default();
    let mut said = Instant::now();
    let mut rewind_hold_ticks: u32 = 0;
    let mut warned = player.s.save_warning.is_some();
    let mut pause_minute = pocket_ui::play_time::now_secs() / 60;
    let exit = loop {
        if crate::QUIT.load(Relaxed) {
            crate::log("player: asked to end (power off): the save is written");
            if let Some(a) = audio.take() {
                a.close();
            }
            player.finish();
            std::process::exit(0);
        }
        if crate::RESUMED.swap(false, Relaxed) {
            buttons.flush();
            rewind_hold_ticks = 0;
            if let Some(a) = audio.take() {
                a.close();
            }
            rs = Resampler::default();
            retry_audio = Instant::now();
            player.wake(&mut pad);
            next = Instant::now();
            continue;
        }
        buttons.poll_events(&mut raw, &mut events);
        if crate::RESUMED.load(Relaxed) {
            continue;
        }
        let mut ended = None;
        let mut rewound_now = false;
        for &e in &events {
            if !pad.fresh(e) {
                continue;
            }
            if player.pause.is_some() {
                if e.value != 0 && e.key != Key::Power {
                    if let Some(x) = player.pause_key(e.key) {
                        ended = Some(x);
                        break;
                    }
                    if player.pause.is_none() {
                        pad.release_all();
                        next = Instant::now();
                    }
                }
                continue;
            }
            match pad.feed(e) {
                PadOut::Pause => {
                    player.open_pause();
                    pad.release_all();
                }
                PadOut::FastForward => {
                    player.speed = if player.speed > 1 { 1 } else { player.prefs.speed.clamp(2, 3) };
                    crate::log(&format!("player: fast forward {}", if player.speed > 1 { format!("{}x", player.speed) } else { "off".into() }));
                }
                PadOut::Rewind => {
                    rewound_now = player.begin_rewind(&mut pad);
                    rewind_hold_ticks = 0;
                }
                PadOut::None => {}
            }
        }
        if let Some(x) = ended {
            break x;
        }
        if player.pause.is_some() {
            buttons.wait_any(250);
            player.battery.poll();
            let min_now = pocket_ui::play_time::now_secs() / 60;
            if player.battery.take_fresh() || min_now != pause_minute {
                pause_minute = min_now;
                player.paint_pause();
            }
            continue;
        }
        if pad.rewinding() {
            if !rewound_now && player.rewind.depth() > 0 {
                rewind_hold_ticks += 1;
                if rewind_hold_ticks >= 6 {
                    rewind_hold_ticks = 0;
                    player.begin_rewind(&mut pad);
                }
            }
            let period = host::frame_period(player.s.av.timing.fps);
            next += period;
            let now = Instant::now();
            if next + period * 4 < now {
                next = now;
            }
            pacer.until(next);
            continue;
        }
        rewind_hold_ticks = 0;
        player.watch_battery();
        let t0 = Instant::now();
        let (core_took, picture_took) = player.frame(pad.bits());
        // A core that asks for OpenGL after the game loaded, or never gives a picture: the system's launcher plays it
        // (the battery save stays as last written).
        let broke = if host::hw_render_requested() {
            Some("the core asked for OpenGL while playing")
        } else if !player.seen_picture && stats.frames >= NO_PICTURE_FRAMES {
            Some("the core gave no picture")
        } else {
            None
        };
        if let Some(why) = broke {
            if let Some(a) = audio.take() {
                a.close();
            }
            player.abort();
            if std::env::var_os("POCKET_MINI_TRANSFER").is_some() {
                back_failed(&req, "Game could not start", false, args)
            }
            fallback(&req, &sd, os, &cfg, why, args);
        }
        if stats.frames == 0 && player.s.save_warning.is_some() {
            // The battery save is kept as it is: said at once, the game waits in the pause menu.
            player.open_pause();
            pad.release_all();
        }
        if player.speed == 1 {
            if audio.is_none() && Instant::now() >= retry_audio {
                rs = Resampler::default();
                audio = open_audio();
                retry_audio = Instant::now() + Duration::from_secs(5);
                next = Instant::now();
            }
            if let Some(a) = audio.as_mut() {
                let in_rate = player.s.av.timing.sample_rate;
                // Half a percent either way at most: fuller than half, a little less sound; emptier, a little more.
                let adjust = 1.0 + 0.005 * (1.0 - 2.0 * a.fill() as f64);
                let step = in_rate / (a.rate as f64 * adjust);
                host::with(|s| rs.run(&s.audio, step));
                match a.write(&rs.out) {
                    Ok(true) => {}
                    Ok(false) => stats.dropped += 1,
                    Err(e) => {
                        crate::log(&format!("player: the sound stopped ({e})"));
                        if let Some(a) = audio.take() {
                            a.close();
                        }
                        retry_audio = Instant::now();
                    }
                }
            }
        }
        stats.frames += 1;
        if stats.frames == 120 {
            player.settled();
        }
        stats.run += core_took;
        stats.show += picture_took;
        stats.worst = stats.worst.max(t0.elapsed());
        if last_flush.elapsed() >= Duration::from_secs(5) {
            last_flush = Instant::now();
            if !player.flush() && player.pause.is_none() && !warned {
                warned = true;
                player.open_pause();
                pad.release_all();
            }
        }
        if said.elapsed() >= Duration::from_secs(60) {
            said = Instant::now();
            crate::log(&stats_line(&stats));
        }
        let period = host::frame_period(player.s.av.timing.fps);
        next += period;
        let now = Instant::now();
        if next + period * 4 < now {
            // Far behind (a slow core, a stop): no catching up, from now on.
            next = now;
        }
        pacer.until(next);
    };
    crate::log(&stats_line(&stats));
    match exit {
        Exit::Shelf => {
            if let Some(a) = audio.take() {
                a.close();
            }
            if let Some(id) = &player.target {
                std::env::set_var("POCKET_MINI_NEXT", &id.rom_path);
                std::env::set_var("POCKET_MINI_NEXT_CORE", &id.core_name);
            }
            player.abort();
            crate::log("player: back to the shelf");
            back_to_shelf(args)
        }
    }
}

fn stats_line(s: &Stats) -> String {
    let n = s.frames.max(1) as f64;
    format!(
        "player: {} frames, core {:.2} ms, picture {:.2} ms a frame, slowest {:.1} ms, sound pieces dropped {}",
        s.frames,
        s.run.as_secs_f64() * 1000.0 / n,
        s.show.as_secs_f64() * 1000.0 / n,
        s.worst.as_secs_f64() * 1000.0,
        s.dropped
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The mock core with a 2 MiB state and no battery memory: the resume point needs more memory than the battery
    /// save's check asks for.
    const BIG_STATE_CORE: &str = concat!(
        "#define retro_serialize_size mock_serialize_size\n",
        "#define retro_get_memory_size mock_get_memory_size\n",
        include_str!("testdata/mock_core.c"),
        "\n#undef retro_serialize_size\n#undef retro_get_memory_size\n",
        "size_t retro_serialize_size(void) { return 2u << 20; }\n",
        "size_t retro_get_memory_size(unsigned id) { (void)id; return 0; }\n",
    );

    /// A card with two games and a core of its own (built onto it, so no other test shares its globals).
    struct Card {
        sd: PathBuf,
        data: PathBuf,
        core: PathBuf,
    }

    impl Card {
        fn new(name: &str) -> Card {
            let sd = std::env::temp_dir().join(format!("mini-play-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&sd);
            let core = sd.join("RetroArch/.retroarch/cores/gpsp_libretro.so");
            let data = sd.join(".pocket-mini");
            for d in [core.parent().unwrap(), &data, &sd.join("Roms/GBA"), &sd.join("Saves/CurrentProfile")] {
                std::fs::create_dir_all(d).unwrap();
            }
            for game in ["Amber Valley", "Blue Harbour"] {
                std::fs::write(sd.join(format!("Roms/GBA/{game}.gba")), b"R\0").unwrap();
            }
            let src = sd.join("core.c");
            std::fs::write(&src, BIG_STATE_CORE).unwrap();
            let cc = std::env::var("CC").unwrap_or_else(|_| "cc".into());
            assert!(std::process::Command::new(cc).args(["-shared", "-fPIC", "-O1", "-o"]).arg(&core).arg(&src).status().unwrap().success());
            Card { sd, data, core }
        }

        fn play(&self, game: &str) -> Player {
            let rom = self.sd.join(format!("Roms/GBA/{game}.gba"));
            let req = Request { core: self.core.clone(), rom, title: game.into(), system: "gba".into(), ..Default::default() };
            let s = open(&req, &self.sd, &self.data).unwrap_or_else(|e| panic!("{e}"));
            let fb = crate::fb::Framebuffer::file(&self.sd.join("fb"), 640, 480, 3, false).unwrap();
            let mut p = Player::new(s, fb, 640, 480, Default::default(), game, &self.data);
            p.sd = Some(self.sd.clone());
            p
        }

        /// Every file of the resume points, by name: its size and checksum.
        fn moments(&self) -> std::collections::BTreeMap<PathBuf, (u64, u32)> {
            let dir = std::fs::read_dir(auto_resume_store(&self.data).dir()).unwrap();
            dir.flatten().map(|e| (e.path(), core_rewind::digest(&e.path()).unwrap())).collect()
        }
    }

    impl Drop for Card {
        fn drop(&mut self) {
            low_memory(false);
            let _ = std::fs::remove_dir_all(&self.sd);
        }
    }

    /// 21 MiB free of 128: enough for the battery save's check (20 MiB), too little for a 2 MiB resume point (22 MiB).
    fn low_memory(on: bool) {
        crate::memory::SAMPLE.set(on.then_some((128 << 20, 21 << 20, 32 << 20)));
    }

    fn counter(p: &mut Player) -> u32 {
        u32::from_le_bytes(p.s.core.serialize().unwrap()[..4].try_into().unwrap())
    }

    fn press_a(p: &mut Player, frames: u32) {
        for _ in 0..frames {
            p.frame(1 << pad::A);
        }
    }

    /// Leaving the game from the pause menu's last row.
    fn quit(p: &mut Player) -> Option<Exit> {
        p.open_pause();
        p.pause_key(Key::Up);
        p.pause_key(Key::A)
    }

    /// Too little memory for the resume point: the game stays and asks, the point from before stays as it was. A tries
    /// again, B goes back to the menu, X leaves without it.
    #[test]
    fn leaving_with_too_little_memory_asks_and_keeps_the_last_moment() {
        let card = Card::new("low-memory");
        let mut p = card.play("Amber Valley");
        press_a(&mut p, 3);
        p.finish();

        let mut p = card.play("Amber Valley");
        assert!(p.s.resumed);
        press_a(&mut p, 2);
        let before = card.moments();
        assert!(before.values().any(|(size, _)| *size == 2 << 20), "the moment from before");
        low_memory(true);
        assert_eq!(quit(&mut p), None, "the game does not end by itself");
        assert_eq!(p.pause.as_ref().unwrap().note.as_deref(), Some("Low memory for resume"));
        assert_eq!(p.pause_key(Key::A), None, "still too little");
        assert_eq!(p.pause_key(Key::B), None);
        assert!(!p.retry && p.pause.as_ref().unwrap().note.is_none(), "B: the pause menu again");
        assert_eq!(p.pause_key(Key::A), None);
        assert_eq!(card.moments(), before);
        low_memory(false);
        assert_eq!(p.pause_key(Key::A), Some(Exit::Shelf), "memory is free again");
        p.abort();

        let mut p = card.play("Amber Valley");
        assert!(p.s.resumed);
        assert_eq!(counter(&mut p), 5, "the newest moment");
        press_a(&mut p, 1);
        let before = card.moments();
        low_memory(true);
        assert_eq!(quit(&mut p), None);
        assert_eq!(p.pause_key(Key::X), Some(Exit::Shelf), "leaving anyway");
        p.abort();
        assert_eq!(card.moments(), before);
    }

    /// Switching to another game needs the moment even with auto-resume off: too little memory asks and starts nothing.
    /// Leaving for the shelf with auto-resume off needs none and ends at once, as before.
    #[test]
    fn switching_games_with_too_little_memory_asks_even_with_auto_resume_off() {
        let card = Card::new("low-memory-switch");
        let mut p = card.play("Amber Valley");
        press_a(&mut p, 3);
        p.finish();

        let mut p = card.play("Blue Harbour");
        p.prefs.auto_resume = false;
        press_a(&mut p, 7);
        p.open_pause();
        let before = card.moments();
        low_memory(true);
        for leave in [Key::B, Key::Menu, Key::X] {
            p.pause_key(Key::Select);
            assert_eq!(p.pause_key(Key::A), None, "the other game does not start");
            assert!(p.retry && p.target.is_some());
            let out = p.pause_key(leave);
            assert_eq!(out, (leave == Key::X).then_some(Exit::Shelf));
            assert!(p.target.is_none(), "{leave:?} gives the switch up");
            p.retry = false;
        }
        p.pause_key(Key::Select);
        assert_eq!(p.pause_key(Key::A), None);
        assert_eq!(card.moments(), before);
        low_memory(false);
        assert_eq!(p.pause_key(Key::A), Some(Exit::Shelf));
        assert!(p.target.as_ref().unwrap().rom_path.ends_with("Amber Valley.gba"));
        p.abort();

        let mut p = card.play("Blue Harbour");
        assert!(p.s.resumed);
        assert_eq!(counter(&mut p), 7);
        p.prefs.auto_resume = false;
        low_memory(true);
        assert_eq!(quit(&mut p), Some(Exit::Shelf), "nothing to keep: no question");
        p.abort();
    }
}
