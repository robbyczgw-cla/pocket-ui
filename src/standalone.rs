//! PS2 (ARMSX2), GameCube and Wii (Dolphin) and 3DS (Azahar) as first-class guests of the pause menu: Save,
//! Load, save on Quit and resume on the next start, each through the emulator's own control channel. See
//! docs/BIG-EMULATORS.md.
//!
//! - ARMSX2 (a PCSX2 fork) keeps PCSX2's PINE socket: save/load a slot, ask for the status and the disc.
//! - ROCKNIX's Dolphin nogui has pad hotkeys patched in: HOTKEY+R saves, HOTKEY+L loads, HOTKEY+Up/Down pick
//!   the slot (HOTKEY is Select unless `hotkey_enable_button` says Guide). We press them through
//!   InputPlumber, which feeds the virtual pad Dolphin reads. InputPlumber can only press buttons, and GC L/R
//!   come from the analog triggers, so the controller profiles also take HOTKEY + a stick click as L and R.
//!   Wii games read the same GameCube pad for the hotkeys; the emulated Wiimote is told to ignore what our
//!   chords press while a stick click is held.
//! - Azahar has Qt keyboard shortcuts (Quick Save Alt+S, Quick Load Alt+L) and one quick slot. We press the
//!   keys on InputPlumber's keyboard; the resume state is kept in a file of our own and swapped into the
//!   quick slot only while Azahar saves or loads it.
//!
//! States (`states.rs`): Save writes manual slots 1 to 8 (Azahar has one), the state written on Quit and before
//! sleep has a place of its own, never a manual slot, and is loaded again shortly after the next start, and Load
//! first keeps what it replaces as "Before load" until the next Quit.
//! - ARMSX2: PINE saves and loads by slot number; slots 1 to 8 are its own, the auto state is 99, "Before load" 98.
//! - Dolphin: slots 1 to 8 are stepped to with the hotkeys (`dolphin::chords`); the auto and undo states are files
//!   of ours (`<game>.pocket-auto`, `.pocket-undo`) that pass through the slot ROCKNIX's hotkeys start on (`.s00`).
//! - Azahar: its quick slot is the one manual slot; the other states are files of ours, passed through it.

use crate::image::Image;
use crate::states::{StateSet, Target};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// How long the main loop waits after Quit before it stops the whole process group itself: saving the state,
/// shutting the VM down and flushing the memory cards take 2–6 s, and `quit` gives up on its own after at most
/// `quit_worst` (30.5 s for ARMSX2), after waiting for its turn behind a resume load that is still watching its file
/// ([`LOAD_WAIT`]) and with the copies of a Continue that didn't load (`keep_dated`, seconds). Stopping the game sooner
/// would cut that short.
pub const QUIT_GRACE: Duration = Duration::from_secs(46);

/// How long `quit` waits for each step before it moves on: the state to be written, ARMSX2's VM to shut down,
/// the process to end after the second SIGTERM, Azahar to close its window (about a second once it is in front), and
/// before SIGKILL.
const SAVE_WAIT: Duration = Duration::from_secs(12);
const VM_SHUTDOWN_WAIT: Duration = Duration::from_secs(10);
const EXIT_WAIT: Duration = Duration::from_millis(500);
const AZAHAR_EXIT_WAIT: Duration = Duration::from_secs(8);
const KILL_WAIT: Duration = Duration::from_secs(8);
/// RetroArch's `QUIT` closes the core (the HDD image and caches are flushed) and the window in about a second.
const RA_EXIT_WAIT: Duration = Duration::from_secs(10);
/// An Xbox state (hakuX-lr's experimental save states, `hakux::TRANSIT_SLOTS`): the core takes the whole console and the
/// cache drive's files it refers to (15 to 250+ MiB; 10 s and more on an SM8550), then RetroArch writes it. Our own
/// limit, generous: the real times are logged ("standalone: xbox state … after …").
const XBOX_SAVE_WAIT: Duration = Duration::from_secs(90);
/// An Xbox load: RetroArch asks the core for a state's size first (a whole capture), then the core boots the state's
/// game again in the process.
const XBOX_LOAD_WAIT: Duration = Duration::from_secs(60);
/// The main loop's wait after an Xbox Quit that writes a state: an action still under way first (a Save, or the
/// Continue's load: the Quit waits for its turn, the longest of them is a save), then the Quit's own save, RetroArch's
/// exit, the signals, and slack.
pub const XBOX_STATES_GRACE: Duration = XBOX_SAVE_WAIT
    .saturating_add(XBOX_SAVE_WAIT)
    .saturating_add(RA_EXIT_WAIT)
    .saturating_add(KILL_WAIT)
    .saturating_add(Duration::from_secs(6));
/// The longest an ARMSX2 Quit takes when every step runs out its time.
pub const ARMSX2_QUIT_WORST: Duration = SAVE_WAIT.saturating_add(VM_SHUTDOWN_WAIT).saturating_add(EXIT_WAIT).saturating_add(KILL_WAIT);


/// How long the main loop waits after a guest's Quit (`guest::WORST` plus slack) before it stops the process group.
pub const GUEST_GRACE: Duration = Duration::from_secs(20);

pub(crate) const SYSTEM_CFG: &str = "/storage/.config/system/configs/system.cfg";

/// What an emulator did with a state file pocket-ui asked it to load, as inotify saw it (`azahar::opened::Watch`).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Opened {
    /// Opened and kept open while it was read whole: loaded.
    Held,
    /// Opened only for moments: a header read, then turned down (Dolphin checks the game id and its state version
    /// before it reads on).
    Brief,
    /// Never opened: the request didn't reach the emulator, or it wasn't ready to take it.
    Never,
}

/// What a load came to (`load_target`).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Loaded {
    /// Not asked for: no file, or the keys or PINE didn't go out.
    NotSent,
    /// Asked for, with nothing watching whether the emulator took it (a manual slot of Dolphin or Azahar).
    Sent,
    /// Asked for, and what the emulator did with the file.
    Watched(Opened),
}

impl Loaded {
    /// Only a file the emulator read whole counts: anything else may have left the game where it was.
    fn confirmed(self) -> bool {
        self == Loaded::Watched(Opened::Held)
    }
}

/// What the pause menu says while the game runs after a Continue that didn't load (`resume`).
pub const NOT_RESUMED_MENU: &str = "Couldn't load where you quit. Load › Where I quit tries again.";
/// What the shelf says after such a game when the card had no room to copy that moment, so the Quit saved nothing over it.
pub const NOT_RESUMED_NO_ROOM: &str = "Couldn't load where you quit, and the card is too full to keep that moment and save a new one. This session wasn't saved; your earlier moment is still there.";
/// What the shelf says after such a game: the moment the start couldn't load is still there (`save_resume`).
pub const NOT_RESUMED: &str = "Couldn't load where you quit, so the game started from its own save. That moment is kept: Load lists it.";

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Emu {
    Armsx2,
    Dolphin,
    Azahar,
    /// Xbox: hakuX in ROCKNIX's RetroArch (`hakux.rs`).
    Hakux,
    /// ROCKNIX's emulators on their own that only have pocket-ui's pause menu Options and This game rows (`emu_settings`,
    /// `emu_settings::options_emu`): `detect` never names them, so pocket-ui doesn't drive their states or their quit, and
    /// the game keeps "its own saves" as before.
    OptionsOnly(OptionsOnly),
}

/// The emulators of `Emu::OptionsOnly`, each with its table in `emu_settings`.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum OptionsOnly {
    /// PSP: PPSSPP (`ppsspp-sa`).
    Ppsspp,
    /// PlayStation: DuckStation (`duckstation-sa`).
    DuckStation,
    /// Nintendo 64: Mupen64Plus (`mupen64plus-sa`).
    Mupen64Plus,
    /// Dreamcast: Flycast (`flycast-sa`).
    Flycast,
    /// Nintendo DS: melonDS (`melonds-sa`).
    MelonDs,
    /// Nintendo 64: Gopher64 (`gopher64-sa`).
    Gopher64,
    /// Xbox: xemu (`xemu-sa`).
    Xemu,
    /// Nintendo DS: DSperate on its own (`dsperate-sa`); pocket-core's `dsperate` core is another route.
    Dsperate,
    /// Sega Model 3: Supermodel (`supermodel-sa`), whose rows pocket-ui writes into its Supermodel.ini before each start.
    Supermodel,
}

impl Emu {
    /// The emulators handled here. Dolphin's Qt build has no pad hotkeys; WiiWare and xemu stay
    /// without (Continue/Quit only); Wii U and PS3 are `guest`s. Xbox's hakuX has Continue/Quit and gets the rest with save states (`hakux`).
    pub fn detect(system: &str, emulator: &str, core: &str) -> Option<Emu> {
        match (system, emulator) {
            ("ps2", "armsx2") => Some(Emu::Armsx2),
            ("gamecube" | "wii", "dolphin") if !core.contains("qt") => Some(Emu::Dolphin),
            ("3ds", "azahar") => Some(Emu::Azahar),
            ("xbox", "hakux") => Some(Emu::Hakux),
            _ => None,
        }
    }

    /// Whether the state file names of this game are known: Dolphin names WAD channels after an id inside the
    /// file, Azahar names CIA and compressed games after a title id we don't read.
    fn handles(self, rom: &Path) -> bool {
        matches!(self, Emu::Armsx2 | Emu::Hakux) || state_base(self, rom).is_some()
    }

    /// Start of the emulator's process name (`comm` is cut at 15 characters).
    fn process(self) -> &'static str {
        match self {
            Emu::Armsx2 => "armsx2-qt",
            Emu::Dolphin => "dolphin-emu-nog",
            Emu::Azahar => "azahar",
            Emu::Hakux => "retroarch",
            // Never a session of ours: no process to find.
            Emu::OptionsOnly(_) => "",
        }
    }
}

/// The part of the state file names before the slot, as far as the game file tells it. ARMSX2 names its
/// states after the disc, which is learned once the game runs.
fn state_base(emu: Emu, rom: &Path) -> Option<String> {
    match emu {
        Emu::Armsx2 => None,
        Emu::Dolphin => dolphin::state_base(rom),
        Emu::Azahar => azahar::title_id(rom).map(|t| format!("{t:016X}")),
        // RetroArch names its states after the content without its extension.
        Emu::Hakux => rom.file_stem().and_then(|s| s.to_str()).map(str::to_string),
        // Never a session of ours (`Emu::OptionsOnly`).
        Emu::OptionsOnly(_) => None,
    }
}

/// ROCKNIX's `get_setting`: the game's own value, then the system's, then the global ones; empty is unset.
fn rocknix_setting<'a>(cfg: &'a str, key: &str, system: &str, game: &str) -> Option<&'a str> {
    let keys = [
        format!("{system}[\"{game}\"].{key}"),
        format!("{system}.{key}"),
        format!("system.{key}"),
        key.to_string(),
        format!("global.{key}"),
    ];
    keys.iter().find_map(|k| {
        cfg.lines()
            .find_map(|l| l.strip_prefix(k.as_str())?.strip_prefix('='))
            .map(str::trim)
            .filter(|v| !v.is_empty())
    })
}

/// Whether ROCKNIX's `hotkey_enable_button` makes Guide Dolphin's hotkey button for this game (Select otherwise).
fn hotkey_is_guide(system: &str, rom: &Path) -> bool {
    hotkey_is_guide_at(Path::new(SYSTEM_CFG), system, rom)
}

fn hotkey_is_guide_at(path: &Path, system: &str, rom: &Path) -> bool {
    let cfg = std::fs::read_to_string(path).unwrap_or_default();
    let game = rom.file_name().and_then(|n| n.to_str()).unwrap_or_default();
    rocknix_setting(&cfg, "hotkey_enable_button", system, game) == Some("mode")
}

#[derive(Clone)]
struct Session {
    emu: Emu,
    system: String,
    rom: PathBuf,
    /// State names without the slot: from the game file, or for ARMSX2 "<serial> (<CRC>)" once the game runs.
    base: Option<String>,
    /// Which launch this is, so a thread left over from an earlier game does nothing.
    id: u64,
}

static SESSION: Mutex<Option<Session>> = Mutex::new(None);
static LAUNCHES: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

fn current() -> Option<Session> {
    SESSION.lock().ok()?.clone()
}

pub fn still(id: u64) -> bool {
    current().is_some_and(|s| s.id == id)
}

/// One action on the emulator at a time: Save, Load, Quit, the resume load, the save before
/// sleep, an options restart, and the setting hotkeys all step Dolphin's slot with chords it counts globally and pass
/// states through the same transit and quick-slot files; two at once hit the wrong slot or park one file over
/// another's backup. Every worker takes its [`Turn`] first and waits for the one before to finish.
static ACTIONS: Mutex<()> = Mutex::new(());

thread_local! {
    /// The launch the action on this thread belongs to; `chord` and PINE refuse to reach a later game's emulator.
    static BOUND: std::cell::Cell<Option<u64>> = const { std::cell::Cell::new(None) };
}

/// A worker's turn at the emulator, for the game of one launch. Dropped: the next worker's turn.
struct Turn {
    _one: std::sync::MutexGuard<'static, ()>,
}

/// Waits for the actions before to finish, then the turn of `s`; None (and nothing done) when its game has ended
/// meanwhile, so a worker left over from an earlier game never presses keys or sends PINE to the next one.
fn turn(s: &Session) -> Option<Turn> {
    let one = ACTIONS.lock().unwrap_or_else(|e| e.into_inner());
    if !still(s.id) {
        println!("standalone: an action of a game that has ended is dropped");
        return None;
    }
    BOUND.set(Some(s.id));
    Some(Turn { _one: one })
}

impl Drop for Turn {
    fn drop(&mut self) {
        BOUND.set(None);
    }
}

/// False when this thread acts for a launch whose game has ended (a new one may be running in the same emulator).
fn bound_game_runs() -> bool {
    BOUND.get().is_none_or(still)
}

impl Session {
    /// The states of this game, once the names are known (ARMSX2: once the game runs).
    fn states(&self) -> Option<StateSet> {
        // The running game keeps what its start decided; a game on the shelf (id 0, `auto_states`) goes by the setting now.
        let hakux = self.emu == Emu::Hakux
            && if self.id == 0 { crate::hakux::states_for(&self.rom) } else { crate::hakux::states_this_start(&self.rom) };
        self.states_with(hakux)
    }

    /// `states`, with whether this Xbox game has save states given (`hakux::states_for`: the core can, and the player turned
    /// them on).
    fn states_with(&self, hakux_states: bool) -> Option<StateSet> {
        let base = self.base.as_deref()?;
        Some(match self.emu {
            Emu::Armsx2 => StateSet::armsx2(base),
            Emu::Dolphin => StateSet::dolphin(&self.system, base),
            Emu::Azahar => StateSet::azahar(base, self.rom.file_name()?.to_str()?),
            // Only with save states on: else the menu offers none (`no_states_line`).
            Emu::Hakux if hakux_states => StateSet::hakux(base),
            Emu::Hakux | Emu::OptionsOnly(_) => return None,
        })
    }

    /// Where `target` is written.
    fn state_path(&self, target: Target) -> Option<PathBuf> {
        self.states()?.target_path(target).map(Path::to_path_buf)
    }
}

/// The auto state's names for a game that isn't running (`frozen`), the first that exists; None for an emulator
/// without states here. ARMSX2 names its states after what it reads once the game runs: empty, `frozen::Mark` has it.
pub fn auto_states(system: &str, emulator: &str, core: &str, rom: &Path) -> Option<Vec<PathBuf>> {
    let emu = Emu::detect(system, emulator, core).filter(|e| e.handles(rom))?;
    let session = Session { emu, system: system.to_string(), rom: rom.to_path_buf(), base: state_base(emu, rom), id: 0 };
    Some(session.states().map_or(Vec::new(), |s| s.auto))
}

/// The next `launch` leaves the auto state alone (`frozen::AtLaunch::Fresh`): it stays, for Load.
pub fn skip_next_resume() {
    SKIP_RESUME.store(true, std::sync::atomic::Ordering::Relaxed);
}

static SKIP_RESUME: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
static RESUMING: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// The thread that loads the moment into the emulator is still at it (`resume`).
pub fn resuming() -> bool {
    RESUMING.load(std::sync::atomic::Ordering::Relaxed) != 0
}

fn finish_resume(id: u64) {
    let _ = RESUMING.compare_exchange(id, 0, std::sync::atomic::Ordering::Relaxed, std::sync::atomic::Ordering::Relaxed);
}

/// The launch whose Continue isn't in the game: from the start (once the state names are known) until the emulator has
/// read it whole (`resume`, or the player's own Load of it). Its first new Auto keeps the Continue it replaces as a
/// dated copy as well (`keep_dated`), and the shelf says so after the game (06.12.2026: Dolphin never opened a Super
/// Mario Sunshine Continue, the game started fresh, and the next Quits replaced the good state with an early one).
static UNLOADED_FOR: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
/// The launch whose resume load the emulator didn't take, after its one retry: the pause menu says so.
static RESUME_FAILED: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// When the launch of each id began (`launch`): a Continue that didn't load is never replaced by a session shorter than
/// [`SHORT_SESSION`].
static STARTED: Mutex<Option<(u64, Instant)>> = Mutex::new(None);

/// How long the game of launch `id` has run; None for another launch.
fn played(id: u64) -> Option<Duration> {
    STARTED.lock().unwrap_or_else(|e| e.into_inner()).filter(|(i, _)| *i == id).map(|(_, t)| t.elapsed())
}

/// A session after a Continue the emulator didn't take that ends sooner than this writes no new Continue: the player
/// saw the game start over and left (06.12.2026: a player quit Mario Kart: Double Dash!!, Retro Track GP and Beach Spikers
/// 7.5 s in, before the load, and each Quit put the fresh boot in place of his Continue, so the next start loaded that).
const SHORT_SESSION: Duration = Duration::from_secs(60);

/// The Continue Dolphin starts on (`dolphin_launch`, its `-s`): the running launch's Continue, when this start resumes
/// it (not after "Start fresh", `skip_next_resume`). Called just before the game's process starts.
pub fn boot_state() -> Option<PathBuf> {
    let s = current().filter(|s| s.emu == Emu::Dolphin && not_resumed(s.id))?;
    s.states()?.path(Target::Auto).map(Path::to_path_buf)
}

/// The launch whose player asked for a Save or Load in the pause menu (set when asked, before its worker runs): the
/// resume sends no load chord over their move.
static TOUCHED_FOR: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
/// The launch whose player's Save or Load went through: the game holds their own play, no longer the fresh boot the
/// start fell back to, so the [`SHORT_SESSION`] rule no longer holds back its saves (a refused one changes nothing).
static MOVED_FOR: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

fn touched(id: u64) -> bool {
    TOUCHED_FOR.load(std::sync::atomic::Ordering::Relaxed) == id
}

fn moved(id: u64) -> bool {
    MOVED_FOR.load(std::sync::atomic::Ordering::Relaxed) == id
}

/// The boot watch of launch `id`, taken only when it is that launch's (a worker of an ended game leaves the next one's).
fn take_boot(id: u64) -> Option<BootWatch> {
    let mut boot = BOOT.lock().unwrap_or_else(|e| e.into_inner());
    if boot.as_ref().is_some_and(|(b, _)| *b == id) {
        boot.take().map(|(_, w)| w)
    } else {
        None
    }
}

/// The watch of a Dolphin start on its Continue (`booting_on`), until the resume takes it.
static BOOT: Mutex<Option<(u64, BootWatch)>> = Mutex::new(None);

/// `dolphin_launch::prepare` gave Dolphin `-s state`: watched from now, before the process starts, so Dolphin's read
/// can't come before the watch. Only then: a start on ROCKNIX's script as it is has nothing to confirm this way.
pub fn booting_on(state: &Path) {
    let Some(s) = current() else { return };
    let watch = BootWatch::on(state, s.id).map(|w| (s.id, w));
    *BOOT.lock().unwrap_or_else(|e| e.into_inner()) = watch;
}

/// A start that will load a Continue: it isn't in the game until the emulator has read it.
fn expect_resume(s: &Session, skip_load: bool) {
    if !skip_load && s.states().is_some_and(|st| st.path(Target::Auto).is_some()) {
        UNLOADED_FOR.store(s.id, std::sync::atomic::Ordering::Relaxed);
    }
}

/// The emulator has read the Continue of launch `id` after all.
fn resumed_after_all(id: u64) {
    use std::sync::atomic::Ordering::Relaxed;
    let _ = UNLOADED_FOR.compare_exchange(id, 0, Relaxed, Relaxed);
    let _ = RESUME_FAILED.compare_exchange(id, 0, Relaxed, Relaxed);
}

fn not_resumed(id: u64) -> bool {
    id != 0 && UNLOADED_FOR.load(std::sync::atomic::Ordering::Relaxed) == id
}

/// The pause menu's line while the game runs after a Continue the emulator didn't take ([`NOT_RESUMED_MENU`]).
pub fn not_resumed_line() -> Option<&'static str> {
    current().filter(|s| RESUME_FAILED.load(std::sync::atomic::Ordering::Relaxed) == s.id && not_resumed(s.id)).map(|_| NOT_RESUMED_MENU)
}

/// After the game, before `exited`: [`NOT_RESUMED`] once when its Continue never got into it and the game got far enough
/// for that to matter: the load was tried and given up, or a new Auto was written over it. A game that never started
/// keeps its own notice (`main.rs`, `never_started`).
pub fn take_not_resumed() -> Option<&'static str> {
    use std::sync::atomic::Ordering::Relaxed;
    let id = current()?.id;
    if UNLOADED_FOR.compare_exchange(id, 0, Relaxed, Relaxed).is_err() {
        return None;
    }
    if NO_ROOM_FOR.compare_exchange(id, 0, Relaxed, Relaxed).is_ok() {
        return Some(NOT_RESUMED_NO_ROOM);
    }
    let saved_over = [&PREV_KEPT_FOR, &DATED_FOR].iter().any(|m| *m.lock().unwrap_or_else(|e| e.into_inner()) == Some(id));
    (RESUME_FAILED.load(Relaxed) == id || saved_over).then_some(NOT_RESUMED)
}

/// Called before the game is started: writes what the integration needs (and, once, the tuned defaults) into
/// the emulator's config, and starts the thread that resumes from the Quit state. False for other emulators.
/// Whether a game of a Kids Mode's shelf plays in an emulator whose own menus and shortcuts are closed (`defaults::apply`
/// with `set_kids`, docs/KIDS-MODE.md). None: it can't be offered. Some(false): Stop keeps no moment, the game's own saves are
/// all there is (Xbox while its core has no states, Wii channels). Dolphin's Qt builds have no `Emu`, RetroArch and ports neither.
pub fn kids_keeps_moment(system: &str, emulator: &str, core: &str, rom: &Path) -> Option<bool> {
    let emu = Emu::detect(system, emulator, core)?;
    Some(emu.handles(rom) && (emu != Emu::Hakux || crate::hakux::states_for(rom)))
}

/// The next starts are a Kids Mode's: the emulators' own shortcuts are taken away from them.
static KIDS: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub fn set_kids(on: bool) {
    KIDS.store(on, std::sync::atomic::Ordering::Relaxed);
}

fn kids() -> bool {
    KIDS.load(std::sync::atomic::Ordering::Relaxed)
}

/// `gptokeyb`'s environment for a Kids Mode's 3DS game (start_azahar.sh starts it): its HOTKEY, which SELECT + START kills the
/// emulator with and which HOME + a shoulder quick-saves with, is a button the handhelds have not got.
pub const KIDS_GPTOKEYB_ENV: (&str, &str) = ("HOTKEY", "misc1");

/// Kids Mode went off: the emulators' shortcuts back as they were, also for what doesn't start through pocket-ui. Files: on a thread.
pub fn kids_restore(data_dir: &Path) {
    defaults::kids_restore(data_dir);
}

pub fn launch(system: &str, emulator: &str, core: &str, rom: &Path, data_dir: &Path) -> bool {
    // Consumed by this start whatever happens to it: an early return must not leave it for the next game's resume.
    let skip = SKIP_RESUME.swap(false, std::sync::atomic::Ordering::Relaxed);
    let Some(emu) = Emu::detect(system, emulator, core).filter(|e| e.handles(rom)) else {
        exited();
        guest::launch(system, emulator, rom);
        return false;
    };
    defaults::apply(emu, system, rom, data_dir);
    if emu == Emu::Hakux && crate::hakux::prepare(data_dir, rom).is_none() {
        println!("standalone: hakuX's folders or config could not be written");
    }
    let id = LAUNCHES.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1;
    let session = Session {
        emu,
        system: system.to_string(),
        rom: rom.to_path_buf(),
        base: state_base(emu, rom),
        id,
    };
    migrate(&session, data_dir);
    // A slot parked by a Save or Load that pocket-ui didn't see through (Azahar's quick slot, Dolphin's `.s00`)
    // goes back before anything passes through it again.
    if let Some((quick, auto, undo, prev)) = transit_of(&session) {
        azahar::recover_from(&quick, &auto, &[&undo, &prev]);
    }
    if emu == Emu::Hakux {
        recover_staged_prev(&session);
    }
    // "Before load" of a session that didn't end with a Quit is gone with it.
    clear_undo(&session);
    *STARTED.lock().unwrap_or_else(|e| e.into_inner()) = Some((id, Instant::now()));
    if let Ok(mut s) = SESSION.lock() {
        *s = Some(session.clone());
    }
    expect_resume(&session, skip);
    RESUMING.store(id, std::sync::atomic::Ordering::Relaxed);
    std::thread::spawn(move || {
        resume(session, skip);
        finish_resume(id);
    });
    true
}

/// The emulator slot our own states pass through, parked meanwhile (`azahar::park`), with the auto and undo states
/// that pass: Azahar's quick slot, Dolphin's `.s00`. None for ARMSX2 (PINE saves by number) or without state names.
fn transit_of(s: &Session) -> Option<(PathBuf, PathBuf, PathBuf, PathBuf)> {
    let states = s.states()?;
    let quick = match s.emu {
        Emu::Azahar => states.slots.first()?.clone(),
        Emu::Dolphin => StateSet::dolphin_transit(&s.system, s.base.as_deref()?),
        Emu::Armsx2 | Emu::Hakux | Emu::OptionsOnly(_) => return None,
    };
    Some((quick, states.auto.first()?.clone(), states.undo.clone(), states.prev.clone()))
}

/// The game ended (by any route).
pub fn exited() {
    if let Ok(mut s) = SESSION.lock() {
        *s = None;
        RESUMING.store(0, std::sync::atomic::Ordering::Relaxed);
    }
    // A watch the resume never took (no window): its thread ends.
    drop(BOOT.lock().unwrap_or_else(|e| e.into_inner()).take());
    #[cfg(target_os = "linux")]
    drop(BRIDGE.lock().unwrap_or_else(|e| e.into_inner()).take());
    guest::ended();
    restore_performance();
    settle_governors();
}

/// An emulator that was killed hard takes runemu.sh's clean-up with it and leaves every cluster on `performance`,
/// which runemu.sh sets at its start (soak 2026-11-01: Dolphin killed on the Odin). Once no emulator and no runemu.sh
/// is left, a cluster still on `performance` goes to the governor the system settings name (`system.cpugovernor`,
/// default `ondemand`), unless the player chose `performance` there.
fn settle_governors() {
    if crate::proc::mock() {
        return;
    }
    std::thread::spawn(|| {
        let n = settle_governors_after(Path::new("/"), || std::thread::sleep(Duration::from_secs(1)), || {
            emulator_running() || find_pid(None, "runemu.sh").is_some()
        });
        if n > 0 {
            println!("standalone: {n} cpu clusters were left on performance after the game; back to the system's governor");
        }
    });
}

/// Wait for a clean exit; a game starting during the grace period cancels this cleanup permanently.
fn settle_governors_after(root: &Path, mut wait: impl FnMut(), mut running: impl FnMut() -> bool) -> usize {
    for _ in 0..8 {
        wait();
        if running() { return 0; }
    }
    let cfg = std::fs::read_to_string(root.join(SYSTEM_CFG.trim_start_matches('/'))).unwrap_or_default();
    settle_governors_in(root, &cfg)
}

/// Writes the system's governor to every cluster of `root` that is on `performance`; how many were changed.
#[cfg(not(feature = "brick"))]
fn settle_governors_in(root: &Path, cfg: &str) -> usize {
    let wanted = cfg
        .lines()
        .filter_map(|l| l.trim().strip_prefix("system.cpugovernor="))
        .next_back()
        .map(str::trim)
        .filter(|g| !g.is_empty())
        .unwrap_or("ondemand");
    if wanted == "performance" {
        return 0;
    }
    let Ok(dir) = std::fs::read_dir(root.join("sys/devices/system/cpu/cpufreq")) else { return 0 };
    dir.flatten()
        .map(|e| e.path().join("scaling_governor"))
        .filter(|f| std::fs::read_to_string(f).is_ok_and(|g| g.trim() == "performance"))
        .filter(|f| std::fs::write(f, wanted).is_ok())
        .count()
}

#[cfg(feature = "brick")]
fn settle_governors_in(root: &Path, cfg: &str) -> usize {
    let wanted = cfg
        .lines()
        .filter_map(|l| l.trim().strip_prefix("system.cpugovernor="))
        .next_back()
        .map(str::trim)
        .filter(|g| !g.is_empty())
        .unwrap_or(if crate::device::brick() { "performance" } else { "ondemand" });
    if wanted == "performance" {
        return 0;
    }
    let Ok(dir) = std::fs::read_dir(root.join("sys/devices/system/cpu/cpufreq")) else { return 0 };
    dir.flatten()
        .map(|e| e.path().join("scaling_governor"))
        .filter(|f| std::fs::read_to_string(f).is_ok_and(|g| g.trim() == "performance"))
        .filter(|f| std::fs::write(f, wanted).is_ok())
        .count()
}

/// What `set_performance` changed while a standalone game ran, noted in this file until it is undone, so a crash of
/// pocket-ui (and of runemu.sh with it) is undone at its next start (`recover_performance`).
const PERFORMANCE_RESTORE: &str = "/tmp/pocket-ui-standalone.restore";
static POWER: Mutex<Option<crate::power::Power>> = Mutex::new(None);
/// The CPU's lease (`power::Lease`) while `POWER` has changed it: the game before has put it back first, and the
/// next one waits for `restore_performance`. Taken on the worker that applies, never on the UI thread.
static LEASE: Mutex<Option<crate::power::Lease>> = Mutex::new(None);

/// The CPU and GPU profile of the running PS2, GameCube, Wii or 3DS game: `max`, `balanced` (shown as Auto) or
/// `battery` (`emu_settings`, the Options row "Performance"; Quick settings' Performance for a game without its
/// own). Only once the emulator runs: runemu.sh sets ROCKNIX's governor before it starts it, which would replace ours.
pub fn set_performance(level: &str) -> bool {
    use crate::power::{Performance, Power};
    let mode = match level {
        "max" => Performance::Performance,
        "battery" => Performance::Battery,
        _ => Performance::Auto,
    };
    // Before `POWER` is locked: the UI thread's `restore_performance` must never wait for this.
    if LEASE.lock().is_ok_and(|l| l.is_none()) {
        let lease = crate::power::Lease::for_game("standalone");
        if let Ok(mut l) = LEASE.lock() {
            if l.is_none() {
                *l = lease;
            }
        }
    }
    // Read before the lock: the RG556 holds its GPU at the top clock at Performance (`rg556_tuning`, switchable).
    let floor = crate::rg556_tuning::gpu_floor();
    let Ok(mut p) = POWER.lock() else { return false };
    let Ok(mut lease) = LEASE.lock() else { return false };
    // The game ended during the wait: `restore_performance` has been and would not give this lease back.
    if current().is_none() && guest::current().is_none() {
        *lease = None;
        return false;
    }
    // Without the lease the clocks are another game's (`power::Lease`): neither noted nor changed.
    if lease.is_none() {
        println!("standalone: performance {level} not applied: the CPU is still another game's");
        return false;
    }
    drop(lease);
    let power = p.get_or_insert_with(|| Power::with_root("/", PERFORMANCE_RESTORE));
    power.set_gpu_floor(floor);
    let ok = power.set_standalone(mode);
    println!("standalone: performance {level}: {}", if ok { "set" } else { "not possible here" });
    ok
}

/// The game ended: what `set_performance` wrote and is still as it wrote it goes back (runemu.sh has put ROCKNIX's
/// own governors back by then, and those stay).
fn restore_performance() {
    // `POWER` until the lease is gone too: `set_performance` never lets go of it in the middle of this.
    let mut power = POWER.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(mut p) = power.take() {
        p.restore();
    }
    if let Ok(mut l) = LEASE.lock() {
        *l = None;
    }
}

/// At pocket-ui's start: undoes a profile left behind by a crash, once no big emulator runs any more.
pub fn recover_performance() {
    if !Path::new(PERFORMANCE_RESTORE).exists() {
        return;
    }
    std::thread::spawn(|| {
        // A port has the lease without an emulator running: the note waits for it too.
        let _lease = loop {
            while emulator_running() {
                std::thread::sleep(Duration::from_secs(5));
            }
            match crate::power::Lease::for_game("standalone recovery") {
                Some(lease) => break lease,
                None => std::thread::sleep(Duration::from_secs(5)),
            }
        };
        if crate::power::Power::with_root("/", PERFORMANCE_RESTORE).recover() {
            println!("standalone: performance profile of an earlier game undone");
        }
    });
}

/// The Performance choice of the game: its own, its system's, or Games: performance (Auto is Max here,
/// `emu_settings::default_performance`).
fn chosen_performance(system: &str, rom: &Path) -> &'static str {
    chosen_performance_at(Path::new(SYSTEM_CFG),system,rom)
}

fn chosen_performance_at(path: &Path, system: &str, rom: &Path) -> &'static str {
    let cfg = std::fs::read_to_string(path).unwrap_or_default();
    crate::emu_settings::game_performance(system, &cfg, rom.file_name().and_then(|f| f.to_str()).unwrap_or_default())
}

/// A PS2, GameCube, Wii or 3DS game with Save/Load support is running.
pub fn active() -> bool {
    current().is_some()
}

/// The running game's states, if their names are known yet (`Session::states`).
pub fn states() -> Option<StateSet> {
    current()?.states()
}

/// Save from the pause menu into manual slot `target` (the game has just been resumed). `frame` is the picture
/// the menu was opened on, kept next to the state as its preview.
pub fn save(target: Target, frame: Option<Image>) {
    let Some(s) = current() else { return };
    TOUCHED_FOR.store(s.id, std::sync::atomic::Ordering::Relaxed);
    std::thread::spawn(move || {
        let Some(_turn) = turn(&s) else { return };
        action_done();
        if save_target(&s, target) {
            MOVED_FOR.store(s.id, std::sync::atomic::Ordering::Relaxed);
            write_preview(&s, target, frame);
        }
    });
}

/// Load from the pause menu (the game has just been resumed): the state about to be replaced is kept first as
/// "Before load" (`frame`, the picture the menu was opened on, is its preview), and a Quit after the load writes the
/// auto state from the game as it is then.
pub fn load(target: Target, frame: Option<Image>, blocked: impl FnOnce(u64) + Send + 'static) {
    let Some(s) = current() else { return };
    TOUCHED_FOR.store(s.id, std::sync::atomic::Ordering::Relaxed);
    std::thread::spawn(move || {
        let Some(_turn) = turn(&s) else { return };
        action_done();
        if s.states().is_some_and(|st| st.path(target).is_some()) {
            // Loading "Before load" itself leaves it as it is: it is what the next Load of it brings back. An Xbox game keeps
            // none: it would cost a whole state's save before each load (`XBOX_SAVE_WAIT`), on top of the load's own.
            if target != Target::Undo && s.emu != Emu::Hakux {
                if !save_target(&s, Target::Undo) {
                    blocked(s.id);
                    return;
                }
                write_preview(&s, Target::Undo, frame);
            }
            let loaded = load_target(&s, target);
            // Asked for and not seen refused (a manual Dolphin slot is not watched): the player's own moment from here on.
            if loaded.confirmed() || loaded == Loaded::Sent {
                MOVED_FOR.store(s.id, std::sync::atomic::Ordering::Relaxed);
            }
            // The player's own Load of the Continue the start couldn't load: now it is in the game.
            if target == Target::Auto && loaded.confirmed() {
                resumed_after_all(s.id);
            }
        }
    });
}

/// What Quit does, in order. Every step after the first is skipped once the emulator has ended.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Step {
    /// Write the state the next start resumes from.
    SaveResume,
    /// Ask the emulator's window to close, as its own close button would.
    CloseWindow,
    /// Put the game's window in front of the menu again: a client covered by pocket-ui's fullscreen window gets no
    /// frame callbacks, so its presenting stalls, and an emulator that waits for its last frame before it ends never does.
    ShowGame,
    Signal(i32),
    /// Wait until PINE no longer reports a running VM (ARMSX2), at most this long.
    VmDown(Duration),
    /// Wait until the process has ended, at most this long.
    Exit(Duration),
    /// RetroArch's own `QUIT` command, on this game's network port.
    RaQuit,
    /// SIGKILL to the whole process group of the game: whatever is left of RetroArch and the core.
    KillGroup,
    /// SIGKILL every process of the emulator's name in the game's group (not runemu.sh, which restores the governor):
    /// RPCS3 starts a second `rpcs3-sa --error` for its error dialog, which outlives the first and stays on screen.
    KillSame,
}

/// Resume state first, then the emulator's own graceful shutdown (memory cards, settings, caches); force it
/// only if it hangs. Only the emulator is signalled, so runemu.sh lives on to restore the CPU governor and
/// the rest of its clean-up.
fn quit_plan(emu: Emu) -> &'static [Step] {
    use Step::*;
    match emu {
        // The first SIGTERM shuts the VM down (memory cards flushed); started with `-batch -nogui` (`armsx2_launch`)
        // ARMSX2 then ends by itself. Started by ROCKNIX's script as it is, its own game list stays up: the second
        // SIGTERM ends the process once the VM is gone.
        Emu::Armsx2 => &[
            SaveResume,
            Signal(libc::SIGTERM),
            VmDown(VM_SHUTDOWN_WAIT),
            Exit(EXIT_WAIT),
            Signal(libc::SIGTERM),
            Exit(KILL_WAIT),
            Signal(libc::SIGKILL),
        ],
        Emu::Dolphin => &[SaveResume, Signal(libc::SIGTERM), Exit(KILL_WAIT), Signal(libc::SIGKILL)],
        // Azahar's window's close request stops the emulation and saves its config (qt-config.ini, `confirmClose` off
        // so no question comes up). Its window goes in front first: the resume state's save hands the screen back to
        // the menu, and covered, Azahar's Qt close most likely waits for an emulation thread stuck behind the stalled
        // picture (`ShutdownGame` → `emu_thread->wait()`). The Mini V2's Save & quit took 20.7 s (06.11.2026), exactly
        // the save and both 8 s waits: neither the close nor SIGTERM had ended it. SIGTERM is no step: Azahar's SDL input
        // (`SDL_Init(SDL_INIT_GAMECONTROLLER)`, no `SDL_HINT_NO_SIGNAL_HANDLERS`) takes it over and only queues an
        // SDL quit event that its Qt frontend never reads. SIGKILL is what's left if the close hangs (ROCKNIX's own
        // HOME+START quit is `kill -9 azahar`); the resume state is complete by then (`save_target` waits for it).
        Emu::Azahar => &[SaveResume, ShowGame, CloseWindow, Exit(AZAHAR_EXIT_WAIT), Signal(libc::SIGKILL)],
        // The state of a Quit only when the core has states (`Session::states`; else the step finds no file name and
        // does nothing). RetroArch's own QUIT first (it leaves the core cleanly), then the signals, then the group.
        Emu::Hakux => &[SaveResume, RaQuit, Exit(RA_EXIT_WAIT), Signal(libc::SIGTERM), Exit(KILL_WAIT), KillGroup],
        // Never a session of ours: the pause menu's generic Quit closes its window (`Emu::OptionsOnly`).
        Emu::OptionsOnly(_) => &[Signal(libc::SIGTERM), Exit(KILL_WAIT), Signal(libc::SIGKILL)],
    }
}

/// The steps of a Quit (`save`) or of a "Quit without saving", which leaves out the resume state and goes
/// straight to the emulator's own shutdown (its memory cards and in-game saves are flushed as on every exit).
fn quit_steps(emu: Emu, save: bool) -> impl Iterator<Item = Step> {
    quit_plan(emu).iter().copied().filter(move |s| save || *s != Step::SaveResume)
}

/// The longest a Quit takes when every step runs out its time.
#[cfg(test)]
fn quit_worst(emu: Emu) -> Duration {
    quit_worst_of(emu, true)
}

fn quit_worst_of(emu: Emu, save: bool) -> Duration {
    quit_steps(emu, save).fold(Duration::ZERO, |sum, step| match step {
        Step::SaveResume => sum + save_wait(emu),
        Step::VmDown(d) | Step::Exit(d) => sum + d,
        Step::CloseWindow | Step::ShowGame | Step::Signal(_) | Step::RaQuit | Step::KillGroup | Step::KillSame => sum,
    })
}

/// How long a state's save may take: an Xbox state much longer than the others.
fn save_wait(emu: Emu) -> Duration {
    if emu == Emu::Hakux { XBOX_SAVE_WAIT } else { SAVE_WAIT }
}

/// How long the main loop waits after a Quit of the running big emulator before it stops the game (`quit::grace`): an
/// Xbox game with save states writes one first and gets `XBOX_STATES_GRACE`; every other `QUIT_GRACE`.
pub fn quit_grace() -> Duration {
    if current().is_some_and(|s| s.emu == Emu::Hakux && s.states().is_some()) { XBOX_STATES_GRACE } else { QUIT_GRACE }
}

/// Quit from the pause menu (the game has just been resumed): write the resume state (`save`; "Quit without
/// saving" leaves the one of the last Quit as it is), then let the emulator shut down by itself; force it only
/// if it hangs.
pub fn quit(pgid: Option<i32>, frame: Option<Image>, save: bool) {
    let Some(s) = current() else { return };
    std::thread::spawn(move || {
        // After a Save or Load still under way, never in the middle of it.
        let Some(_turn) = turn(&s) else { return };
        let started = Instant::now();
        println!("standalone: quitting {:?}{}, at most {:?}", s.emu, if save { "" } else { " without saving" }, quit_worst_of(s.emu, save && s.states().is_some()));
        if quit_steps(s.emu, save).next() == Some(Step::SaveResume) {
            // RetroArch can hang presenting to a window the menu covers and then never takes the state's request
            // (`Step::RaQuit`): an Xbox game that saves one comes in front first.
            if s.emu == Emu::Hakux && s.states().is_some() {
                crate::control::show_game();
            }
            match save_resume(&s, frame.as_ref(), Path::new(crate::freeze_guard::ARMSX2_LOG)) {
                Resumed::Written => {
                    write_preview(&s, Target::Auto, frame);
                    println!("standalone: resume state written after {:?}", started.elapsed());
                }
                Resumed::Kept | Resumed::Failed => {}
            }
        }
        // "Before load" ends with a Quit.
        clear_undo(&s);
        let ended = close(s.emu, pgid);
        println!("standalone: {:?} closed after {:?} ({ended:?})", s.emu, started.elapsed());
        let done = match ended {
            PlanEnd::Closed => &QUIT_CLOSED,
            PlanEnd::NotFound => &QUIT_NOT_FOUND,
            PlanEnd::StillAlive => return,
        };
        done.store(s.id, std::sync::atomic::Ordering::Relaxed);
    });
}

/// The launch whose Quit (`quit`) ran its whole plan and saw the emulator end: the resume state is written (or left out)
/// and the emulator has saved and closed.
static QUIT_CLOSED: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
/// The launch whose Quit found no process of the emulator's name to close (another build, a stand-in): nothing asked
/// the game to close yet.
static QUIT_NOT_FOUND: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// How the running game's Quit plan ended, once it has (`quit::Escalation::own_quit_done`).
pub fn quit_finished() -> Option<PlanEnd> {
    quit_finished_for(current().map(|s| s.id))
}

fn quit_finished_for(id: Option<u64>) -> Option<PlanEnd> {
    use std::sync::atomic::Ordering::Relaxed;
    let id = id?;
    if QUIT_CLOSED.load(Relaxed) == id {
        Some(PlanEnd::Closed)
    } else if QUIT_NOT_FOUND.load(Relaxed) == id {
        Some(PlanEnd::NotFound)
    } else {
        None
    }
}

/// Before the system sleeps or powers off (`sleep.rs`): writes the state that the next start resumes from,
/// the same slot Quit writes, and waits until it is complete (2–6 s). The emulator must be running (not
/// stopped with SIGSTOP). Blocks; call it from a worker thread. False when nothing was written.
pub fn save_resume_state() -> bool {
    let Some(s) = current() else { return false };
    // An Xbox state takes up to `XBOX_SAVE_WAIT`, too long before the system sleeps: the Continue of the last Quit stays,
    // and the game's own saves on its hard disk are as the game left them.
    if s.emu == Emu::Hakux {
        println!("standalone: no Xbox state before sleep; the last Quit's Continue stays");
        return false;
    }
    let Some(_turn) = turn(&s) else { return false };
    // A stuck game keeps the Continue it had: that one is the state the next start resumes from.
    save_resume(&s, None, Path::new(crate::freeze_guard::ARMSX2_LOG)) != Resumed::Failed
}

/// What [`save_resume`] did.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Resumed {
    Written,
    /// The game looked stuck: the Continue it had stays (`freeze_guard`).
    Kept,
    Failed,
}

/// The session whose Continue has been moved to Previous quit already (a sleep's save, then the Quit's): only the
/// Continue the session found becomes Previous quit, never one of its own.
static PREV_KEPT_FOR: Mutex<Option<u64>> = Mutex::new(None);

/// The state the next start resumes from (Quit, sleep, an options restart), with Continue's freeze guard
/// (`freeze_guard`): a game that looks stuck keeps the Continue it had and the shelf says so; else the new one is written
/// and the Continue it replaced becomes Previous quit (once per session). `log`: ARMSX2's emulog. Called with the
/// session's [`Turn`] held.
fn save_resume(s: &Session, frame: Option<&Image>, log: &Path) -> Resumed {
    // hakuX's states reach their names by a rename too (`hakux_save`), so the second name keeps the old one.
    let places = s.state_path(Target::Auto).zip(s.state_path(Target::Prev));
    // A Continue this start never got into the game (`UNLOADED_FOR`) is the player's last real moment: kept apart too.
    let unloaded = s.state_path(Target::Auto).filter(|_| not_resumed(s.id));
    action_done();
    // An Xbox Continue is never written in place (`hakux_save`): a second name keeps it, no copy of 250 MiB.
    let keep = if s.emu == Emu::Hakux { keep_linked } else { keep_dated };
    resume_guarded(s.emu, s.id, frame, log, places, unloaded, keep, || save_target(s, Target::Auto))
}

/// The session whose unloaded Continue has a dated copy already (`keep_dated`): one per session.
static DATED_FOR: Mutex<Option<u64>> = Mutex::new(None);
/// The session whose resume save was refused because that copy couldn't be written (a full card): the shelf says so.
static NO_ROOM_FOR: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// [`save_resume`] with the emulator's save given (`save`, true when the new Continue is on the card), the places
/// of Continue and Previous quit, and the Continue when this start never loaded it (`unloaded`).
fn resume_guarded(emu: Emu, id: u64, frame: Option<&Image>, log: &Path, places: Option<(PathBuf, PathBuf)>, unloaded: Option<PathBuf>, keep: fn(&Path) -> Option<PathBuf>, save: impl FnOnce() -> bool) -> Resumed {
    // A Continue the start didn't load, and a session too short to be worth more than it: the Continue stays exactly as it
    // is (no new Auto, no Previous quit rotation, no dated copy), so the next start offers the player's moment again.
    // Not once the player's own Save or Load went through (`MOVED_FOR`): then the game holds their own play.
    if let Some(played) = played(id).filter(|p| *p < SHORT_SESSION && !moved(id) && unloaded.as_ref().is_some_and(|a| a.is_file())) {
        println!("standalone: {played:?} after a Continue that didn't load: the Continue stays, nothing is saved over it");
        return Resumed::Kept;
    }
    // Only a Continue that exists can be kept.
    if places.as_ref().is_some_and(|(auto, _)| auto.is_file()) && stuck(emu, frame, log) {
        crate::freeze_guard::note_kept_standalone(true);
        return Resumed::Kept;
    }
    let mut kept_for = PREV_KEPT_FOR.lock().unwrap_or_else(|e| e.into_inner());
    // A Continue the start couldn't load goes to Previous quit even on a card without hard links (exFAT): as a copy.
    let copy = unloaded.is_some();
    let staged = places.filter(|_| *kept_for != Some(id)).and_then(|(auto, prev)| stage_prev(&auto, &prev, copy).map(|staged| (staged, prev)));
    // The Continue the start couldn't load: Previous quit has it after this save, but a later Quit moves the next one
    // there, so it is only replaced once a dated copy that nothing replaces is on the card (with Previous
    // quit alone, the next session's rotation lost it again). No copy: it stays the Continue, nothing new is written.
    if let Some(unloaded) = unloaded.filter(|a| a.is_file()) {
        let mut dated_for = DATED_FOR.lock().unwrap_or_else(|e| e.into_inner());
        if *dated_for != Some(id) {
            if keep(&unloaded).is_none() {
                println!("standalone: the Continue this start didn't load couldn't be copied; it stays, nothing is saved over it");
                NO_ROOM_FOR.store(id, std::sync::atomic::Ordering::Relaxed);
                for path in staged.iter().flat_map(|((state, picture), _)| [Some(state.clone()), picture.clone()]).flatten() {
                    let _ = std::fs::remove_file(path);
                }
                return Resumed::Failed;
            }
            *dated_for = Some(id);
        }
    }
    if !save() {
        // The Continue and Previous quit are as they were.
        for path in staged.iter().flat_map(|((state, picture), _)| [Some(state.clone()), picture.clone()]).flatten() {
            let _ = std::fs::remove_file(path);
        }
        return Resumed::Failed;
    }
    crate::freeze_guard::note_kept_standalone(false);
    // A refusal earlier in the session (a sleep's save on a full card) is over: this one is on the card.
    let _ = NO_ROOM_FOR.compare_exchange(id, 0, std::sync::atomic::Ordering::Relaxed, std::sync::atomic::Ordering::Relaxed);
    *kept_for = Some(id);
    if let Some(((state, picture), prev)) = staged {
        match std::fs::rename(&state, &prev) {
            Ok(()) => match picture {
                Some(p) => { let _ = std::fs::rename(p, crate::slots::preview_path(&prev)); }
                None => { let _ = std::fs::remove_file(crate::slots::preview_path(&prev)); }
            },
            Err(e) => println!("standalone: previous quit: {e}"),
        }
    }
    Resumed::Written
}

/// Whether the running game looks stuck by what its emulator reports (`freeze_guard`); only ARMSX2 reports enough.
/// `frame`: the picture the pause menu opened on (None before a sleep).
fn stuck(emu: Emu, frame: Option<&Image>, log: &Path) -> bool {
    if emu != Emu::Armsx2 {
        return false;
    }
    let Some(text) = crate::freeze_guard::read_tail(log) else { return false };
    let picture = crate::freeze_guard::Picture::of_image(frame);
    let stuck = crate::freeze_guard::armsx2_stuck(&text, picture);
    let intervals = crate::freeze_guard::intervals_since_load(&text);
    println!("standalone: freeze guard: {} ({} PerfLog intervals since the last load, newest {:?}, picture {picture:?})",
        if stuck { "stuck, the Continue stays" } else { "running" }, intervals.len(), intervals.last());
    stuck
}

/// A copy of `auto` and its picture, `<auto>.kept-<YYYYMMDD-HHMMSS>` (UTC), beside it: pocket-ui never replaces or
/// deletes it (`storage::auto_state_base` doesn't count it among the automatic states either). A copy, not a second
/// name: an emulator may write its Continue in place. None when it couldn't be written whole.
fn keep_dated(auto: &Path) -> Option<PathBuf> {
    keep_apart(auto, false)
}

/// [`keep_dated`] as a second name where the card has them: for a Continue that is only ever replaced by a rename (an
/// Xbox state, `hakux_save`), which leaves the second name the old file. A copy where it has none (exFAT).
fn keep_linked(auto: &Path) -> Option<PathBuf> {
    keep_apart(auto, true)
}

fn keep_apart(auto: &Path, link: bool) -> Option<PathBuf> {
    let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
    let (y, m, d) = crate::civil_date::civil((secs / 86_400) as i64);
    let t = secs % 86_400;
    let stamp = format!("{y:04}{m:02}{d:02}-{:02}{:02}{:02}", t / 3600, t / 60 % 60, t % 60);
    // A name nothing has: an existing one (the clock set back, two in a second) is never taken for this copy.
    let to = (1..100u32).map(|n| {
        let mut name = auto.as_os_str().to_owned();
        name.push(if n == 1 { format!(".kept-{stamp}") } else { format!(".kept-{stamp}-{n}") });
        PathBuf::from(name)
    }).find(|p| p.symlink_metadata().is_err() && crate::slots::preview_path(p).symlink_metadata().is_err())?;
    let linked = link && std::fs::hard_link(auto, &to).is_ok();
    if !linked {
        // Copied under a temporary name and renamed when whole: a cut copy never passes for a kept one.
        let mut part = to.as_os_str().to_owned();
        part.push(".part");
        let part = PathBuf::from(part);
        let whole = std::fs::metadata(auto).map(|m| m.len()).ok();
        let copied = std::fs::copy(auto, &part).ok().filter(|n| Some(*n) == whole).is_some() && std::fs::rename(&part, &to).is_ok();
        if !copied {
            // Only the copy this call began goes.
            let _ = std::fs::remove_file(&part);
            println!("standalone: couldn't keep {} apart", auto.display());
            return None;
        }
    }
    let _ = std::fs::copy(crate::slots::preview_path(auto), crate::slots::preview_path(&to));
    println!("standalone: the Continue this start didn't load is kept as {}", to.display());
    Some(to)
}

/// `from` put into `slot` for a load: a second name, or where the card has none (exFAT) a copy renamed into place when
/// whole, so a slot left over from a cut load is a whole copy that `recover_from` recognises (`same_contents`).
fn link_for_load(from: &Path, slot: &Path) -> bool {
    if std::fs::hard_link(from, slot).is_ok() {
        return true;
    }
    let mut part = slot.as_os_str().to_owned();
    part.push(".pocket-copy");
    let part = PathBuf::from(part);
    let ok = std::fs::copy(from, &part).is_ok() && std::fs::rename(&part, slot).is_ok();
    if !ok {
        let _ = std::fs::remove_file(&part);
    }
    ok
}

/// Before the save: a second name for the Continue (`auto`) beside Previous quit (`prev`), and a copy of its picture, so
/// the save can replace both. ARMSX2, Dolphin and Azahar put a new state in place by renaming, which leaves the second
/// name the old one; where the card has no second names (exFAT) a copy when `copy` (a Continue that never loaded). None
/// when there is no Continue or it couldn't be kept.
fn stage_prev(auto: &Path, prev: &Path, copy: bool) -> Option<(PathBuf, Option<PathBuf>)> {
    if !auto.is_file() {
        return None;
    }
    let mut staged = prev.as_os_str().to_owned();
    staged.push(".new");
    let staged = PathBuf::from(staged);
    if let Err(e) = crate::slots::second_name(auto, &staged) {
        if !(copy && std::fs::copy(auto, &staged).is_ok()) {
            // Only what this call began goes (`second_name` removed an older leftover of the same name first).
            if copy {
                let _ = std::fs::remove_file(&staged);
            }
            println!("standalone: previous quit: couldn't keep {}: {e}", auto.display());
            return None;
        }
    }
    let picture = crate::slots::preview_path(&staged);
    let picture = std::fs::copy(crate::slots::preview_path(auto), &picture).is_ok().then_some(picture);
    Some((staged, picture))
}

/// ARMSX2's slot number of a state (`StateSet::armsx2`).
fn armsx2_slot(target: Target) -> u8 {
    match target {
        Target::Auto => crate::states::ARMSX2_AUTO,
        Target::Undo => crate::states::ARMSX2_UNDO,
        Target::Prev => crate::states::ARMSX2_PREV,
        Target::Slot(n) => n,
    }
}

/// RetroArch's slot number of a state (`StateSet::hakux`).
fn hakux_slot(target: Target) -> i32 {
    match target {
        Target::Auto => crate::hakux::AUTO_SLOT,
        Target::Undo => crate::hakux::UNDO_SLOT,
        Target::Prev => crate::hakux::PREV_SLOT,
        Target::Slot(n) => i32::from(n),
    }
}

/// A Quit of the running game writes a state first (its emulator has save states here). False for an Xbox game without
/// them: its Quit only closes RetroArch, and the game's own saves are on its disk already.
pub fn quit_writes_state() -> bool {
    current().is_some_and(|s| s.states().is_some())
}

/// What the pause menu says in place of Save and Load for the running game, if its emulator has none yet.
pub fn no_states_line() -> Option<&'static str> {
    current().filter(|s| s.emu == Emu::Hakux && s.states().is_none()).map(|_| crate::hakux::NO_STATES)
}

/// Writes `target` and waits until the file is complete. False if the emulator didn't write it. Called with the
/// session's [`Turn`] held.
fn save_target(s: &Session, target: Target) -> bool {
    let Some(dest) = s.state_path(target) else { return false };
    // What the file is before we ask: only another version of it afterwards confirms the save.
    let before = crate::fsutil::stamp(&dest);
    let ok = match (s.emu, target) {
        (Emu::Armsx2, _) => pine::call(pine::SAVE_STATE, &[armsx2_slot(target)]).is_some() && wait_written(s.emu, &dest, before),
        (Emu::Dolphin, Target::Slot(n)) => {
            dolphin::in_slot(n, dolphin::Action::Save, hotkey_is_guide(&s.system, &s.rom)) && wait_written(s.emu, &dest, before)
        }
        (Emu::Dolphin, _) => {
            let Some(transit) = s.base.as_deref().map(|b| StateSet::dolphin_transit(&s.system, b)) else { return false };
            dolphin::through_transit_save(&transit, &dest, hotkey_is_guide(&s.system, &s.rom))
        }
        (Emu::Azahar, Target::Slot(_)) => s.state_path(Target::Slot(1)).is_some_and(|quick| azahar::save(&quick, None)),
        (Emu::Azahar, _) => match s.state_path(Target::Slot(1)) {
            Some(quick) => azahar::save(&quick, Some(&dest)),
            None => false,
        },
        (Emu::Hakux, _) => hakux_save(s, &dest),
        (Emu::OptionsOnly(_), _) => false,
    };
    println!("standalone: save {target:?}: {}", if ok { "written" } else { "failed" });
    ok
}

/// Asks the emulator to load `target`; for the states that are files of ours (and all of ARMSX2's and hakuX's) it
/// also watches whether the emulator read the file (`Loaded::Watched`).
fn load_target(s: &Session, target: Target) -> Loaded {
    let Some(path) = s.states().and_then(|st| st.path(target).map(Path::to_path_buf)) else {
        return Loaded::NotSent;
    };
    let loaded = match (s.emu, target) {
        (Emu::Armsx2, _) => watched(&path, || pine::call(pine::LOAD_STATE, &[armsx2_slot(target)]).is_some()),
        (Emu::Dolphin, Target::Slot(n)) => sent(dolphin::in_slot(n, dolphin::Action::Load, hotkey_is_guide(&s.system, &s.rom))),
        (Emu::Dolphin, _) => match s.base.as_deref().map(|b| StateSet::dolphin_transit(&s.system, b)) {
            Some(transit) => dolphin::through_transit_load(&transit, &path, hotkey_is_guide(&s.system, &s.rom)),
            None => Loaded::NotSent,
        },
        (Emu::Azahar, Target::Slot(_)) => match s.state_path(Target::Slot(1)) {
            Some(quick) => azahar::load(&quick, None),
            None => Loaded::NotSent,
        },
        (Emu::Azahar, _) => match s.state_path(Target::Slot(1)) {
            Some(quick) => azahar::load(&quick, Some(path.as_path())),
            None => Loaded::NotSent,
        },
        (Emu::Hakux, _) => hakux_load(s.id, hakux_slot(target)),
        (Emu::OptionsOnly(_), _) => Loaded::NotSent,
    };
    println!("standalone: load {target:?}: {loaded:?}");
    loaded
}

fn sent(ok: bool) -> Loaded {
    if ok { Loaded::Sent } else { Loaded::NotSent }
}

/// How long a state file must stay open to count as read whole, and how long a load may take to start: Dolphin reads
/// a header first, Azahar several (listing the slots; microseconds each), then the whole file, which keeps it open for
/// the read and the decompression.
const LOAD_HELD: Duration = Duration::from_millis(25);
const LOAD_WAIT: Duration = Duration::from_secs(10);

/// `send` asks the emulator to load `path`. The watch runs on a thread of its own from before the request: a read
/// during the request (Dolphin's chord takes about 330 ms) is timed as it happens, not when the events are read later.
fn watched(path: &Path, send: impl FnOnce() -> bool) -> Loaded {
    let Some(watch) = azahar::opened::Watch::new(path) else {
        return sent(send());
    };
    let started = Instant::now();
    let watching = std::thread::spawn(move || watch.outcome(LOAD_HELD, LOAD_WAIT));
    if !send() {
        // The thread ends by itself after LOAD_WAIT.
        return Loaded::NotSent;
    }
    let opened = watching.join().unwrap_or(Opened::Never);
    println!("standalone: watched the state for {:?}: {opened:?}", started.elapsed());
    Loaded::Watched(opened)
}

/// Drops "Before load" (a Quit ends it, and so does the start of a game).
fn clear_undo(s: &Session) {
    if let Some(undo) = s.state_path(Target::Undo) {
        let _ = std::fs::remove_file(crate::slots::preview_path(&undo));
        let _ = std::fs::remove_file(undo);
    }
}

/// Moves the states an older version wrote where they are now (see `migrate_armsx2_in`, `migrate_dolphin_in`).
fn migrate(s: &Session, data_dir: &Path) {
    let (Some(base), dir) = (s.base.as_deref(), crate::slots::states_dir().join(&s.system)) else { return };
    if s.emu == Emu::Dolphin {
        migrate_dolphin_in(&dir, base, &data_dir.join("states-v2").join(&s.system).join(base));
    }
}

/// ARMSX2 wrote the state of a Quit to slot 0, where a player's own slot 0 lives (Android's). The one pocket-ui wrote
/// has a preview picture beside it (`<state>.png`, which ARMSX2 doesn't write); it moves to the auto state (slot 99)
/// unless that exists already. A slot 0 without a preview is the player's and stays.
fn migrate_armsx2_in(dir: &Path, base: &str) {
    let old = dir.join(format!("{base}.{:02}.p2s", crate::states::ARMSX2_OLD_AUTO));
    let new = dir.join(format!("{base}.{:02}.p2s", crate::states::ARMSX2_AUTO));
    let (old_png, new_png) = (crate::slots::preview_path(&old), crate::slots::preview_path(&new));
    if old.exists() && old_png.exists() && !new.exists() && std::fs::rename(&old, &new).is_ok() {
        let _ = std::fs::rename(old_png, new_png);
    }
}

/// Dolphin's old layout: Save wrote `<game>.s00`, Quit `<game>.s01`. Now `.s01` to `.s08` are the manual slots and
/// the auto state is a file of ours. Once per game (`marker`): an `.s01` with a preview beside it (pocket-ui wrote the
/// state of a Quit with one; Dolphin writes none) becomes the auto state, and the old Save in `.s00` becomes slot 1
/// where that is free. An `.s01` without a preview is a player's own and stays; nothing is overwritten.
fn migrate_dolphin_in(dir: &Path, base: &str, marker: &Path) {
    if marker.exists() {
        return;
    }
    let file = |suffix: &str| dir.join(format!("{base}{suffix}"));
    let (s00, s01, auto) = (file(".s00"), file(".s01"), file(".pocket-auto"));
    let png = crate::slots::preview_path;
    if s01.exists() && png(&s01).exists() && !auto.exists() && std::fs::rename(&s01, &auto).is_ok() {
        let _ = std::fs::rename(png(&s01), png(&auto));
    }
    if s00.exists() && !s01.exists() && std::fs::rename(&s00, &s01).is_ok() && png(&s00).exists() {
        let _ = std::fs::rename(png(&s00), png(&s01));
    }
    let _ = crate::fsutil::write_atomic(marker, b"1\n");
}

/// How long a Dolphin start may take to read the Continue it was started on, at most (the resume's own limit).
const BOOT_WAIT: Duration = Duration::from_secs(120);
/// After the window has been up for `dolphin::SETTLE`, a read under way still gets this long.
const BOOT_GRACE: Duration = Duration::from_secs(1);

/// Whether Dolphin read the Continue it was started on (`-s`, `dolphin_launch`, `booting_on`), watched on a thread of its
/// own from before the process starts: Dolphin reads it right as the game boots, before the window title is checked. Held: the
/// Continue is in the game at once (`resumed_after_all`), and a Quit from then on saves as after any loaded Continue.
/// Not held by the time the load chord would go out (`finish`): the chord loads it, as before.
struct BootWatch {
    end: std::sync::Arc<Mutex<Instant>>,
    thread: Option<std::thread::JoinHandle<Opened>>,
}

impl BootWatch {
    /// Watches `path`, the Continue of launch `id`; None when it can't be watched (then the chord alone, as before).
    fn on(path: &Path, id: u64) -> Option<BootWatch> {
        let watch = azahar::opened::Watch::new(path)?;
        let end = std::sync::Arc::new(Mutex::new(Instant::now() + BOOT_WAIT));
        let until = end.clone();
        let thread = std::thread::spawn(move || {
            let opened = watch.outcome_until(LOAD_HELD, || *until.lock().unwrap_or_else(|e| e.into_inner()));
            // Only this launch's flags (an ended game's are gone already).
            if opened == Opened::Held {
                resumed_after_all(id);
                println!("standalone: Dolphin started on the Continue");
            }
            opened
        });
        Some(BootWatch { end, thread: Some(thread) })
    }

    /// What Dolphin did with the file by now (a read under way gets [`BOOT_GRACE`]).
    fn finish(mut self) -> Opened {
        *self.end.lock().unwrap_or_else(|e| e.into_inner()) = Instant::now() + BOOT_GRACE;
        self.thread.take().and_then(|t| t.join().ok()).unwrap_or(Opened::Never)
    }
}

impl Drop for BootWatch {
    /// The game ended or never got its window: the thread stops within a second.
    fn drop(&mut self) {
        if self.thread.is_some() {
            *self.end.lock().unwrap_or_else(|e| e.into_inner()) = Instant::now();
        }
    }
}

/// Waits for the game to run, learns the state names, and loads the state written on the last Quit.
fn resume(mut s: Session, skip_load: bool) {
    let asked = Instant::now();
    let deadline = asked + Duration::from_secs(120);
    let wait_for = |ready: &dyn Fn() -> bool| {
        while !ready() {
            if Instant::now() > deadline || !still(s.id) {
                return false;
            }
            std::thread::sleep(Duration::from_millis(250));
        }
        true
    };
    match s.emu {
        Emu::Armsx2 => {
            // PINE answers once the emulator is up; the VM reports Running when the game boots.
            if !wait_for(&|| pine::status() == Some(pine::RUNNING)) {
                return gave_up(&s);
            }
            let (Some(serial), Some(crc)) = (pine::string(pine::ID), pine::string(pine::UUID)) else {
                return;
            };
            s.base = Some(format!("{serial} ({})", crc.to_uppercase()));
            migrate_armsx2_in(&crate::slots::states_dir().join("ps2"), s.base.as_deref().unwrap_or_default());
            // Before the names are published: a Quit that finds them must already find its Continue protected.
            expect_resume(&s, skip_load);
            if let Ok(mut cur) = SESSION.lock() {
                match cur.as_mut() {
                    Some(c) if c.id == s.id => c.base = s.base.clone(),
                    _ => return,
                }
            }
            clear_undo(&s);
        }
        Emu::Dolphin => {
            // The hotkeys are read by Dolphin's main loop once the pad is up, about when its window appears.
            if !wait_for(&dolphin::window_open) {
                return gave_up(&s);
            }
            std::thread::sleep(dolphin::SETTLE);
            // Started on the Continue (`booting_on`): confirmed already when Dolphin read it; else the load chord below.
            if take_boot(s.id).is_some_and(|b| b.finish() == Opened::Held) {
                println!("standalone: resume done {:?} after the start (Dolphin started on it)", asked.elapsed());
            }
        }
        Emu::Azahar => {
            // The window title names the game once it has booted.
            if !wait_for(&azahar::game_running) {
                return gave_up(&s);
            }
            std::thread::sleep(azahar::SETTLE);
        }
        Emu::Hakux => {
            // RetroArch answers GET_STATUS once the core runs the game; the core needs a moment to boot the console.
            if !wait_for(&|| crate::hakux::status().is_some_and(|st| crate::hakux::playing(&st))) {
                return gave_up(&s);
            }
            std::thread::sleep(Duration::from_secs(2));
        }
        Emu::OptionsOnly(_) => return,
    }
    let Some(first) = turn(&s) else { return };
    // The emulator runs, so runemu.sh has set ROCKNIX's governor already: ours goes on top of it.
    set_performance(chosen_performance(&s.system, &s.rom));
    if !not_resumed(s.id) {
        return;
    }
    // The player loaded or saved from the pause menu meanwhile: their move stands, no Continue is loaded over it.
    if touched(s.id) {
        println!("standalone: the Continue isn't loaded: the player saved or loaded meanwhile");
        return;
    }
    let loaded = load_target(&s, Target::Auto);
    // Told while the turn is still held: a Quit waiting for it already knows what the load came to.
    let seq = ACTIONS_DONE.load(std::sync::atomic::Ordering::Relaxed);
    if !retry_wanted(loaded, s.id, seq) {
        return resume_result(&s, loaded, asked);
    }
    drop(first);
    // Never opened: the emulator wasn't ready for it yet, or the keys didn't reach it. Loading the same moment again does
    // no harm; a file only peeked at was turned down, and asking again would only be turned down again. Between the two
    // the turn is free, so a Quit meanwhile isn't held up; a Save, Load or sleep meanwhile is the player's (or the
    // system's) move, and the retry is left out.
    std::thread::sleep(RESUME_RETRY_AFTER);
    let Some(_again) = turn(&s) else { return };
    if !retry_wanted(loaded, s.id, seq) {
        println!("standalone: the Continue isn't asked for again: something else happened in the game meanwhile");
        return resume_result(&s, loaded, asked);
    }
    println!("standalone: the emulator didn't open the Continue; asking once more");
    resume_result(&s, load_target(&s, Target::Auto), asked);
}

/// Bumped by every Save, Load and resume save of the running game (`save`, `load`, `save_resume`): the resume's retry
/// only goes ahead when none came between.
static ACTIONS_DONE: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

fn action_done() {
    ACTIONS_DONE.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
}

/// Whether the resume load is asked for once more: the emulator never opened the file, the Continue still isn't in the
/// game, and nothing was saved or loaded since (`seq` was [`ACTIONS_DONE`] after the first try).
fn retry_wanted(loaded: Loaded, id: u64, seq: u64) -> bool {
    // A Save or Load the player has asked for (`TOUCHED_FOR`) may still wait for its turn: the retry never goes before it.
    loaded == Loaded::Watched(Opened::Never) && not_resumed(id) && !touched(id) && ACTIONS_DONE.load(std::sync::atomic::Ordering::Relaxed) == seq
}

/// What the resume load came to, told with the turn held.
fn resume_result(s: &Session, loaded: Loaded, asked: Instant) {
    if loaded.confirmed() {
        resumed_after_all(s.id);
        println!("standalone: resume done {:?} after the start", asked.elapsed());
    } else if not_resumed(s.id) {
        RESUME_FAILED.store(s.id, std::sync::atomic::Ordering::Relaxed);
        println!("standalone: resume NOT confirmed ({loaded:?}) {:?} after the start; the Continue is kept", asked.elapsed());
    }
}

/// `resume` waited in vain for the game to run: a Continue it had to load stays out of the game, and the menu says so.
fn gave_up(s: &Session) {
    if still(s.id) && not_resumed(s.id) {
        RESUME_FAILED.store(s.id, std::sync::atomic::Ordering::Relaxed);
        println!("standalone: the game never got ready for its Continue; the Continue is kept");
    }
}

/// How long after a resume load the emulator never opened it is asked once more.
const RESUME_RETRY_AFTER: Duration = Duration::from_secs(4);

/// Runs the rest of `quit_plan` on the emulator's process.
fn close(emu: Emu, pgid: Option<i32>) -> PlanEnd {
    run_plan(quit_plan(emu), emu.process(), pgid)
}

/// How a quit plan ended (`run_plan`).
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum PlanEnd {
    /// The emulator's process was there and has ended.
    Closed,
    /// No process of the emulator's name in the game's group: the plan did nothing.
    NotFound,
    /// Still running after every step.
    StillAlive,
}

/// Runs `plan` on the process named `process` (in the game's group `pgid`) until it has ended.
fn run_plan(plan: &[Step], process: &str, pgid: Option<i32>) -> PlanEnd {
    let Some(pid) = find_pid(pgid, process) else { return PlanEnd::NotFound };
    let alive = || Path::new(&format!("/proc/{pid}")).exists();
    let wait = |within: Duration, done: &dyn Fn() -> bool| {
        let end = Instant::now() + within;
        while Instant::now() < end && !done() {
            std::thread::sleep(Duration::from_millis(100));
        }
    };
    for step in plan {
        // Whatever else of the emulator's name is left (a second process of RPCS3) goes even if the first one is gone.
        if !alive() && *step != Step::KillSame {
            continue;
        }
        match *step {
            Step::SaveResume => {}
            Step::KillSame => kill_same(process, pgid),
            // Every process of the name that has a window (RPCS3's error dialog is a second one).
            Step::CloseWindow => {
                for p in pids_of(pgid, process) {
                    azahar::close_window(p);
                }
            }
            Step::ShowGame => {
                crate::control::show_game();
            }
            // SAFETY: kill(2) on the emulator's own process.
            Step::Signal(sig) => unsafe {
                libc::kill(pid, sig);
            },
            Step::VmDown(within) => wait(within, &|| !matches!(pine::status(), Some(s) if s != pine::SHUTDOWN)),
            Step::Exit(within) => wait(within, &|| !alive()),
            Step::RaQuit => {
                // The menu still covers the game's window, and RetroArch/hakuX hangs in presenting to a covered surface:
                // QUIT and SIGTERM then wait until SIGKILL (18 s, measured on the Mini V2). In front, it ends in ~0.3 s.
                crate::control::show_game();
                crate::hakux::send("QUIT");
            }
            // SAFETY: kill(2) on the process group pocket-ui started for this game.
            Step::KillGroup => unsafe {
                if let Some(g) = pgid.filter(|g| *g > 1) {
                    libc::kill(-g, libc::SIGKILL);
                }
            },
        }
    }
    if alive() { PlanEnd::StillAlive } else { PlanEnd::Closed }
}

/// SIGKILL to every matching process in `pgid` (any group when None); pocket-core matches exactly.
fn kill_same(name: &str, pgid: Option<i32>) {
    while let Some(pid) = find_pid(pgid, name) {
        // SAFETY: kill(2) on a process of the emulator's own name in the game's group.
        unsafe {
            libc::kill(pid, libc::SIGKILL);
        }
        std::thread::sleep(Duration::from_millis(100));
        if Path::new(&format!("/proc/{pid}")).exists() {
            break;
        }
    }
}

/// The first matching process in `pgid` (any group when None); pocket-core matches exactly.
pub(crate) fn find_pid(pgid: Option<i32>, name: &str) -> Option<i32> {
    pids_of(pgid, name).first().copied()
}

/// Every process of `pgid` whose name starts with `name`; pocket-core's full comm must match exactly.
fn pids_of(pgid: Option<i32>, name: &str) -> Vec<i32> {
    let Ok(dir) = std::fs::read_dir("/proc") else { return Vec::new() };
    dir.flatten().filter_map(|e| {
        let pid: i32 = e.file_name().to_str()?.parse().ok()?;
        let stat = std::fs::read_to_string(e.path().join("stat")).ok()?;
        let (comm, rest) = (stat.get(stat.find('(')? + 1..stat.rfind(')')?)?, stat.get(stat.rfind(')')? + 2..)?);
        let group: i32 = rest.split(' ').nth(2)?.parse().ok()?;
        // pocket-core's full name fits comm: helpers such as pocket-core-log must not count as a game.
        (process_name_matches(comm, name) && pgid.is_none_or(|g| g == group)).then_some(pid)
    }).collect()
}

fn process_name_matches(comm: &str, name: &str) -> bool {
    if name == "pocket-core" { comm == name } else { comm.starts_with(name) }
}

/// True once `emu` has written a new version of `path` (not the one `before` stamped) and finished it: the same in two
/// looks, and no longer open in the emulator (`fsutil::wait_new_version`). At most `SAVE_WAIT`.
fn wait_written(emu: Emu, path: &Path, before: Option<crate::fsutil::Stamp>) -> bool {
    crate::fsutil::wait_new_version(path, before, SAVE_WAIT, Duration::from_millis(300), find_pid(None, emu.process()))
}

/// An Xbox state (`dest`) through the transit slot: RetroArch writes `.state96`, and only a state the core said it saved and
/// whose file checks out (`hakux::check_state_file`) is renamed over `dest`. A cut write, a refusal or a timeout leaves
/// `dest` as it was; the transit file then goes aside as `.state96.failed-<time>` (kept, never deleted). Called with the
/// session's [`Turn`] held.
fn hakux_save(s: &Session, dest: &Path) -> bool {
    let (Some(base), Some(dir)) = (s.base.as_deref(), dest.parent()) else { return false };
    if let Some(short) = xbox_room_short(dir, dest) {
        println!("standalone: xbox state: not saved, the card needs {} MB more", short / 1_000_000);
        return false;
    }
    if xbox_silent(s.id) {
        return false;
    }
    let slots = crate::hakux::TRANSIT_SLOTS;
    let slot = slots[NEXT_TRANSIT.fetch_add(1, std::sync::atomic::Ordering::Relaxed) % slots.len()];
    let send = || crate::hakux::send(&crate::hakux::save_command(slot));
    let end = hakux_save_in(base, dest, slot, crate::hakux::CoreLog::mark(), send, XBOX_SAVE_WAIT, find_pid(None, Emu::Hakux.process()));
    if end == XboxEnd::Silent {
        XBOX_SILENT_FOR.store(s.id, std::sync::atomic::Ordering::Relaxed);
    }
    end == XboxEnd::Done
}

/// How an Xbox save or load ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum XboxEnd {
    Done,
    /// Refused, or the file didn't check out: nothing of it stays in use.
    Failed,
    /// No word from the core in time: it may still answer later.
    Silent,
}

/// The launch whose core gave no word in time on a save or a load. RetroArch may still carry that request out later, and
/// its late answer would pass for the next one's: the rest of that session asks for no Xbox state (Quit keeps the
/// Continue it had; the game's own saves are on its disk).
static XBOX_SILENT_FOR: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

fn xbox_silent(id: u64) -> bool {
    let silent = XBOX_SILENT_FOR.load(std::sync::atomic::Ordering::Relaxed) == id;
    if silent {
        println!("standalone: xbox: the core didn't answer an earlier request; no more states this session");
    }
    silent
}

/// Which of `hakux::TRANSIT_SLOTS` the next Xbox save goes through.
static NEXT_TRANSIT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// [`hakux_save`] through the transit slot `slot`, with the core's log, the request, the time it gets and RetroArch's
/// process given.
fn hakux_save_in(base: &str, dest: &Path, slot: i32, mut log: crate::hakux::CoreLog, send: impl FnOnce() -> bool, within: Duration, writer: Option<i32>) -> XboxEnd {
    let Some(dir) = dest.parent() else { return XboxEnd::Failed };
    // What an earlier save left in either transit slot goes aside first; one that can't would be written over.
    let leftovers_aside = crate::hakux::TRANSIT_SLOTS.iter().all(|t| set_aside_failed(&crate::hakux::state_file(dir, base, *t)));
    if !leftovers_aside {
        println!("standalone: xbox state: not saved, an earlier unfinished one couldn't be set aside");
        return XboxEnd::Failed;
    }
    if !log.readable() {
        println!("standalone: xbox state: not saved, pocket-ui's log (the core's answer) can't be read");
        return XboxEnd::Failed;
    }
    let transit = crate::hakux::state_file(dir, base, slot);
    let started = Instant::now();
    if !send() {
        return XboxEnd::Failed;
    }
    let said = hakux_saved(&mut log, &transit, started, within, writer);
    let size = (said == XboxEnd::Done).then(|| crate::hakux::check_state_file(&transit).map_err(|why| println!("standalone: xbox state: {why}")).ok()).flatten();
    let Some(size) = size else {
        set_aside_failed(&transit);
        println!("standalone: xbox state: failed after {:?}; {} is as it was", started.elapsed(), dest.display());
        return if said == XboxEnd::Silent { XboxEnd::Silent } else { XboxEnd::Failed };
    };
    // On ext4 with its ordering on, a rename over a file orders the new file's data before the rename: no wait for
    // 250 MiB to reach the card. A first state of its name replaces nothing, and elsewhere (a FAT card) nothing orders it:
    // the data first, and a card that can't write it keeps the old state.
    if !dest.exists() || !crate::fsutil::rename_orders_data(dir) {
        if let Err(e) = std::fs::File::open(&transit).and_then(|f| f.sync_all()) {
            println!("standalone: xbox state: sync: {e}; {} is as it was", dest.display());
            set_aside_failed(&transit);
            return XboxEnd::Failed;
        }
    }
    if let Err(e) = std::fs::rename(&transit, dest) {
        println!("standalone: xbox state: {e}");
        set_aside_failed(&transit);
        return XboxEnd::Failed;
    }
    crate::fsutil::sync_dir(dir);
    println!("standalone: xbox state {} ({} MB) after {:?}", dest.display(), size / 1_000_000, started.elapsed());
    XboxEnd::Done
}

/// Waits until the core said the save is done and RetroArch has written the file whole: at most `within` from
/// `started`. `Silent` when the core gave no word in time, or RetroArch didn't finish the file.
fn hakux_saved(log: &mut crate::hakux::CoreLog, transit: &Path, started: Instant, within: Duration, writer: Option<i32>) -> XboxEnd {
    let left = || within.saturating_sub(started.elapsed());
    loop {
        match log.look(crate::hakux::Act::Save) {
            Some(crate::hakux::Said::Done) => break,
            Some(crate::hakux::Said::Failed(why)) => {
                println!("standalone: xbox state: the core said: {why}");
                return XboxEnd::Failed;
            }
            None if left().is_zero() => {
                println!("standalone: xbox state: no word from the core in {within:?}");
                return XboxEnd::Silent;
            }
            None => std::thread::sleep(Duration::from_millis(250)),
        }
    }
    if crate::fsutil::wait_new_version(transit, None, left(), Duration::from_millis(300), writer) { XboxEnd::Done } else { XboxEnd::Silent }
}

/// A transit file left by a save that didn't finish: renamed `<transit>.failed-<UTC time>` (`-2`, `-3`… when that name is
/// taken), never deleted (it may be the only copy of a moment, and pocket-ui deletes no state it didn't prove its own).
/// True when nothing is left at `transit`.
fn set_aside_failed(transit: &Path) -> bool {
    if transit.symlink_metadata().is_err() {
        return true;
    }
    let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
    let (y, m, d) = crate::civil_date::civil((secs / 86_400) as i64);
    let t = secs % 86_400;
    let stamp = format!("{y:04}{m:02}{d:02}-{:02}{:02}{:02}", t / 3600, t / 60 % 60, t % 60);
    for n in 1..100u32 {
        let mut to = transit.as_os_str().to_owned();
        to.push(if n == 1 { format!(".failed-{stamp}") } else { format!(".failed-{stamp}-{n}") });
        match crate::fsutil::rename_no_replace(transit, Path::new(&to)) {
            Ok(()) => {
                println!("standalone: xbox state: an unfinished save kept as {}", Path::new(&to).display());
                return true;
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => {
                println!("standalone: xbox state: couldn't set {} aside: {e}", transit.display());
                return false;
            }
        }
    }
    false
}

/// A Quit cut off between its new Continue and Previous quit (power) leaves the Continue it replaced only as Previous
/// quit's staged name (`stage_prev`): it becomes Previous quit at the next start, before a new Quit stages over it.
fn recover_staged_prev(s: &Session) {
    if let Some((prev, auto)) = s.state_path(Target::Prev).zip(s.state_path(Target::Auto)) {
        recover_staged_prev_at(&prev, &auto);
    }
}

fn recover_staged_prev_at(prev: &Path, auto: &Path) {
    use std::os::unix::fs::MetadataExt;
    let mut staged = prev.as_os_str().to_owned();
    staged.push(".new");
    let staged = PathBuf::from(staged);
    let Ok(m) = std::fs::metadata(&staged) else { return };
    let picture = crate::slots::preview_path(&staged);
    // Still the Continue (a second name of it, or a whole copy where the card has no second names): the Quit was cut
    // before its new state, Previous quit is right as it is.
    let same_file = std::fs::metadata(auto).is_ok_and(|a| a.dev() == m.dev() && a.ino() == m.ino());
    if same_file || azahar::same_contents(&staged, auto) {
        let _ = std::fs::remove_file(&staged);
        let _ = std::fs::remove_file(&picture);
        println!("standalone: previous quit: the staged name of the Continue dropped");
        return;
    }
    // A copy cut short (a card without second names) is no state to keep as Previous quit: left as it is, never promoted.
    if let Err(why) = crate::hakux::check_state_file(&staged) {
        println!("standalone: previous quit: {} is not whole ({why}); left as it is", staged.display());
        return;
    }
    match std::fs::rename(&staged, prev) {
        Ok(()) => {
            if picture.is_file() {
                let _ = std::fs::rename(&picture, crate::slots::preview_path(prev));
            } else {
                let _ = std::fs::remove_file(crate::slots::preview_path(prev));
            }
            println!("standalone: previous quit recovered from {}", staged.display());
        }
        Err(e) => println!("standalone: previous quit: {e}"),
    }
}

/// Room for an Xbox state: twice the last one of this name (the new one beside the old until the rename) plus 1 GB for
/// everything else; 600 MB for a first one. None when there is room, else how much is missing.
fn xbox_room_short(dir: &Path, dest: &Path) -> Option<u64> {
    let last = std::fs::metadata(dest).map_or(600_000_000, |m| m.len());
    let need = last.saturating_mul(2).saturating_add(1_000_000_000);
    let (free, _) = crate::storage_space::free_space(dir)?;
    need.checked_sub(free).filter(|short| *short > 0)
}

/// An Xbox load: only the core's own word confirms it. RetroArch reads the file whole even when the core then refuses
/// it (another disc, network on), and a state that fails past its checks starts the game again from its disc; a small
/// state read from memory may also close too fast for the file watch. The core says how it went within
/// `XBOX_LOAD_WAIT`; no word in time ends the session's Xbox states (`XBOX_SILENT_FOR`).
fn hakux_load(id: u64, slot: i32) -> Loaded {
    if xbox_silent(id) {
        return Loaded::NotSent;
    }
    let mut log = crate::hakux::CoreLog::mark();
    if !log.readable() {
        println!("standalone: xbox load: pocket-ui's log (the core's answer) can't be read; not asked");
        return Loaded::NotSent;
    }
    let started = Instant::now();
    if !crate::hakux::send(&crate::hakux::load_command(slot)) {
        return Loaded::NotSent;
    }
    loop {
        match log.look(crate::hakux::Act::Load) {
            Some(crate::hakux::Said::Done) => {
                println!("standalone: xbox load: the core loaded it after {:?}", started.elapsed());
                return Loaded::Watched(Opened::Held);
            }
            Some(crate::hakux::Said::Failed(why)) => {
                println!("standalone: xbox load: the core said: {why}");
                return Loaded::Watched(Opened::Brief);
            }
            None if started.elapsed() >= XBOX_LOAD_WAIT => {
                println!("standalone: xbox load: no word from the core in {XBOX_LOAD_WAIT:?}");
                XBOX_SILENT_FOR.store(id, std::sync::atomic::Ordering::Relaxed);
                return Loaded::Watched(Opened::Brief);
            }
            None => std::thread::sleep(Duration::from_millis(250)),
        }
    }
}

/// `<state>.png` at half the screen size, like RetroArch's and pocket-core's previews.
fn write_preview(s: &Session, target: Target, frame: Option<Image>) {
    let (Some(frame), Some(state)) = (frame, s.state_path(target)) else { return };
    let small = frame.resized(frame.w as i32 / 2, frame.h as i32 / 2);
    let mut path = state.into_os_string();
    path.push(".png");
    let rgb: Vec<u8> = small.px.iter().flat_map(|p| [(p >> 16) as u8, (p >> 8) as u8, *p as u8]).collect();
    let mut png_bytes = Vec::new();
    let mut enc = png::Encoder::new(&mut png_bytes, small.w, small.h);
    enc.set_color(png::ColorType::Rgb);
    enc.set_depth(png::BitDepth::Eight);
    // A new temporary file, never one (or a link) found there.
    if enc.write_header().and_then(|mut w| w.write_image_data(&rgb)).is_ok() {
        let _ = crate::fsutil::replace_file(Path::new(&path), &png_bytes);
    }
}

/// The link to the controller bridge of a launch (`pad_bridge`), whose emulator reads no pad but the bridge's.
#[cfg(target_os = "linux")]
static BRIDGE: Mutex<Option<(u64, std::sync::Arc<crate::pad::chords::Link>)>> = Mutex::new(None);

/// The game about to start gets the controller bridge at the other end of `link`.
#[cfg(target_os = "linux")]
pub fn bridged_by(link: crate::pad::chords::Link) {
    let id = current().map(|s| s.id);
    *BRIDGE.lock().unwrap_or_else(|e| e.into_inner()) = id.map(|id| (id, std::sync::Arc::new(link)));
}

/// The button an InputPlumber capability arrives as. Its West and North cross over, as on the pad itself
/// (`emu_settings::profile_button`). None for one no chord of ours has, and for a keyboard's key.
#[cfg(target_os = "linux")]
fn pad_button(name: &str) -> Option<crate::pad::Button> {
    use crate::pad::Button;
    Some(match name {
        "Gamepad:Button:South" => Button::South,
        "Gamepad:Button:East" => Button::East,
        "Gamepad:Button:West" => Button::North,
        "Gamepad:Button:North" => Button::West,
        "Gamepad:Button:LeftStick" => Button::L3,
        "Gamepad:Button:RightStick" => Button::R3,
        "Gamepad:Button:Select" => Button::Select,
        "Gamepad:Button:Guide" => Button::Mode,
        "Gamepad:Button:DPadUp" => Button::Up,
        "Gamepad:Button:DPadDown" => Button::Down,
        _ => return None,
    })
}

/// `chord` for a game behind the controller bridge, on the seat its emulator reads. None: no bridge has this game.
#[cfg(target_os = "linux")]
fn chord_through_bridge(buttons: &[&str]) -> Option<bool> {
    let id = BOUND.get().or_else(|| current().map(|s| s.id))?;
    let link = BRIDGE.lock().unwrap_or_else(|e| e.into_inner()).as_ref().filter(|(of, _)| *of == id).map(|(_, l)| l.clone())?;
    let ok = link.press(&buttons.iter().map(|b| pad_button(b)).collect::<Option<Vec<_>>>()?)?;
    if !ok {
        println!("standalone: the controller bridge did not press {buttons:?}");
    }
    Some(ok)
}

/// Presses `buttons` (InputPlumber capability names, pad buttons or keyboard keys) together: pressed in
/// order, released in reverse. Returns once the last release has gone out and the emulator has seen it.
fn chord(buttons: &[&str]) -> bool {
    if !bound_game_runs() {
        println!("standalone: keys of a game that has ended are not pressed");
        return false;
    }
    #[cfg(target_os = "linux")]
    if let Some(ok) = chord_through_bridge(buttons) {
        return ok;
    }
    let ok = crate::proc::status_with_timeout(
        std::process::Command::new("busctl")
            .args(["call", "org.shadowblip.InputPlumber", "/org/shadowblip/InputPlumber/CompositeDevice0"])
            .args(["org.shadowblip.Input.CompositeDevice", "SendButtonChord", "as"])
            .arg(buttons.len().to_string())
            .args(buttons),
        crate::proc::HELPER,
    )
    .is_ok_and(|s| s.success());
    std::thread::sleep(chord_time(buttons.len()));
    ok
}

/// SendButtonChord answers at once and sends one event every 80 ms; then Dolphin's loop has to see the
/// hotkey released before it takes the next combination.
fn chord_time(buttons: usize) -> Duration {
    Duration::from_millis(80 * (2 * buttons as u64).saturating_sub(1) + 90)
}

/// PCSX2's PINE protocol: `[u32 size][u8 opcode][args]` in, `[u32 size][u8 0 = ok][data]` out.
mod pine {
    use std::io::{Read, Write};
    use std::os::unix::net::UnixStream;
    use std::time::Duration;

    pub const SAVE_STATE: u8 = 0x9;
    pub const LOAD_STATE: u8 = 0xA;
    pub const ID: u8 = 0xC;
    pub const UUID: u8 = 0xD;
    pub const STATUS: u8 = 0xF;
    pub const RUNNING: u32 = 0;
    pub const SHUTDOWN: u32 = 2;

    fn socket() -> String {
        let dir = std::env::var("XDG_RUNTIME_DIR").unwrap_or_else(|_| "/tmp".into());
        format!("{dir}/pcsx2.sock")
    }

    pub fn call(op: u8, args: &[u8]) -> Option<Vec<u8>> {
        // A worker of a game that has ended never reaches the next one's ARMSX2 (`super::Turn`).
        if !super::bound_game_runs() {
            return None;
        }
        let mut s = UnixStream::connect(socket()).ok()?;
        s.set_read_timeout(Some(Duration::from_secs(3))).ok()?;
        s.set_write_timeout(Some(Duration::from_secs(3))).ok()?;
        let mut req = ((args.len() + 5) as u32).to_le_bytes().to_vec();
        req.push(op);
        req.extend_from_slice(args);
        s.write_all(&req).ok()?;
        let mut head = [0u8; 4];
        s.read_exact(&mut head).ok()?;
        let mut body = vec![0; (u32::from_le_bytes(head) as usize).checked_sub(4)?];
        s.read_exact(&mut body).ok()?;
        (body.first() == Some(&0)).then(|| body[1..].to_vec())
    }

    /// Replies carrying a string: `[u32 length][bytes][NUL]`.
    pub fn string(op: u8) -> Option<String> {
        let reply = call(op, &[])?;
        let text = reply.get(4..)?;
        let end = text.iter().position(|b| *b == 0).unwrap_or(text.len());
        Some(String::from_utf8_lossy(&text[..end]).into_owned()).filter(|s| !s.is_empty())
    }

    /// 0 running, 1 paused, 2 no game.
    pub fn status() -> Option<u32> {
        let reply = call(STATUS, &[])?;
        Some(u32::from_le_bytes(reply.get(..4)?.try_into().ok()?))
    }
}

/// ROCKNIX's pad hotkeys in Dolphin nogui (patch 000-hotkeys), pressed through InputPlumber. Wii games too:
/// the patch reads the GameCube pad of port 1, which start_dolphin_wii.sh configures for exactly that.
/// Moves a state an emulator just saved into its slot (`from`) to its place `to` (`fsutil::move_file`, which never damages
/// `to`). When the move fails, the state is kept beside the slot (`<slot>.pocket-ui-unmoved-<time>`) before the slot's own
/// state is put back over it, so it is never gone from both places (the callers removed it). True when
/// it reached `to`.
fn move_saved_state(from: &Path, to: &Path) -> bool {
    let Err(e) = crate::fsutil::move_file(from, to) else { return true };
    if from.symlink_metadata().is_err() {
        eprintln!("standalone: {} to {}: {e}", from.display(), to.display());
        return false;
    }
    let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
    let aside = PathBuf::from(format!("{}.pocket-ui-unmoved-{secs}", from.display()));
    match std::fs::rename(from, &aside) {
        Ok(()) => eprintln!("standalone: {} not moved to {} ({e}); kept as {}", from.display(), to.display(), aside.display()),
        Err(e2) => eprintln!("standalone: {} not moved to {} ({e}), nor kept aside ({e2})", from.display(), to.display()),
    }
    false
}

mod dolphin {
    use std::path::Path;
    use std::time::Duration;

    /// Time between the window appearing and the hotkeys being read reliably.
    pub const SETTLE: Duration = Duration::from_secs(3);
    const L3: &str = "Gamepad:Button:LeftStick";
    const R3: &str = "Gamepad:Button:RightStick";
    const UP: &str = "Gamepad:Button:DPadUp";
    const DOWN: &str = "Gamepad:Button:DPadDown";

    #[derive(Clone, Copy, PartialEq, Debug)]
    pub enum Action {
        Save,
        Load,
    }

    pub fn hotkey_name(guide: bool) -> &'static str {
        if guide {
            "Gamepad:Button:Guide"
        } else {
            "Gamepad:Button:Select"
        }
    }

    /// HOTKEY + Up/Down with both stick clicks held, which the profiles take as neither L nor R
    /// (`defaults::with_extra_triggers`) and the Wiimote as nothing (`defaults::with_quiet_wiimote`).
    fn step(hk: &'static str, dir: &'static str) -> Vec<&'static str> {
        vec![L3, R3, hk, dir]
    }

    /// The stick click first, then HOTKEY: GC R (save) or L (load) through the profiles' extra binding,
    /// and the Wiimote never sees HOTKEY alone.
    fn act(action: Action, hk: &'static str) -> Vec<&'static str> {
        match action {
            Action::Save => vec![R3, hk],
            Action::Load => vec![L3, hk],
        }
    }

    /// The chords that run `action` on `slot`. Dolphin starts every game on slot 0 and only steps it up and
    /// down, so other slots are reached by stepping there and back.
    pub fn chords(slot: u8, action: Action, hk: &'static str) -> Vec<Vec<&'static str>> {
        let mut v: Vec<_> = (0..slot).map(|_| step(hk, UP)).collect();
        v.push(act(action, hk));
        v.extend((0..slot).map(|_| step(hk, DOWN)));
        v
    }

    /// Presses `chords(slot, action, …)`; if a step up fails, the action is left out (it would hit the wrong
    /// slot) and only the steps that went out are undone.
    pub fn in_slot(slot: u8, action: Action, guide: bool) -> bool {
        let plan = chords(slot, action, hotkey_name(guide));
        let (ups, rest) = plan.split_at(slot as usize);
        let (act, downs) = rest.split_first().expect("chords() always holds the action");
        let sent = ups.iter().take_while(|c| super::chord(c)).count();
        let ok = sent == ups.len() && super::chord(act);
        for c in &downs[..sent] {
            super::chord(c);
        }
        ok
    }

    /// One of ROCKNIX's setting hotkeys (HOTKEY + GC Y, X or B; `button` is the InputPlumber button the
    /// profile binds to it), with both stick clicks held first like the slot steps: the profiles take that as
    /// neither L nor R, so it never saves or loads by accident.
    pub fn toggle(button: &'static str, hk: &'static str) -> Vec<&'static str> {
        vec![L3, R3, hk, button]
    }


    /// Saves into the slot the hotkeys start on (`.s00`, no stepping) and moves the file to `dest`; what was in
    /// `.s00` is put back.
    pub fn through_transit_save(transit: &Path, dest: &Path, guide: bool) -> bool {
        let Ok(backup) = super::azahar::park(transit) else { return false };
        // Parked: whatever appears in the transit slot now is the state just asked for.
        let saved = in_slot(0, Action::Save, guide) && super::wait_written(super::Emu::Dolphin, transit, None);
        let ok = saved && super::move_saved_state(transit, dest);
        // Only a save that never finished goes; one that didn't move is kept aside (`move_saved_state`).
        if !saved {
            let _ = std::fs::remove_file(transit);
        }
        super::azahar::unpark(transit, backup);
        ok
    }

    /// Puts `from` into `.s00` (a hard link) and loads that slot; once Dolphin has read the file (or after
    /// `LOAD_WAIT`) it goes again and what was in `.s00` comes back.
    pub fn through_transit_load(transit: &Path, from: &Path, guide: bool) -> super::Loaded {
        let Ok(backup) = super::azahar::park(transit) else { return super::Loaded::NotSent };
        let linked = super::link_for_load(from, transit);
        let loaded = if linked { super::watched(transit, || in_slot(0, Action::Load, guide)) } else { super::Loaded::NotSent };
        println!("standalone: dolphin and the state: {loaded:?}");
        let _ = std::fs::remove_file(transit);
        super::azahar::unpark(transit, backup);
        loaded
    }

    /// Dolphin's state names (ROCKNIX patch 002): a disc image's file name; executables (DOL, ELF) use
    /// Dolphin's game id "ID-<name>"; a playlist the first disc. WAD channels are named after the id in the
    /// file, which we don't read.
    pub fn state_base(rom: &Path) -> Option<String> {
        let ext = rom.extension().and_then(|e| e.to_str()).unwrap_or_default().to_ascii_lowercase();
        match ext.as_str() {
            "dol" | "elf" => Some(format!("ID-{}", rom.file_stem()?.to_str()?)),
            "wad" => None,
            "m3u" => {
                let list = std::fs::read_to_string(rom).ok()?;
                let first = list.lines().map(str::trim).find(|l| !l.is_empty() && !l.starts_with('#'))?;
                Some(Path::new(first).file_name()?.to_str()?.to_string())
            }
            _ => Some(rom.file_name()?.to_str()?.to_string()),
        }
    }

    /// A mapped Dolphin render window in sway's tree (it has no app_id; its title starts with "Dolphin").
    pub fn has_window(tree: &str) -> bool {
        fn find(node: &serde_json::Value) -> bool {
            node["name"].as_str().is_some_and(|n| n.starts_with("Dolphin"))
                || node["nodes"]
                    .as_array()
                    .into_iter()
                    .chain(node["floating_nodes"].as_array())
                    .flatten()
                    .any(find)
        }
        serde_json::from_str::<serde_json::Value>(tree).is_ok_and(|t| find(&t))
    }

    /// Dolphin's render window is mapped in sway (it has no app_id; its title starts with "Dolphin").
    pub fn window_open() -> bool {
        crate::control::ipc::tree_json(crate::control::SWAY_TIMEOUT).is_some_and(|tree| has_window(&tree))
    }
}

/// Azahar (ROCKNIX's azahar-sa, Qt): its keyboard shortcuts pressed on InputPlumber's keyboard, its one quick
/// slot, and the window it runs in.
mod azahar {
    use std::path::{Path, PathBuf};
    use std::time::Duration;

    /// Quick Save and Quick Load (slot 0) in ROCKNIX's qt-config.ini; ROCKNIX's HOME+R1/L1 send the same.
    pub const SAVE: &[&str] = &["Keyboard:KeyLeftAlt", "Keyboard:KeyS"];
    pub const LOAD: &[&str] = &["Keyboard:KeyLeftAlt", "Keyboard:KeyL"];
    /// Time between the game's title appearing and a state load being taken.
    pub const SETTLE: Duration = Duration::from_secs(3);

    /// Program id of a CCI/CXI game (Azahar names states `<id as 16 hex digits>.NN.cst`); 0 for 3DSX and
    /// ELF homebrew, which have none. None for CIA (Azahar can't boot it) and compressed images.
    pub fn title_id(rom: &Path) -> Option<u64> {
        let ext = rom.extension().and_then(|e| e.to_str()).unwrap_or_default().to_ascii_lowercase();
        match ext.as_str() {
            "3dsx" | "z3dsx" | "elf" | "axf" => Some(0),
            "3ds" | "cci" | "cxi" | "app" => {
                use std::io::{Read, Seek, SeekFrom};
                let mut f = std::fs::File::open(rom).ok()?;
                let mut read_at = |at: u64| {
                    let mut head = [0u8; 0x200];
                    f.seek(SeekFrom::Start(at)).ok()?;
                    f.read_exact(&mut head).ok()?;
                    Some(head)
                };
                let head = read_at(0)?;
                // NCSD: partition 0's offset (in 0x200-byte units) at 0x120; its NCCH header carries the id.
                let ncch = match &head[0x100..0x104] {
                    b"NCCH" => head,
                    b"NCSD" => read_at(u32::from_le_bytes(head[0x120..0x124].try_into().ok()?) as u64 * 0x200)?,
                    _ => return None,
                };
                (&ncch[0x100..0x104] == b"NCCH").then(|| u64::from_le_bytes(ncch[0x118..0x120].try_into().unwrap()))
            }
            _ => None,
        }
    }

    /// Sets `key=value` in `[section]` of a Qt settings file, and `key\default=false`: with `\default=true`
    /// Azahar ignores the value and uses its built-in default.
    pub fn qt_set(text: &str, section: &str, key: &str, value: &str) -> String {
        let t = qt_one(text, section, key, value);
        qt_one(&t, section, &format!("{key}\\default"), "false")
    }

    fn qt_one(text: &str, section: &str, key: &str, value: &str) -> String {
        let header = format!("[{section}]");
        let line = format!("{key}={value}");
        let mut out: Vec<String> = Vec::new();
        let (mut in_section, mut done) = (false, false);
        for l in text.lines() {
            if l.starts_with('[') {
                if in_section && !done {
                    let at = out.iter().rposition(|o| !o.trim().is_empty()).map_or(out.len(), |i| i + 1);
                    out.insert(at, line.clone());
                    done = true;
                }
                in_section = l.trim() == header;
            } else if in_section && !done && l.split_once('=').is_some_and(|(k, _)| k == key) {
                out.push(line.clone());
                done = true;
                continue;
            }
            out.push(l.to_string());
        }
        if !done {
            if !in_section {
                out.push(String::new());
                out.push(header);
            }
            out.push(line);
        }
        out.join("\n") + "\n"
    }

    /// A window titled "Azahar <version> | <game>" (it has no game part before one has booted).
    pub fn game_window(tree: &str) -> bool {
        fn find(node: &serde_json::Value) -> bool {
            node["name"].as_str().is_some_and(|n| n.starts_with("Azahar") && n.contains(" | "))
                || node["nodes"]
                    .as_array()
                    .into_iter()
                    .chain(node["floating_nodes"].as_array())
                    .flatten()
                    .any(find)
        }
        serde_json::from_str::<serde_json::Value>(tree).is_ok_and(|t| find(&t))
    }

    pub fn game_running() -> bool {
        crate::control::ipc::tree_json(crate::control::SWAY_TIMEOUT).is_some_and(|tree| game_window(&tree))
    }

    fn pid() -> Option<i32> {
        super::find_pid(None, super::Emu::Azahar.process())
    }

    fn swaymsg(cmd: &str) -> bool {
        crate::control::sway_command(cmd)
    }

    /// Keyboard shortcuts reach the focused window only, and sway doesn't focus a window hidden behind
    /// pocket-ui's: Azahar is put in front while it saves or loads. With `restore` (Quit, sleep, resume)
    /// pocket-ui goes back in front after if it was there; the menu's own Save and Load leave the game shown
    /// (the menu is closing, and may still look focused when this starts).
    fn in_front<T>(restore: bool, f: impl FnOnce() -> T) -> T {
        let ui_in_front = crate::control::focused_window(crate::control::SWAY_TIMEOUT).is_none();
        if let Some(pid) = pid() {
            let own = crate::control::OWN_APP_ID;
            if swaymsg(&format!(
                r#"[app_id="{own}"] fullscreen disable; [pid={pid}] focus; [pid={pid}] fullscreen enable"#
            )) && ui_in_front
            {
                // Qt takes the keyboard focus a moment after sway gives it.
                std::thread::sleep(Duration::from_millis(300));
            }
        }
        let result = f();
        if restore && ui_in_front {
            crate::control::show_ui();
        }
        result
    }

    /// Asks Azahar's window to close (Exit, without the question: `confirmClose` is off).
    pub fn close_window(pid: i32) -> bool {
        swaymsg(&format!("[pid={pid}] kill"))
    }

    /// The same for every process of a port's group in one call (whichever of them owns the window).
    pub fn close_windows(pids: &[i32]) -> bool {
        let cmd = pids.iter().map(|p| format!("[pid={p}] kill")).collect::<Vec<_>>().join("; ");
        swaymsg(&cmd)
    }

    fn backup_of(quick: &Path) -> PathBuf {
        PathBuf::from(format!("{}.pocket-ui", quick.display()))
    }

    /// Moves the quick slot aside while the resume state passes through it. None when there is none. Refused while
    /// an earlier backup is still there (it is the player's own slot; `recover` puts it back first): parking again
    /// would replace it.
    pub(super) fn park(quick: &Path) -> std::io::Result<Option<PathBuf>> {
        let backup = backup_of(quick);
        if backup.symlink_metadata().is_ok() {
            eprintln!("standalone: {} is still parked; not parking over it", quick.display());
            return Err(std::io::Error::from(std::io::ErrorKind::AlreadyExists));
        }
        if !quick.exists() {
            return Ok(None);
        }
        std::fs::rename(quick, &backup)?;
        Ok(Some(backup))
    }

    /// Puts the parked slot back; a failure is told on the shelf after the game (`save_trouble::STATE_NOT_BACK`), and
    /// the next start's `recover` tries again.
    pub(super) fn unpark(quick: &Path, backup: Option<PathBuf>) {
        if let Some(Err(e)) = backup.map(|b| std::fs::rename(b, quick)) {
            crate::save_trouble::note_state_not_back(&e);
        }
    }

    fn same_file(a: &Path, b: &Path) -> bool {
        use std::os::unix::fs::MetadataExt;
        matches!((std::fs::metadata(a), std::fs::metadata(b)), (Ok(x), Ok(y)) if x.dev() == y.dev() && x.ino() == y.ino())
    }

    /// Two files with the same bytes (only after a cut session, at the next start).
    pub(super) fn same_contents(a: &Path, b: &Path) -> bool {
        use std::io::Read;
        let (Ok(ma), Ok(mb)) = (std::fs::metadata(a), std::fs::metadata(b)) else { return false };
        if ma.len() != mb.len() {
            return false;
        }
        let (Ok(fa), Ok(fb)) = (std::fs::File::open(a), std::fs::File::open(b)) else { return false };
        let (mut ra, mut rb) = (std::io::BufReader::new(fa), std::io::BufReader::new(fb));
        let (mut ba, mut bb) = (vec![0u8; 1 << 16], vec![0u8; 1 << 16]);
        loop {
            let (Ok(na), Ok(nb)) = (ra.read(&mut ba), rb.read(&mut bb)) else { return false };
            if na != nb || ba[..na] != bb[..nb] {
                return false;
            }
            if na == 0 {
                return true;
            }
        }
    }

    /// After pocket-ui stopped in the middle of a Quit save or a resume: the quick slot back in place, a
    /// resume state written meanwhile kept as such. A link of the auto or undo state (a load) just goes.
    #[cfg(test)]
    pub(super) fn recover(quick: &Path, auto: &Path, undo: &Path) {
        recover_from(quick, auto, &[undo]);
    }

    /// [`recover`] where a Load may also have linked one of `loads` (Before load, Previous quit) into the slot: such a
    /// link just goes, it is no new save (Previous quit renamed over a newer Continue).
    pub(super) fn recover_from(quick: &Path, auto: &Path, loads: &[&Path]) {
        let backup = backup_of(quick);
        if !backup.exists() {
            return;
        }
        if quick.exists() {
            // Losing either is fine for the slot: the rename below puts the parked slot over whatever stays.
            // A load's copy on a card without second names (exFAT, `link_for_load`) is the same bytes, not the same file.
            let a_load = |l: &Path| same_file(quick, l) || same_contents(quick, l);
            if a_load(auto) || loads.iter().any(|l| a_load(l)) {
                let _ = std::fs::remove_file(quick);
            } else {
                // A Quit's save that wasn't moved yet: the Continue it replaces is kept apart first. Without room for that
                // copy the Continue stays, and the leftover goes aside under a name of its own (a rename needs no room).
                if auto.is_file() && super::keep_dated(auto).is_none() {
                    let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
                    let aside = PathBuf::from(format!("{}.pocket-ui-unmoved-{secs}", quick.display()));
                    if let Err(e) = std::fs::rename(quick, &aside) {
                        eprintln!("standalone: the leftover in {} stays where it is: {e}", quick.display());
                    }
                    // The parked slot can't go back over it then: it waits for the next start.
                    if quick.exists() {
                        return;
                    }
                } else if let Err(e) = std::fs::rename(quick, auto) {
                    eprintln!("standalone: the resume state in {} stays unnamed: {e}", quick.display());
                }
            }
        }
        if let Err(e) = std::fs::rename(&backup, quick) {
            crate::save_trouble::note_state_not_back(&e);
        }
    }

    /// Quick Save into `quick`; with `to`, the state is moved there and the quick slot kept as it was.
    pub fn save(quick: &Path, to: Option<&Path>) -> bool {
        let Some(to) = to else {
            let before = crate::fsutil::stamp(quick);
            return in_front(false, || super::chord(SAVE) && super::wait_written(super::Emu::Azahar, quick, before));
        };
        let Ok(backup) = park(quick) else { return false };
        let saved = in_front(true, || super::chord(SAVE) && super::wait_written(super::Emu::Azahar, quick, None));
        let ok = saved && super::move_saved_state(quick, to);
        // Only a save that never finished goes; one that didn't move is kept aside (`move_saved_state`).
        if !saved {
            let _ = std::fs::remove_file(quick);
        }
        unpark(quick, backup);
        ok
    }

    /// Quick Load from `quick`; with `from`, that state is put into the quick slot (a hard link) until
    /// Azahar has opened it, then the quick slot is put back.
    pub fn load(quick: &Path, from: Option<&Path>) -> super::Loaded {
        let Some(from) = from else {
            return super::sent(in_front(false, || super::chord(LOAD)));
        };
        let Ok(backup) = park(quick) else { return super::Loaded::NotSent };
        let linked = super::link_for_load(from, quick);
        let loaded = if linked { super::watched(quick, || in_front(true, || super::chord(LOAD))) } else { super::Loaded::NotSent };
        println!("standalone: azahar and the state: {loaded:?}");
        let _ = std::fs::remove_file(quick);
        unpark(quick, backup);
        loaded
    }

    /// Tells when a file is being read as a whole, through inotify.
    #[cfg(target_os = "linux")]
    pub mod opened {
        pub use crate::standalone::Opened;
        use std::os::unix::ffi::OsStrExt;
        use std::path::Path;
        use std::time::{Duration, Instant};

        pub struct Watch(i32);

        impl Watch {
            pub fn new(path: &Path) -> Option<Watch> {
                let name = std::ffi::CString::new(path.as_os_str().as_bytes()).ok()?;
                // SAFETY: plain inotify calls; the descriptor is owned by Watch and closed on drop.
                let fd = unsafe { libc::inotify_init1(libc::IN_NONBLOCK | libc::IN_CLOEXEC) };
                if fd < 0 {
                    return None;
                }
                let w = Watch(fd);
                (unsafe { libc::inotify_add_watch(fd, name.as_ptr(), libc::IN_OPEN | libc::IN_CLOSE) } >= 0).then_some(w)
            }

            /// [`Opened::Held`] once the file has stayed open for `held`; else, after `within`, whether it was opened at all.
            pub fn outcome(&self, held: Duration, within: Duration) -> Opened {
                let end = Instant::now() + within;
                self.outcome_until(held, || end)
            }

            /// [`outcome`](Self::outcome) with an end that may move meanwhile: `end` is asked again at least once a second.
            pub fn outcome_until(&self, held: Duration, end: impl Fn() -> Instant) -> Opened {
                let mut open_since: Option<Instant> = None;
                let mut opened = false;
                loop {
                    let end = end();
                    let now = Instant::now();
                    if open_since.is_some_and(|t| now >= t + held) {
                        return Opened::Held;
                    }
                    if now >= end {
                        return if opened { Opened::Brief } else { Opened::Never };
                    }
                    let until = open_since.map_or(end, |t| (t + held).min(end));
                    let mut pfd = libc::pollfd {
                        fd: self.0,
                        events: libc::POLLIN,
                        revents: 0,
                    };
                    let ms = until.saturating_duration_since(now).as_millis().clamp(1, 1000) as i32;
                    // SAFETY: one pollfd on our own descriptor.
                    if unsafe { libc::poll(&mut pfd, 1, ms) } <= 0 {
                        continue;
                    }
                    let mut buf = [0u8; 4096];
                    // SAFETY: reads into a buffer of the given size.
                    let n = unsafe { libc::read(self.0, buf.as_mut_ptr().cast(), buf.len()) };
                    let mut at = 0usize;
                    // struct inotify_event: wd i32, mask u32, cookie u32, len u32, name[len].
                    while n > 0 && at + 16 <= n as usize {
                        let mask = u32::from_ne_bytes(buf[at + 4..at + 8].try_into().unwrap());
                        let len = u32::from_ne_bytes(buf[at + 12..at + 16].try_into().unwrap()) as usize;
                        if mask & libc::IN_OPEN != 0 {
                            open_since = Some(Instant::now());
                            opened = true;
                        }
                        if mask & libc::IN_CLOSE != 0 {
                            open_since = None;
                        }
                        at += 16 + len;
                    }
                }
            }
        }

        impl Drop for Watch {
            fn drop(&mut self) {
                // SAFETY: closes the descriptor this Watch owns.
                unsafe { libc::close(self.0) };
            }
        }
    }

    /// Elsewhere (unit tests on the Mac): a fixed wait.
    #[cfg(not(target_os = "linux"))]
    pub mod opened {
        pub use crate::standalone::Opened;
        use std::path::Path;
        use std::time::Duration;

        pub struct Watch;

        impl Watch {
            pub fn new(_path: &Path) -> Option<Watch> {
                Some(Watch)
            }

            pub fn outcome(&self, _held: Duration, _within: Duration) -> Opened {
                std::thread::sleep(Duration::from_secs(3));
                Opened::Held
            }

            pub fn outcome_until(&self, _held: Duration, _end: impl Fn() -> std::time::Instant) -> Opened {
                Opened::Held
            }
        }
    }
}

/// Settings written into the emulators' own config files under /storage, the way ROCKNIX's start scripts and
/// setsettings do, so ROCKNIX doesn't overwrite them.
mod defaults {
    use super::Emu;
    use std::path::Path;

    const ARMSX2_INI: &str = "/storage/.config/ARMSX2/inis/PCSX2.ini";

    fn pcsx2_ini() -> String {
        {
            ARMSX2_INI.to_string()
        }
    }
    /// start_dolphin_gc.sh copies one of these to GCPadNew.ini on every start (it only creates them when
    /// missing); start_dolphin_wii.sh always the `south.stacked` one, for the hotkeys.
    const DOLPHIN_PROFILES: &str = "/storage/.config/dolphin-emu/GamecubeControllerProfiles";
    /// start_dolphin_wii.sh copies one of these to WiimoteNew.ini on every start; `custom.ini` is the
    /// player's own and stays as it is.
    const WII_PROFILES: &str = "/storage/.config/dolphin-emu/WiiControllerProfiles";
    const WII_STOCK_PROFILES: [&str; 4] = ["classic.ini", "hremote.ini", "nunchuck.ini", "vremote.ini"];
    /// start_azahar.sh copies ROCKNIX's config here when missing.
    const AZAHAR_STOCK: &str = "/usr/config/azahar";
    const AZAHAR_DIR: &str = "/storage/.config/azahar";

    /// Measured on the Mini V2 (docs/BIG-EMULATORS.md). Keys that ROCKNIX's start scripts rewrite on every
    /// launch go into system.cfg, where the scripts read them; the rest into the emulator's own INI.
    const PS2_SYSTEM: &[(&str, &str)] = &[("ps2.internal_resolution", "2")];
    const PS2_INI: &[(&str, &str, Option<&str>)] = &[("EmuCore/GS", "Renderer", Some("14")), ("EmuCore", "EnableWideScreenPatches", Some("false"))];
    const GC_SYSTEM: &[(&str, &str)] = &[("gamecube.graphics_backend", "vulkan"), ("gamecube.internal_resolution", "2")];
    /// Bumped when the values above change, so they are offered once more.
    const VERSION: u32 = 2;

    /// ARMSX2's INI keys that are set on every start. `OsdMessagesPos = 0` (None) drops ARMSX2's on-screen toasts:
    /// GameDB's "Current Blending Accuracy is Basic. Recommended Blending Accuracy for this game is High" is posted
    /// by every `VMManager::ApplySettings` (each PINE SetSetting, so each option pocket-ui applies) whenever the
    /// game's recommended level is above ours (2x, Basic), and ARMSX2 (commit 19c83bf) has no switch for it
    /// (`WarnAboutUnsafeSettings` is another list of warnings); the same toast logic covers the alpha-test and AA1
    /// recommendations. The FPS counter is not a toast (`OsdPerformancePos`); pocket-ui shows its own notices.
    pub(super) const ARMSX2_ENFORCED: &[(&str, &str, Option<&str>)] = &[
        ("EmuCore", "EnablePINE", Some("true")),
        ("UI", "ConfirmShutdown", Some("false")),
        // Started without `-bigpicture` (`armsx2_launch`), an unfinished setup would open ARMSX2's desktop wizard,
        // made for a mouse, before the game; ROCKNIX's own config has it done.
        ("UI", "SetupWizardIncomplete", Some("false")),
        ("Pad1", "Analog", None),
        ("EmuCore/GS", "VsyncEnable", Some("false")),
        ("EmuCore/GS", "OsdMessagesPos", Some("0")),
    ];

    /// What the pause menu depends on is enforced on every start; the tuned defaults (PS2 and GameCube only,
    /// Wii and 3DS are not measured) are written once per `VERSION`, so whatever the player changes
    /// afterwards (in ROCKNIX or the emulator) stays.
    pub fn apply(emu: Emu, system: &str, rom: &Path, data_dir: &Path) {
        let tuned = match (emu, system) {
            (Emu::Armsx2, _) => Some(("defaults-ps2", PS2_SYSTEM, PS2_INI)),
            (Emu::Dolphin, "gamecube") => Some(("defaults-gamecube", GC_SYSTEM, &[][..])),
            _ => None,
        };
        if let Some((name, system_kvs, ini)) = tuned {
            let marker = data_dir.join(name);
            if defaults_needed(&marker) {
                let ok = (set_system_defaults(system_kvs)) && (ini.is_empty() || edit_ini(&pcsx2_ini(), ini));
                if ok {
                    let _ = crate::fsutil::write_atomic(&marker, format!("{VERSION}\n").as_bytes());
                }
            }
        }
        match emu {
            // Everything hakuX needs is in the appendconfig `hakux::prepare` writes at every start.
            Emu::Hakux | Emu::OptionsOnly(_) => {}
            // PINE for save/load; no "are you sure" box on quit; HOME (Guide) belongs to pocket-ui, not to the
            // DualShock's analog button. No vsync: with it, ARMSX2's GS thread waits for the compositor, which
            // shows nothing of the game while the pause menu is up, so the Quit save never finished.
            Emu::Armsx2 => {
                let ini = pcsx2_ini();
                // A Flatpak that has never run has no ini yet: PINE must be on at its first start.
                edit_ini(&ini, ARMSX2_ENFORCED);
                armsx2_hotkeys(&ini, data_dir, super::kids());
            }
            Emu::Dolphin => {
                let hotkey = if super::hotkey_is_guide(system, rom) { "Guide" } else { "Back" };
                let kids = super::kids();
                edit_files(
                    DOLPHIN_PROFILES,
                    |name| name.starts_with("GCPadNew.ini.") && !name.ends_with("backup"),
                    |t| with_hotkey_for(&with_extra_triggers(t, hotkey), hotkey, kids),
                );
                if system == "wii" {
                    edit_files(WII_PROFILES, |name| WII_STOCK_PROFILES.contains(&name), with_quiet_wiimote);
                }
            }
            Emu::Azahar => azahar_config(),
        }
    }

    fn defaults_needed(marker: &Path) -> bool {
        std::fs::read_to_string(marker).ok().and_then(|v|v.trim().parse::<u32>().ok()) != Some(VERSION)
    }

    /// Where the `[Hotkeys]` lines of ARMSX2's INI wait while a Kids Mode's game plays.
    const ARMSX2_HOTKEYS_KEPT: &str = "kids-armsx2-hotkeys";

    /// ARMSX2's own shortcuts are `[Hotkeys]` lines: HOME + X its menu with every setting, HOME + a shoulder a state. For a
    /// Kids Mode's game they go, kept in a file of the mode's; any other start (or the mode going off) puts them back.
    fn armsx2_hotkeys(ini: &str, data_dir: &Path, kids: bool) {
        let Ok(old) = std::fs::read_to_string(ini) else { return };
        let keep = data_dir.join(ARMSX2_HOTKEYS_KEPT);
        let new = if kids {
            let (new, lines) = without_hotkeys(&old);
            if !lines.is_empty() && !keep.exists() {
                let _ = crate::fsutil::write_atomic(&keep, (lines.join("\n") + "\n").as_bytes());
            }
            new
        } else {
            let Ok(kept) = std::fs::read_to_string(&keep) else { return };
            let new = with_hotkeys(&old, &kept);
            let _ = std::fs::remove_file(&keep);
            new
        };
        if new != old {
            write_atomic(ini, &new);
        }
    }

    /// The INI without the keys of `[Hotkeys]`, and those lines.
    pub fn without_hotkeys(ini: &str) -> (String, Vec<String>) {
        let (mut out, mut lines, mut inside) = (String::new(), Vec::new(), false);
        for line in ini.lines() {
            let t = line.trim();
            if t.starts_with('[') {
                inside = t == "[Hotkeys]";
            }
            if inside && !t.starts_with('[') && t.contains('=') {
                lines.push(line.to_string());
            } else {
                out.push_str(line);
                out.push('\n');
            }
        }
        (out, lines)
    }

    pub fn with_hotkeys(ini: &str, kept: &str) -> String {
        kept.lines().filter_map(|l| l.split_once('=')).fold(ini.to_string(), |t, (k, v)| ini_set(&t, "Hotkeys", k.trim(), Some(v.trim())))
    }

    /// The patch behind Dolphin's HOTKEY chords reads one binding, `Buttons/Hotkey` (SELECT + START quits with no save, SELECT +
    /// a trigger saves or loads, SELECT + A a screenshot and so on). For a Kids Mode's game it also wants a stick click, which every chord
    /// of ours holds (`dolphin::chords`) and a game doesn't ask for: SELECT and a button alone do nothing. Written without the
    /// blank before `=`, which the start scripts' `sed '/^Buttons\/Hotkey =/c…'` would replace; Dolphin's INI reader takes both.
    pub fn with_hotkey_for(profile: &str, hotkey: &str, kids: bool) -> String {
        let closed = format!("Buttons/Hotkey= (`{hotkey}` & (`Thumb L` | `Thumb R`))");
        let lines: Vec<String> = profile
            .lines()
            .map(|line| match (line.starts_with("Buttons/Hotkey"), kids) {
                (true, true) => closed.clone(),
                (true, false) if line.starts_with("Buttons/Hotkey=") => format!("Buttons/Hotkey = `{hotkey}`"),
                _ => line.to_string(),
            })
            .collect();
        lines.join("\n") + "\n"
    }

    pub fn kids_restore(data_dir: &Path) {
        armsx2_hotkeys(&pcsx2_ini(), data_dir, false);
        edit_files(DOLPHIN_PROFILES, |name| name.starts_with("GCPadNew.ini.") && !name.ends_with("backup"), |t| with_hotkey_for(t, "Back", false));
    }

    /// Rewrites the files of `dir` that `pick` names through `edit`, where that changes them.
    fn edit_files(dir: &str, pick: impl Fn(&str) -> bool, edit: impl Fn(&str) -> String) {
        for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            let path = entry.path();
            if !path.file_name().and_then(|n| n.to_str()).is_some_and(&pick) {
                continue;
            }
            if let Ok(text) = std::fs::read_to_string(&path) {
                let new = edit(&text);
                if new != text {
                    write_atomic(&path.to_string_lossy(), &new);
                }
            }
        }
    }

    /// Azahar's qt-config.ini (created from ROCKNIX's like start_azahar.sh does, so it is there to edit on
    /// the first start): no "close Azahar?" question on Quit, no save-state warning box on the first load.
    fn azahar_config() {
        azahar_config_in(Path::new(AZAHAR_DIR),Path::new(AZAHAR_STOCK))
    }

    fn azahar_config_in(dir: &Path, stock: &Path) {
        let ini = dir.join("qt-config.ini");
        if !ini.exists() && std::fs::create_dir_all(dir).is_ok() {
            for entry in std::fs::read_dir(stock).into_iter().flatten().flatten() {
                let to = dir.join(entry.file_name());
                if entry.file_type().is_ok_and(|t| t.is_file()) && !to.exists() {
                    let _ = std::fs::copy(entry.path(), to);
                }
            }
        }
        let Ok(old) = std::fs::read_to_string(&ini) else { return };
        let new = [("confirmClose", "false"), ("saveStateWarning", "false")]
            .iter()
            .fold(old.clone(), |t, (k, v)| super::azahar::qt_set(&t, "UI", k, v));
        if new != old {
            write_atomic(&ini.to_string_lossy(), &new);
        }
    }

    /// Adds each `key=value` to ROCKNIX's system.cfg unless the key is set already (the player chose it).
    /// Under ROCKNIX's lock (`system_cfg`), so a runemu.sh writing at the same moment loses nothing.
    fn set_system_defaults(kvs: &[(&str, &str)]) -> bool {
        set_system_defaults_at(Path::new(super::SYSTEM_CFG),kvs)
    }

    fn set_system_defaults_at(path: &Path, kvs: &[(&str, &str)]) -> bool {
        if !path.exists() {
            return false;
        }
        crate::system_cfg::SystemCfg::at(path).edit(|old| Some(with_system_defaults(old, kvs))).is_ok()
    }

    pub fn with_system_defaults(cfg: &str, kvs: &[(&str, &str)]) -> String {
        let mut out = cfg.to_string();
        for (key, value) in kvs {
            if !cfg.lines().any(|l| l.split_once('=').is_some_and(|(k, _)| k.trim() == *key)) {
                if !out.is_empty() && !out.ends_with('\n') {
                    out.push('\n');
                }
                out.push_str(&format!("{key}={value}\n"));
            }
        }
        out
    }

    /// What our chords press besides the stick clicks, by Dolphin's names: HOTKEY (Select `Back` or `Guide`),
    /// D-pad Up/Down for the slot steps, and the face buttons the setting hotkeys use (GC Y, X, B of the south
    /// profile: InputPlumber West, East, North, which Dolphin sees as `Button N`, `Button E`, `Button W`).
    const CHORD_INPUTS: [&str; 7] = ["`Back`", "`Guide`", "`Pad N`", "`Pad S`", "`Button N`", "`Button E`", "`Button W`"];
    const WIIMOTE_GUARD: &str = " & !`Thumb L` & !`Thumb R`";

    /// In Wii games the pad drives the emulated Wiimote too, where Select is "-", Guide is HOME, the D-pad is
    /// the D-pad and the face buttons are A, B, 1, 2 (or a Classic Controller's): our chords would press them.
    /// The stock profiles bind neither stick click, and every chord holds one from its first press to its last
    /// release, so these bindings are made to ignore the pad while a stick click is held.
    pub fn with_quiet_wiimote(profile: &str) -> String {
        let lines: Vec<String> = profile
            .lines()
            .map(|line| match line.split_once('=') {
                Some((key, value)) if CHORD_INPUTS.iter().any(|i| value.contains(i)) && !value.trim_end().ends_with(WIIMOTE_GUARD) => {
                    format!("{} = ({}){WIIMOTE_GUARD}", key.trim(), value.trim())
                }
                _ => line.to_string(),
            })
            .collect();
        lines.join("\n") + "\n"
    }

    /// ROCKNIX's Dolphin saves on HOTKEY+R and loads on HOTKEY+L, but L and R are the analog triggers, which
    /// InputPlumber can't press. So a controller profile's L and R also answer to HOTKEY + one stick click
    /// (`hotkey` is Dolphin's name for the hotkey button, "Back" or "Guide"); with both clicks held (the slot
    /// steps) they stay off. GC games have no use for the stick clicks.
    pub fn with_extra_triggers(profile: &str, hotkey: &str) -> String {
        let lines: Vec<String> = profile
            .lines()
            .map(|line| {
                let (key, stick, other) = match line.split('=').next().map(str::trim) {
                    Some("Triggers/L") => ("Triggers/L", "Thumb L", "Thumb R"),
                    Some("Triggers/R") => ("Triggers/R", "Thumb R", "Thumb L"),
                    _ => return line.to_string(),
                };
                let bound = line.split_once('=').map_or("", |(_, v)| v.trim());
                // What the profile itself binds, without an extra binding written earlier.
                let own = bound.find(" | (`").map_or(bound, |at| &bound[..at]).trim();
                let extra = format!("(`{hotkey}` & `{stick}` & !`{other}`)");
                if own.is_empty() || own.starts_with("(`") {
                    format!("{key} = {extra}")
                } else {
                    format!("{key} = {own} | {extra}")
                }
            })
            .collect();
        lines.join("\n") + "\n"
    }

    /// Sets (or with `None` removes) `key` in `[section]`; adds the key, or the section, when missing.
    pub fn ini_set(text: &str, section: &str, key: &str, value: Option<&str>) -> String {
        let mut out: Vec<String> = Vec::new();
        let (mut in_section, mut done, mut seen_section) = (false, false, false);
        let header = format!("[{section}]");
        for line in text.lines() {
            let trimmed = line.trim();
            if trimmed.starts_with('[') {
                if in_section && !done {
                    if let Some(v) = value {
                        // Before the blank lines that end the section.
                        let at = out.iter().rposition(|l| !l.trim().is_empty()).map_or(out.len(), |i| i + 1);
                        out.insert(at, format!("{key} = {v}"));
                    }
                    done = true;
                }
                in_section = trimmed == header;
                seen_section |= in_section;
            } else if in_section && !done && trimmed.split('=').next().map(str::trim) == Some(key) && trimmed.contains('=') {
                if let Some(v) = value {
                    out.push(format!("{key} = {v}"));
                }
                done = true;
                continue;
            }
            out.push(line.to_string());
        }
        if !done {
            if let Some(v) = value {
                if !seen_section {
                    out.push(String::new());
                    out.push(header);
                }
                out.push(format!("{key} = {v}"));
            }
        }
        let mut s = out.join("\n");
        s.push('\n');
        s
    }

    /// Applies `edits` to an INI file, writing it (through a temporary file) only when something changed.
    pub fn edit_ini(path: &str, edits: &[(&str, &str, Option<&str>)]) -> bool {
        let Ok(old) = std::fs::read_to_string(path) else { return false };
        let new = edits.iter().fold(old.clone(), |t, (s, k, v)| ini_set(&t, s, k, *v));
        new == old || write_atomic(path, &new)
    }

    fn write_atomic(path: &str, text: &str) -> bool {
        crate::fsutil::write_atomic(Path::new(path), text.as_bytes()).is_ok()
    }

    #[cfg(test)]
    mod file_rule_tests {
        use super::*;
        #[test]
        fn file_source_rule_standalone_configuration() {
            let d=crate::testutil::TestDir::new("standalone-defaults-file-rule");let ini=d.join("PCSX2.ini");
            let seed=b"[EmuCore]\nEnablePINE = false\n[Hotkeys]\nOpenPauseMenu = SDL-0/Back & SDL-0/ButtonX\n";
            for (label,bytes) in crate::file_faults::faults(seed) {
                let _=std::fs::remove_file(&ini);if let Some(bytes)=bytes {std::fs::write(&ini,bytes).unwrap();}
                let ok=edit_ini(&ini.to_string_lossy(),ARMSX2_ENFORCED);
                if label=="valid" {assert!(ok);assert!(std::fs::read_to_string(&ini).unwrap().contains("EnablePINE = true"));}
                armsx2_hotkeys(&ini.to_string_lossy(),&d,true);
            }
            let keep=d.join(ARMSX2_HOTKEYS_KEPT);
            for (label,bytes) in crate::file_faults::faults(b"OpenPauseMenu = SDL-0/Back & SDL-0/ButtonX\n") {
                std::fs::write(&ini,b"[Hotkeys]\n").unwrap();let _=std::fs::remove_file(&keep);if let Some(bytes)=bytes {std::fs::write(&keep,bytes).unwrap();}
                armsx2_hotkeys(&ini.to_string_lossy(),&d,false);
                if label=="valid" {assert!(std::fs::read_to_string(&ini).unwrap().contains("OpenPauseMenu"));}
            }
            let marker=d.join("defaults-ps2");
            for (label,bytes) in crate::file_faults::faults(format!("{VERSION}\n").as_bytes()) {
                let _=std::fs::remove_file(&marker);if let Some(bytes)=bytes {std::fs::write(&marker,bytes).unwrap();}
                if label=="valid" {assert!(!defaults_needed(&marker));}else {let _=defaults_needed(&marker);}
            }
            let cfg=d.join("system.cfg");
            for (label,bytes) in crate::file_faults::faults(b"reader=keep\n") {
                let _=std::fs::remove_file(&cfg);if let Some(bytes)=bytes {std::fs::write(&cfg,bytes).unwrap();}
                let ok=set_system_defaults_at(&cfg,PS2_SYSTEM);if label=="valid" {assert!(ok);let got=std::fs::read_to_string(&cfg).unwrap();assert!(got.contains("reader=keep") && got.contains("ps2.internal_resolution=2"));}
            }
            let azahar=d.join("azahar");std::fs::create_dir_all(&azahar).unwrap();let qt=azahar.join("qt-config.ini");
            for (label,bytes) in crate::file_faults::faults(b"[UI]\nconfirmClose=true\nreader=keep\n") {
                let _=std::fs::remove_file(&qt);if let Some(bytes)=bytes {std::fs::write(&qt,bytes).unwrap();}
                azahar_config_in(&azahar,&d.join("absent-stock"));if label=="valid" {let got=std::fs::read_to_string(&qt).unwrap();assert!(got.contains("confirmClose=false") && got.contains("reader=keep"));}
            }
            let profile=d.join("Rule.ini");
            for (label,bytes) in crate::file_faults::faults(b"[Profile]\nDevice = SDL/0/Reader\nButtons/Hotkey = `Select`\nRumble/Motor = Strong\n") {
                let _=std::fs::remove_file(&profile);if let Some(bytes)=bytes {std::fs::write(&profile,bytes).unwrap();}
                edit_files(&d.to_string_lossy(),|name|name=="Rule.ini",|t|with_hotkey_for(t,"Back",true));
                if label=="valid" {assert!(std::fs::read_to_string(&profile).unwrap().contains("Back"));}
                edit_files(&d.to_string_lossy(),|name|name=="Rule.ini",with_quiet_wiimote);
            }
        }
    }
}

// What the pause menu's emulator settings (`emu_settings.rs`) use of the running game.

/// The running standalone game as `emu_settings` sees it.
pub struct Running {
    pub emu: Emu,
    pub system: String,
    pub rom: PathBuf,
    /// ARMSX2, once the game runs: the disc name "<serial> (<CRC>)".
    pub disc: Option<String>,
}

pub fn session() -> Option<Running> {
    current().map(|s| Running { emu: s.emu, disc: s.base.filter(|_| s.emu == Emu::Armsx2), system: s.system, rom: s.rom })
}

/// A Wii Remote profile as pocket-ui rewrites the stock ones (`defaults::with_quiet_wiimote`).
pub fn quiet_wiimote(profile: &str) -> String {
    defaults::with_quiet_wiimote(profile)
}

/// A hosted or standalone emulator is running (started by us or not).
pub fn emulator_running() -> bool {
    emulator_running_with(|name| find_pid(None, name).is_some())
}

fn emulator_running_with(mut running: impl FnMut(&str) -> bool) -> bool {
    running("pocket-core")
        || [Emu::Armsx2, Emu::Dolphin, Emu::Azahar, Emu::Hakux].iter().any(|e| running(e.process()))
        || [guest::Guest::Cemu, guest::Guest::Rpcs3, guest::Guest::Vita3k].iter().any(|g| running(g.process()))
}

/// A Wii U (Cemu), PS3 (RPCS3) or PS Vita (Vita3K) game is running as a guest (`guest`): Continue and Quit, no states.
pub fn guest_active() -> bool {
    guest::current().is_some()
}

/// Quit from the pause menu for a guest (the game has just been resumed): the emulator's window is closed as its
/// own close button would, then SIGTERM, then SIGKILL (`guest::PLAN`).
pub fn guest_quit(pgid: Option<i32>) {
    guest::quit(pgid);
}

/// Sets `key=value` in `[section]` of Azahar's qt-config.ini, with `key\default=false` so Azahar takes it.
pub fn azahar_qt_set(text: &str, section: &str, key: &str, value: &str) -> String {
    azahar::qt_set(text, section, key, value)
}

/// One PINE request to ARMSX2 (see `mod pine`).
pub fn pine_call(op: u8, args: &[u8]) -> Option<Vec<u8>> {
    pine::call(op, args)
}

/// ARMSX2's VM over PINE: 0 running, 1 paused, 2 no game; None when it doesn't answer.
pub fn pine_status() -> Option<u32> {
    pine::status()
}

/// Presses `buttons` together on the pad the emulator reads (`chord`; InputPlumber names, e.g. "Gamepad:Button:North").
pub fn press_chord(buttons: &[&str]) -> bool {
    match current() {
        Some(s) => turn(&s).is_some_and(|_turn| chord(buttons)),
        None => chord(buttons),
    }
}

/// One of ROCKNIX's Dolphin setting hotkeys: HOTKEY + `button`, stick clicks held first (`dolphin::toggle`).
pub fn dolphin_toggle(button: &'static str) -> bool {
    let Some(s) = current() else { return false };
    // Not between the slot steps of a Save or Load (Dolphin counts the hotkeys globally).
    let Some(_turn) = turn(&s) else { return false };
    chord(&dolphin::toggle(button, dolphin::hotkey_name(hotkey_is_guide(&s.system, &s.rom))))
}

/// Applying settings that need a new start: writes the resume state as Quit does, and only once it is
/// complete closes the emulator (the main loop then starts the game again, which loads the state).
/// `done(false)`: nothing was written and the emulator keeps running.
pub fn save_and_close(pgid: Option<i32>, frame: Option<Image>, done: impl FnOnce(bool) + Send + 'static) {
    let Some(s) = current().filter(|s| quit_plan(s.emu).first() == Some(&Step::SaveResume)) else { return done(false) };
    std::thread::spawn(move || {
        let Some(_turn) = turn(&s) else { return done(false) };
        // As Quit: a stuck game restarts from the Continue it had (with the new settings), the shelf says so later.
        let saved = save_resume(&s, frame.as_ref(), Path::new(crate::freeze_guard::ARMSX2_LOG));
        if saved == Resumed::Written {
            write_preview(&s, Target::Auto, frame);
        }
        let restart = saved != Resumed::Failed;
        done(restart);
        if restart {
            let _ = close(s.emu, pgid);
        }
    });
}

/// Wii U (Cemu), PS3 (RPCS3) and PS Vita (Vita3K) on the SM8550 handhelds: guests of the pause menu without states. Neither emulator
/// has a save state we could press or ask for (Cemu has none at all; RPCS3 has no savestates, and no IPC), so the
/// menu offers Continue and Quit and says honestly that the game keeps its own saves (`pause_saves::OWN_SAVES`).
/// pocket-ui starts them through ROCKNIX's `runemu.sh` as ever; what it adds is the CPU/GPU profile of the other big
/// emulators (Games: performance, Quick settings) and a Quit that closes the emulator's window and escalates, with
/// the process found by name inside the game's process group. Code paths in `main.rs`: `Quit if guest_active()`.
mod guest {
    use super::*;

    #[derive(Clone, Copy, PartialEq, Debug)]
    pub enum Guest {
        Cemu,
        Rpcs3,
        /// A PortMaster port: a launch script with children (gptokeyb, the engine, box86), found by its group, not a name.
        Port,
        Vita3k,
    }

    impl Guest {
        pub fn detect(system: &str, emulator: &str) -> Option<Guest> {
            match (system, emulator) {
                ("wiiu", "cemu") => Some(Guest::Cemu),
                ("ps3", "rpcs3") => Some(Guest::Rpcs3),
                ("ports", _) => Some(Guest::Port),
                ("pico-8", "pico-8") if crate::device::baseos_host() => Some(Guest::Port),
                ("psvita", "vita3k") => Some(Guest::Vita3k),
                _ => None,
            }
        }

        /// Start of the emulator's process name (`comm`; `/usr/bin/cemu`, `/usr/bin/rpcs3-sa`, `/usr/bin/vita3k-sa`). Vita3K:
        /// both ROCKNIX builds, `vita3k-sa` and Vita3K+ `vita3kplus-sa` (psvita's default from ROCKNIX 20261201), so the
        /// performance profile, `emulator_running` and Quit find either.
        pub fn process(self) -> &'static str {
            match self {
                Guest::Cemu => "cemu",
                Guest::Rpcs3 => "rpcs3-sa",
                // No process of one name: `quit_port` works on the whole group.
                Guest::Port => "",
                Guest::Vita3k => "vita3k",
            }
        }
    }

    /// How long each step of a guest's Quit waits before it moves on.
    const CLOSE_WAIT: Duration = Duration::from_secs(8);
    const TERM_WAIT: Duration = Duration::from_secs(5);
    /// The longest a guest's Quit takes when every step runs out its time (the main loop stops it after this plus slack).
    pub(super) const WORST: Duration = CLOSE_WAIT.saturating_add(TERM_WAIT);
    /// The same for all: the window's close request (Cemu's File > Exit, RPCS3 with its exit question off, Vita3K's SDL
    /// quit event) flushes the shader caches and settings; SIGTERM and SIGKILL only if it hangs.
    pub(super) const PLAN: &[Step] = &[
        Step::CloseWindow,
        Step::Exit(CLOSE_WAIT),
        Step::Signal(libc::SIGTERM),
        Step::Exit(TERM_WAIT),
        Step::Signal(libc::SIGKILL),
        Step::KillSame,
    ];


    static GUEST: Mutex<Option<(u64, Guest)>> = Mutex::new(None);

    pub fn current() -> Option<(u64, Guest)> {
        *GUEST.lock().ok()?
    }

    /// A game of a guest emulator starts: noted, and its performance profile set once the emulator's process runs.
    pub fn launch(system: &str, emulator: &str, rom: &Path) {
        let Some(g) = Guest::detect(system, emulator) else { return };
        let id = LAUNCHES.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1;
        if let Ok(mut cur) = GUEST.lock() {
            *cur = Some((id, g));
        }
        // PortMaster ports and BaseOS native PICO-8 have their CPU performance applied and restored by
        // `port_perf` (`app_port_perf`), not through ROCKNIX's `runemu.sh` standalone watcher.
        if g == Guest::Port {
            return;
        }
        let (system, rom) = (system.to_string(), rom.to_path_buf());
        std::thread::spawn(move || {
            let deadline = Instant::now() + Duration::from_secs(120);
            // A Flatpak guest's process has no name we know: the game's group is enough, and the profile is the system's own.
            while find_pid(None, g.process()).is_none() {
                if Instant::now() > deadline || current().is_none_or(|(i, _)| i != id) {
                    return;
                }
                std::thread::sleep(Duration::from_millis(250));
            }
            // runemu.sh has set ROCKNIX's governor before it started the emulator: ours goes on top of it.
            if current().is_some_and(|(i, _)| i == id) {
                set_performance(chosen_performance(&system, &rom));
            }
        });
    }

    pub fn ended() {
        if let Ok(mut cur) = GUEST.lock() {
            *cur = None;
        }
    }


    /// Runs [`PLAN`] on the emulator's process, on a thread (the caller is the UI).
    pub fn quit(pgid: Option<i32>) {
        let Some((id, g)) = current() else { return };
        if g == Guest::Port {
            std::thread::spawn(move || {
                if current() == Some((id, Guest::Port)) { quit_port(pgid); }
            });
            return;
        }
        std::thread::spawn(move || {
            let started = Instant::now();
            println!("standalone: quitting {g:?}, at most {WORST:?}");
            // A window hidden behind our menu may ignore the close request (the Xbox guest's lesson): in front first.
            crate::control::show_game();
            let _ = run_plan(PLAN, g.process(), pgid);
            println!("standalone: {g:?} closed after {:?}", started.elapsed());
        });
    }
}

/// Waits per step of a port's Quit. Most engines end on SIGTERM at once; the window's close request comes first for the
/// ones that write their save on it (SDL's quit event).
const PORT_CLOSE_WAIT: Duration = Duration::from_millis(2500);
const PORT_TERM_WAIT: Duration = Duration::from_millis(2500);
/// The longest a port's Quit takes (the main loop's backstop, `GUEST_GRACE`, comes after it).
pub(crate) const PORT_WORST: Duration = PORT_CLOSE_WAIT.saturating_add(PORT_TERM_WAIT).saturating_add(Duration::from_secs(1));
/// A port owns a session as well as its initial process group. A helper may change its group (sudo, setpgid),
/// but remains part of this launch's session; another port's helpers never enter it.
#[cfg(target_os = "linux")]
pub fn spawn_port(cmd: &mut std::process::Command) -> std::io::Result<std::process::Child> {
    use std::os::unix::process::CommandExt;
    // SAFETY: setsid is async-signal-safe; no allocation or locks between fork and exec.
    unsafe { cmd.pre_exec(|| if libc::setsid() < 0 { Err(std::io::Error::last_os_error()) } else { Ok(()) }); }
    cmd.spawn()
}

/// PID plus kernel start time: a delayed cleanup must never signal a reused PID.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct PortProcess {
    pid: i32,
    start: u64,
    session: i32,
}

fn port_process(pid: i32) -> Option<PortProcess> {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    let fields: Vec<_> = stat.get(stat.rfind(')')? + 2..)?.split_whitespace().collect();
    if *fields.first()? == "Z" { return None; }
    Some(PortProcess { pid, session: fields.get(3)?.parse().ok()?, start: fields.get(19)?.parse().ok()? })
}

fn port_members(session: i32) -> Vec<PortProcess> {
    let Ok(dir) = std::fs::read_dir("/proc") else { return Vec::new() };
    dir.flatten().filter_map(|e| {
        let pid = e.file_name().to_str()?.parse().ok()?;
        port_process(pid).filter(|p| p.session == session)
    }).collect()
}

fn signal_port(processes: &[PortProcess], sig: i32) {
    for p in processes {
        if port_process(p.pid) == Some(*p) {
            // SAFETY: this PID still identifies the process recorded in this port's private session.
            unsafe { libc::kill(p.pid, sig); }
        }
    }
}

/// Quit for a PortMaster port: the window is brought in front and asked to close (SDL ports save on it), then SIGTERM
/// to this launch's session, then SIGKILL. Helpers that changed group are included; unrelated processes are not.
/// Done when no process of the session is left, in a few seconds at most.
fn quit_port(pgid: Option<i32>) {
    let started = Instant::now();
    println!("standalone: quitting a port, at most {PORT_WORST:?}");
    let Some(g) = pgid.filter(|g| *g > 1) else { return };
    let gone = |within: Duration| {
        let end = Instant::now() + within;
        while Instant::now() < end && !port_members(g).is_empty() {
            std::thread::sleep(Duration::from_millis(100));
        }
        port_members(g).is_empty()
    };
    // A window hidden behind our menu may ignore the close request: in front first.
    crate::control::show_game();
    let members = port_members(g);
    if !members.is_empty() {
        azahar::close_windows(&members.iter().map(|p| p.pid).collect::<Vec<_>>());
    }
    if !gone(PORT_CLOSE_WAIT) {
        signal_port(&port_members(g), libc::SIGTERM);
        if !gone(PORT_TERM_WAIT) {
            signal_port(&port_members(g), libc::SIGKILL);
        }
    }
    println!("standalone: port closed after {:?}", started.elapsed());
}

#[cfg(test)]
mod tests {
    use super::defaults::ini_set;
    use super::*;
    use crate::testutil::TestDir;

    /// A Dolphin or Azahar state saved through the emulator's slot that can't move to its place (a full games card across
    /// file systems): it is kept beside the slot, the slot gets the player's own state back, and the place keeps its
    /// earlier state. Before, the callers removed the slot's file on any failure, so the new state was gone from both
    /// places; no test reached the failure path, it needs the emulator's hotkeys.
    #[test]
    fn a_saved_state_that_cannot_move_is_kept_aside() {
        let d = TestDir::new("standalone-unmoved");
        std::fs::create_dir_all(&*d).unwrap();
        let (slot, dest) = (d.join("GAME.s00"), d.join("dest.state"));
        std::fs::write(&slot, b"the player's slot").unwrap();
        std::fs::write(&dest, b"earlier state").unwrap();
        let parked = azahar::park(&slot).unwrap();
        std::fs::write(&slot, vec![b'N'; 4096]).unwrap();
        crate::fsutil::moves_cross_devices(true, Some(100));
        let moved = move_saved_state(&slot, &dest);
        crate::fsutil::moves_cross_devices(false, None);
        assert!(!moved);
        azahar::unpark(&slot, parked);
        assert_eq!(std::fs::read(&slot).unwrap(), b"the player's slot");
        assert_eq!(std::fs::read(&dest).unwrap(), b"earlier state");
        let aside: Vec<_> = std::fs::read_dir(&*d).unwrap().flatten().filter(|e| e.file_name().to_string_lossy().contains(".pocket-ui-unmoved-")).collect();
        assert_eq!(aside.len(), 1);
        assert_eq!(std::fs::read(aside[0].path()).unwrap(), vec![b'N'; 4096], "the new state is kept");
        // A move that works: the state is at its place and nothing is left beside the slot.
        std::fs::write(d.join("again.s00"), b"new").unwrap();
        assert!(move_saved_state(&d.join("again.s00"), &dest));
        assert_eq!(std::fs::read(&dest).unwrap(), b"new");
    }

    #[test]
    fn file_source_rule_standalone_game_headers() {
        let d=TestDir::new("standalone-game-file-rule");let cfg=d.join("system.cfg");
        for (label,bytes) in crate::file_faults::faults(b"gamecube.hotkey_enable_button=mode\ngamecube.pocket_performance=battery\n") {
            let _=std::fs::remove_file(&cfg);if let Some(bytes)=bytes {std::fs::write(&cfg,bytes).unwrap();}
            let guide=hotkey_is_guide_at(&cfg,"gamecube",Path::new("Rule.iso"));let performance=chosen_performance_at(&cfg,"gamecube",Path::new("Rule.iso"));assert!(!performance.is_empty());if label=="valid" {assert!(guide);assert_eq!(performance,"battery");}
        }
        let playlist=d.join("Rule.m3u");
        for (label,bytes) in crate::file_faults::faults(b"# Reader disc list\nRule.iso\n") {
            let _=std::fs::remove_file(&playlist);if let Some(bytes)=bytes {std::fs::write(&playlist,bytes).unwrap();}
            let base=dolphin::state_base(&playlist);if label=="valid" {assert_eq!(base.as_deref(),Some("Rule.iso"));}
        }
        let rom=d.join("Rule.3ds");let mut ncch=vec![0;512];ncch[0x100..0x104].copy_from_slice(b"NCCH");ncch[0x118..0x120].copy_from_slice(&7u64.to_le_bytes());
        let mut ncsd=vec![0;512];ncsd[0x100..0x104].copy_from_slice(b"NCSD");ncsd[0x120..0x124].copy_from_slice(&1u32.to_le_bytes());ncsd.extend(&ncch);
        for seed in [ncch,ncsd] {
            for (label,bytes) in crate::file_faults::faults(&seed) {
                let _=std::fs::remove_file(&rom);if let Some(bytes)=bytes {std::fs::write(&rom,bytes).unwrap();}
                let id=azahar::title_id(&rom);if label=="valid" {assert_eq!(id,Some(7));}
            }
        }
    }

    #[test]
    fn a_skipped_resume_is_used_up_by_the_start_it_was_for_even_when_that_start_is_no_standalone_one() {
        let _session = SESSION_TESTS.lock().unwrap_or_else(|e| e.into_inner());
        let d = TestDir::new("skip-resume");
        let rom = d.join("Game.gba");
        std::fs::write(&rom, b"x").unwrap();
        skip_next_resume();
        assert!(!launch("gba", "pocket-core", "mgba", &rom, &d), "not an emulator of ours: returns early");
        assert!(!SKIP_RESUME.load(std::sync::atomic::Ordering::Relaxed), "the next game's resume isn't skipped");
    }

    const INI: &str =
        "[UI]\nConfirmShutdown = true\n\n\n[EmuCore]\nEnablePINE = false\nPINESlot = 28011\n\n[Pad1]\nCross = SDL-0/FaceSouth\nAnalog = SDL-0/Guide\n";

    /// The tests that change `SESSION` (a `launch` that returns early ends the session, `exited`, under another test) or
    /// the shelf's process-wide flags (`freeze_guard::take_kept_standalone`, `save_trouble`, `UNLOADED_FOR`).
    static SESSION_TESTS: Mutex<()> = Mutex::new(());

    fn session(id: u64) -> Session {
        Session {
            emu: Emu::Dolphin,
            system: "gamecube".into(),
            rom: PathBuf::from("/storage/roms/gamecube/Game.iso"),
            base: Some("Game.iso".into()),
            id,
        }
    }

    #[test]
    fn save_safety_ended_worker_cannot_hide_the_next_games_resume_progress() {
        let _session = SESSION_TESTS.lock().unwrap_or_else(|e| e.into_inner());
        *SESSION.lock().unwrap() = Some(session(8_100_002));
        RESUMING.store(8_100_002, std::sync::atomic::Ordering::Relaxed);
        finish_resume(8_100_001);
        let still_resuming = resuming();
        finish_resume(8_100_002);
        let finished = !resuming();
        *SESSION.lock().unwrap() = None;
        assert!(still_resuming, "an old launch must not dismiss the current game's progress");
        assert!(finished);
    }

    /// Dolphin and ARMSX2 behind the controller bridge get every hotkey of ours through it, on the buttons their profiles
    /// mean; a game without the bridge, and one started after it, never do.
    #[cfg(target_os = "linux")]
    #[test]
    fn hotkeys_of_a_bridged_game_go_through_its_bridge() {
        use crate::pad::Button;
        let _session = SESSION_TESTS.lock().unwrap_or_else(|e| e.into_inner());
        *SESSION.lock().unwrap() = Some(session(8_200_001));
        let (link, mut port) = crate::pad::chords::test_pair();
        port.ready();
        bridged_by(link);
        let (stop, stopped) = std::sync::mpsc::channel::<()>();
        let bridge = std::thread::spawn(move || {
            let mut most = Vec::new();
            let mut held = 0;
            while stopped.recv_timeout(Duration::from_millis(5)) == Err(std::sync::mpsc::RecvTimeoutError::Timeout) {
                match port.tick(crate::pad::chords::monotonic_ms()) {
                    Some(now) => held |= now,
                    None if held != 0 => most.push(std::mem::take(&mut held)),
                    None => {}
                }
            }
            most
        });
        // Save in slot 1: a step up, the save, a step down.
        assert!(dolphin::in_slot(1, dolphin::Action::Save, false));
        assert!(dolphin_toggle("Gamepad:Button:North"));
        assert!(press_chord(&["Gamepad:Button:Guide", "Gamepad:Button:West"]));
        *SESSION.lock().unwrap() = Some(session(8_200_002));
        assert_eq!(chord_through_bridge(&["Gamepad:Button:Select"]), None, "the next game has its own");
        *SESSION.lock().unwrap() = None;
        stop.send(()).unwrap();
        let bits = |b: &[Button]| b.iter().fold(0, |all, b| all | b.bit());
        let (l3, r3, select) = (Button::L3, Button::R3, Button::Select);
        assert_eq!(
            bridge.join().unwrap(),
            [bits(&[l3, r3, select, Button::Up]), bits(&[r3, select]), bits(&[l3, r3, select, Button::Down]), bits(&[l3, r3, select, Button::West]), bits(&[Button::Mode, Button::North])]
        );
        *BRIDGE.lock().unwrap() = None;
        // Every button the emulators' hotkeys and menus use has a place on the seat; a key of the keyboard has none.
        let mut used: Vec<&str> = [0u8, 8].iter().flat_map(|s| [dolphin::Action::Save, dolphin::Action::Load].map(|a| dolphin::chords(*s, a, dolphin::hotkey_name(true)))).flatten().flatten().collect();
        used.extend([dolphin::hotkey_name(false), "Gamepad:Button:South", "Gamepad:Button:East", "Gamepad:Button:West", "Gamepad:Button:North"]);
        assert!(used.iter().all(|b| pad_button(b).is_some()), "{used:?}");
        assert!(azahar::SAVE.iter().all(|b| pad_button(b).is_none()));
    }

    #[test]
    #[ignore = "timing tier: scripts/test-timing.sh (serial)"]
    fn timing_actions_take_turns_and_a_finished_games_worker_does_nothing() {
        let _session = SESSION_TESTS.lock().unwrap_or_else(|e| e.into_inner());
        // Save, Load and Quit each ran on a thread of their own at once (Dolphin's slot steps of
        // two saves landed both in slot 2), and a slow worker of a game that had ended acted on the next one.
        let a = session(1_000_001);
        *SESSION.lock().unwrap() = Some(a.clone());
        let first = turn(&a).expect("the running game's turn");
        assert!(bound_game_runs());
        let (tx, rx) = std::sync::mpsc::channel();
        let second = {
            let a = a.clone();
            std::thread::spawn(move || {
                let t = turn(&a);
                tx.send(t.is_some()).unwrap();
            })
        };
        assert!(rx.recv_timeout(Duration::from_millis(200)).is_err(), "the second action waits for the first");
        drop(first);
        assert_eq!(rx.recv_timeout(crate::testutil::timeout(Duration::from_secs(5))), Ok(true));
        second.join().unwrap();
        assert_eq!(BOUND.get(), None, "a turn given back unbinds the thread");

        // A worker of game A still holding its turn when A ends and B starts in the same emulator: its next chord or
        // PINE request is refused.
        let t = turn(&a).unwrap();
        *SESSION.lock().unwrap() = Some(session(1_000_002));
        assert!(!bound_game_runs());
        assert!(!chord(&["Gamepad:Button:South"]));
        assert_eq!(pine::call(pine::STATUS, &[]), None);
        drop(t);
        // And a worker of A that only now gets its turn does nothing at all.
        assert!(turn(&a).is_none());
        assert_eq!(BOUND.get(), None);
        *SESSION.lock().unwrap() = None;
    }

    #[test]
    fn quit_grace_outlasts_the_slowest_armsx2_quit() {
        // The main loop stops the game at QUIT_GRACE; before ARMSX2 has saved and closed, that loses the state.
        assert!(
            QUIT_GRACE >= ARMSX2_QUIT_WORST + LOAD_WAIT + Duration::from_secs(4),
            "QUIT_GRACE {QUIT_GRACE:?}, ARMSX2 may need {ARMSX2_QUIT_WORST:?}"
        );
    }

    #[test]
    fn ini_replaces_in_the_right_section() {
        let t = ini_set(INI, "EmuCore", "EnablePINE", Some("true"));
        assert!(t.contains("[EmuCore]\nEnablePINE = true\nPINESlot = 28011"));
        assert!(t.contains("ConfirmShutdown = true"));
    }

    #[test]
    fn armsx2_shows_no_toasts_over_the_game() {
        // GameDB's "Current Blending Accuracy is Basic. Recommended ... High" is posted on every ApplySettings (so on
        // every PINE SetSetting) and has no switch of its own; `OsdMessagesPos = None` drops all of ARMSX2's toasts.
        let t = defaults::ARMSX2_ENFORCED.iter().fold(INI.to_string(), |t, (s, k, v)| ini_set(&t, s, k, *v));
        assert!(t.contains("[EmuCore/GS]\nOsdMessagesPos = 0\n") || t.contains("\nOsdMessagesPos = 0\n"), "{t}");
        assert!(t.contains("EnablePINE = true"), "the PINE switch is still there");
    }

    #[test]
    fn armsx2_never_opens_its_desktop_setup_wizard_before_the_game() {
        let unfinished = "[UI]\nSetupWizardIncomplete = true\nConfirmShutdown = true\n";
        let t = defaults::ARMSX2_ENFORCED.iter().fold(unfinished.to_string(), |t, (s, k, v)| ini_set(&t, s, k, *v));
        assert!(t.contains("SetupWizardIncomplete = false") && !t.contains("SetupWizardIncomplete = true"), "{t}");
    }

    #[test]
    fn a_kids_game_has_no_emulator_shortcut_and_the_others_get_theirs_back() {
        let stock = "[GCPad1]\nButtons/Z = `Shoulder R`\nButtons/Hotkey = `Back`\nMain Stick/Up = `Axis 1-`\n";
        let closed = defaults::with_hotkey_for(stock, "Back", true);
        assert!(closed.contains("Buttons/Hotkey= (`Back` & (`Thumb L` | `Thumb R`))\n"), "{closed}");
        assert!(!closed.lines().any(|l| l.starts_with("Buttons/Hotkey =")), "the start scripts' sed would write over this: {closed}");
        assert_eq!(defaults::with_hotkey_for(&closed, "Back", true), closed, "at every start the same");
        assert_eq!(defaults::with_hotkey_for(&closed, "Back", false), stock);
        assert_eq!(defaults::with_hotkey_for(stock, "Back", false), stock);

        // Every chord of ours holds a stick click, or the mode would close them too.
        for (slot, action) in [(0, dolphin::Action::Save), (1, dolphin::Action::Load), (3, dolphin::Action::Save)] {
            for chord in dolphin::chords(slot, action, "Gamepad:Button:Select") {
                assert!(chord.iter().any(|b| b.contains("Stick") || b.contains("Thumb")), "{chord:?}");
            }
        }

        let ini = "[UI]\nA = 1\n\n[Hotkeys]\nLoadStateFromSlot = SDL-0/Guide & SDL-0/LeftShoulder\nOpenPauseMenu = SDL-0/Guide & SDL-0/FaceNorth\n\n[Pad]\nB = 2\n";
        let (without, lines) = defaults::without_hotkeys(ini);
        assert_eq!(lines.len(), 2);
        assert!(!without.contains("Guide") && without.contains("[Hotkeys]") && without.contains("B = 2"), "{without}");
        let back = defaults::with_hotkeys(&without, &(lines.join("\n") + "\n"));
        assert!(back.contains("OpenPauseMenu = SDL-0/Guide & SDL-0/FaceNorth") && back.contains("LoadStateFromSlot = SDL-0/Guide & SDL-0/LeftShoulder"), "{back}");

        assert_eq!(kids_keeps_moment("ps2", "armsx2", "armsx2-sa", Path::new("/g/a.chd")), Some(true));
        assert_eq!(kids_keeps_moment("gamecube", "dolphin", "dolphin-sa-gc", Path::new("/g/a.rvz")), Some(true));
        assert_eq!(kids_keeps_moment("gamecube", "dolphin", "dolphin-qt-gc", Path::new("/g/a.rvz")), None, "Qt has menus");
        assert_eq!(kids_keeps_moment("wii", "dolphin", "dolphin-sa-wii", Path::new("/g/a.wad")), Some(false), "a channel keeps no moment");
        assert_eq!(kids_keeps_moment("snes", "retroarch", "snes9x", Path::new("/g/a.sfc")), None);
        assert_eq!(kids_keeps_moment("ports", "ports", "", Path::new("/g/a.sh")), None);
    }

    #[test]
    fn wii_u_ps3_and_vita_are_guests_that_close_by_their_window() {
        use super::guest::{Guest, PLAN, WORST};
        assert_eq!(Guest::detect("wiiu", "cemu"), Some(Guest::Cemu));
        assert_eq!(Guest::detect("ps3", "rpcs3"), Some(Guest::Rpcs3));
        assert_eq!(Guest::detect("psvita", "vita3k"), Some(Guest::Vita3k));
        // ROCKNIX 20261201: Vita3K+ (`vita3kplus-sa`) is psvita's default, beside `vita3k-sa`; nothing else is taken.
        for comm in ["vita3k-sa", "vita3kplus-sa"] {
            assert!(process_name_matches(comm, Guest::Vita3k.process()), "{comm}");
            assert!(emulator_running_with(|name| process_name_matches(comm, name)), "{comm} is a running emulator");
        }
        for comm in ["Vita3K", "start_vita3k.sh", "runemu.sh"] {
            assert!(!process_name_matches(comm, Guest::Vita3k.process()), "{comm}");
        }
        assert_eq!(Guest::detect("psvita", "retroarch"), None);
        assert_eq!(Guest::detect("ps3", "retroarch"), None);
        assert_eq!(Guest::detect("wii", "dolphin"), None);
        assert_eq!(PLAN.first(), Some(&Step::CloseWindow), "the emulator's own close first");
        assert_eq!(PLAN.last(), Some(&Step::KillSame), "RPCS3's error-dialog process too");
        assert!(PLAN.iter().all(|s| *s != Step::SaveResume), "no states to write");
        assert!(WORST < GUEST_GRACE, "the main loop's backstop comes after the plan");
    }

    #[test]
    fn ports_are_guests_found_by_their_group() {
        assert_eq!(guest::Guest::detect("ports", "sh"), Some(guest::Guest::Port));
        assert_eq!(guest::Guest::detect("ports", "anything"), Some(guest::Guest::Port));
        assert!(PORT_WORST < GUEST_GRACE, "the main loop's backstop comes after the port's plan");
    }

    #[cfg(target_os = "linux")]
    #[test]
    #[ignore = "timing tier: scripts/test-timing.sh (serial)"]
    fn timing_port_quit_leaves_an_overlapping_launch_and_its_same_named_helpers_alive() {
        struct Port(std::process::Child);
        impl Drop for Port {
            fn drop(&mut self) {
                signal_port(&port_members(self.0.id() as i32), libc::SIGKILL);
                let _ = self.0.wait();
            }
        }
        let spawn = || {
            let mut cmd = std::process::Command::new("python3");
            cmd.args(["-c", "import os,signal,ctypes,time; child=os.fork(); os.setpgid(0,0) if child == 0 else None; ctypes.CDLL(None).prctl(15,b'gptokeyb',0,0,0); signal.signal(signal.SIGTERM,signal.SIG_IGN); time.sleep(60)"]);
            Port(spawn_port(&mut cmd).unwrap())
        };
        let (a, mut b) = (spawn(), spawn());
        let (ga, gb) = (a.0.id() as i32, b.0.id() as i32);
        let end = Instant::now() + crate::testutil::timeout(Duration::from_secs(5));
        while (port_members(ga).len() < 2 || port_members(gb).len() < 2) && Instant::now() < end {
            std::thread::sleep(Duration::from_millis(20));
        }
        assert_eq!(port_members(ga).len(), 2, "first script and helper in a separate group");
        let before = port_members(gb);
        assert_eq!(before.len(), 2, "overlapping launch and its helper");
        let started = Instant::now();
        quit_port(Some(ga));
        let quit_took = started.elapsed();
        // SIGKILL returning acknowledges delivery, not the kernel's completion.
        // Observe both processes becoming non-live before checking isolation.
        crate::testutil::clock::wait_for(|| port_members(ga).is_empty(), Duration::from_secs(5), "killed port session exited");
        assert!(quit_took < crate::testutil::timeout(PORT_WORST + Duration::from_secs(2)));
        assert!(b.0.try_wait().unwrap().is_none(), "the other launch survives");
        for p in before {
            assert_eq!(port_process(p.pid), Some(p), "the other launch's identically named helper survives");
        }
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_reused_pid_is_not_signalled_by_port_cleanup() {
        let me = port_process(std::process::id() as i32).unwrap();
        let stale = PortProcess { start: me.start.wrapping_add(1), ..me };
        signal_port(&[stale], libc::SIGKILL);
        assert_eq!(port_process(me.pid), Some(me));
    }

    #[test]
    #[ignore = "timing tier: scripts/test-timing.sh (serial)"]
    fn timing_a_port_that_is_gone_is_quit_at_once() {
        let started = Instant::now();
        quit_port(None);
        quit_port(Some(1));
        assert!(started.elapsed() < crate::testutil::timeout(Duration::from_secs(1)));
    }

    #[test]
    fn ini_adds_missing_keys_and_sections() {
        let t = ini_set(INI, "UI", "StartPaused", Some("false"));
        assert!(t.contains("[UI]\nConfirmShutdown = true\nStartPaused = false\n\n\n[EmuCore]"));
        let t = ini_set(INI, "Hotkeys", "X", Some("y"));
        assert!(t.ends_with("[Hotkeys]\nX = y\n"));
    }

    #[test]
    fn ini_removes_keys() {
        let t = ini_set(INI, "Pad1", "Analog", None);
        assert!(!t.contains("Analog"));
        assert!(t.contains("Cross = SDL-0/FaceSouth"));
        assert_eq!(ini_set(&t, "Pad1", "Analog", None), t);
    }

    #[test]
    fn system_defaults_never_override_the_player() {
        let cfg = "global.autosave=1\nps2.internal_resolution=3";
        let t = defaults::with_system_defaults(cfg, &[("ps2.internal_resolution", "2"), ("gamecube.vsync", "1")]);
        assert_eq!(t, "global.autosave=1\nps2.internal_resolution=3\ngamecube.vsync=1\n");
        assert_eq!(defaults::with_system_defaults(&t, &[("gamecube.vsync", "0")]), t);
    }

    #[test]
    fn dolphin_profiles_get_a_second_l_and_r() {
        let p = "[GCPad1]\nButtons/Z = `Shoulder R`\nTriggers/L = `Trigger L`\nTriggers/R = `Trigger R`\nTriggers/L-Analog = `Trigger L`\n";
        let t = defaults::with_extra_triggers(p, "Back");
        // One stick click: L or R. Both held (the slot steps) must be neither.
        assert!(t.contains("Triggers/L = `Trigger L` | (`Back` & `Thumb L` & !`Thumb R`)\n"), "{t}");
        assert!(t.contains("Triggers/R = `Trigger R` | (`Back` & `Thumb R` & !`Thumb L`)\n"), "{t}");
        assert!(t.contains("Triggers/L-Analog = `Trigger L`\n"));
        assert_eq!(defaults::with_extra_triggers(&t, "Back"), t);
        let g = defaults::with_extra_triggers(&t, "Guide");
        assert!(g.contains("Triggers/R = `Trigger R` | (`Guide` & `Thumb R` & !`Thumb L`)\n"));
        // Bindings written by earlier versions are replaced, not stacked.
        for old in [
            "Triggers/R = `Trigger R` | (`Misc 1` & `Thumb R`)\n",
            "Triggers/R = `Trigger R` | (`Back` & `Thumb R`)\n",
        ] {
            assert_eq!(
                defaults::with_extra_triggers(old, "Back"),
                "Triggers/R = `Trigger R` | (`Back` & `Thumb R` & !`Thumb L`)\n"
            );
        }
    }

    #[test]
    fn the_emulated_wiimote_does_not_see_our_chords() {
        // Every chord holds a stick click first; the stock Wii profiles bind neither, so while one is held
        // the Wiimote ignores Select (-), HOME and the D-pad our chords press.
        let p = "[Wiimote1]\nDevice = SDL/0/x\nButtons/A = `Button N`\nButtons/2 = `Button S`\nButtons/- = `Back`\nButtons/Home = `Guide`\nD-Pad/Up = `Pad W` | `Left X-`\nD-Pad/Right = `Pad N` | `Left Y+`\nClassic/Buttons/- = `Back`\nClassic/D-Pad/Down = `Pad S`\nRumble/Motor = Motor\n";
        let t = defaults::with_quiet_wiimote(p);
        let guard = " & !`Thumb L` & !`Thumb R`";
        assert!(t.contains(&format!("Buttons/- = (`Back`){guard}\n")), "{t}");
        assert!(t.contains(&format!("Buttons/Home = (`Guide`){guard}\n")));
        assert!(t.contains(&format!("D-Pad/Right = (`Pad N` | `Left Y+`){guard}\n")));
        assert!(t.contains(&format!("Classic/Buttons/- = (`Back`){guard}\n")));
        assert!(t.contains(&format!("Classic/D-Pad/Down = (`Pad S`){guard}\n")));
        // The face buttons of the setting hotkeys too (GC Y on the south profile is `Button N`).
        assert!(t.contains(&format!("Buttons/A = (`Button N`){guard}\n")), "{t}");
        // What our chords never press stays as it was.
        assert!(t.contains("Buttons/2 = `Button S`\n") && t.contains("D-Pad/Up = `Pad W` | `Left X-`\n") && t.contains("Device = SDL/0/x\n"));
        assert_eq!(defaults::with_quiet_wiimote(&t), t);
    }

    #[test]
    fn dolphin_chords_hold_a_stick_click_before_the_hotkey() {
        use dolphin::Action::*;
        let hk = dolphin::hotkey_name(false);
        assert_eq!(hk, "Gamepad:Button:Select");
        assert_eq!(dolphin::hotkey_name(true), "Gamepad:Button:Guide");
        let (l3, r3) = ("Gamepad:Button:LeftStick", "Gamepad:Button:RightStick");
        let (up, down) = ("Gamepad:Button:DPadUp", "Gamepad:Button:DPadDown");
        // Slot 0: one chord, R3 then HOTKEY (SendButtonChord presses in order and releases in reverse).
        assert_eq!(dolphin::chords(0, Save, hk), vec![vec![r3, hk]]);
        assert_eq!(dolphin::chords(0, Load, hk), vec![vec![l3, hk]]);
        // Slot 1: step up with both sticks held (neither L nor R), act, step back down.
        let step = |d| vec![l3, r3, hk, d];
        assert_eq!(dolphin::chords(1, Save, hk), vec![step(up), vec![r3, hk], step(down)]);
        assert_eq!(dolphin::chords(2, Load, hk), vec![step(up), step(up), vec![l3, hk], step(down), step(down)]);
    }

    #[test]
    fn hotkey_setting_is_read_like_rocknix_get_setting() {
        let cfg = "global.hotkey_enable_button=select\nwii.hotkey_enable_button=mode\nwii[\"Foo.wbfs\"].hotkey_enable_button=select\n";
        assert_eq!(rocknix_setting(cfg, "hotkey_enable_button", "wii", "Bar.iso"), Some("mode"));
        assert_eq!(rocknix_setting(cfg, "hotkey_enable_button", "wii", "Foo.wbfs"), Some("select"));
        assert_eq!(rocknix_setting(cfg, "hotkey_enable_button", "gamecube", "Bar.iso"), Some("select"));
        assert_eq!(
            rocknix_setting("gamecube.hotkey_enable_button=\n", "hotkey_enable_button", "gamecube", "x"),
            None
        );
        assert_eq!(rocknix_setting("", "hotkey_enable_button", "wii", "x"), None);
    }

    #[test]
    fn wii_and_3ds_are_first_class_too() {
        assert_eq!(Emu::detect("wii", "dolphin", "dolphin-sa-wii"), Some(Emu::Dolphin));
        assert_eq!(Emu::detect("wii", "dolphin", "dolphin-qt-wii"), None);
        assert_eq!(Emu::detect("3ds", "azahar", "azahar-sa"), Some(Emu::Azahar));
        // Experimental: no pause-menu Save/Load.
        assert_eq!(Emu::detect("wiiware", "dolphin", "dolphin-sa-wii"), None);
        assert_eq!(Emu::detect("wiiu", "cemu", "cemu-sa"), None, "Cemu and RPCS3 are guests without states (`guest`)");
        assert_eq!(Emu::detect("ps3", "rpcs3", "rpcs3-sa"), None);
        assert_eq!(Emu::detect("psvita", "vita3k", "vita3k-sa"), None);
        assert_eq!(Emu::detect("xbox", "xemu", "xemu-sa"), None);
        assert_eq!(Emu::detect("xbox", "hakux", "hakux"), Some(Emu::Hakux));
        assert_eq!(Emu::detect("ps2", "hakux", "hakux"), None, "only Xbox games");
        // Games whose state file name can't be told from the file stay without, too.
        assert!(Emu::Dolphin.handles(Path::new("/storage/roms/wii/Game.wbfs")));
        assert!(!Emu::Dolphin.handles(Path::new("/storage/roms/wii/Channel.wad")));
        assert!(Emu::Azahar.handles(Path::new("/storage/roms/3ds/BlockamokRemix.3dsx")));
        assert!(!Emu::Azahar.handles(Path::new("/storage/roms/3ds/Game.cia")));
        assert!(!Emu::Azahar.handles(Path::new("/storage/roms/3ds/Game.zcci")));
    }

    #[test]
    fn dolphin_state_names_follow_the_boot_type() {
        assert_eq!(
            state_base(Emu::Dolphin, Path::new("/storage/roms/wii/Game (EU).wbfs")).as_deref(),
            Some("Game (EU).wbfs")
        );
        // DOL and ELF homebrew: Dolphin's "ID-<name>" game id.
        assert_eq!(state_base(Emu::Dolphin, Path::new("/storage/roms/wii/boot.dol")).as_deref(), Some("ID-boot"));
        assert_eq!(state_base(Emu::Dolphin, Path::new("/storage/roms/wii/Channel.wad")), None);
        let wii = Session {
            emu: Emu::Dolphin,
            system: "wii".into(),
            rom: "/storage/roms/wii/boot.dol".into(),
            base: Some("ID-boot".into()),
            id: 1,
        };
        assert_eq!(wii.state_path(Target::Slot(1)).unwrap(), PathBuf::from("/storage/roms/savestates/wii/ID-boot.s01"));
    }

    #[test]
    fn a_cluster_left_on_performance_goes_back_to_the_systems_governor() {
        let d = scratch("governors");
        for (p, g) in [("policy0", "ondemand"), ("policy4", "performance"), ("policy7", "performance")] {
            let dir = d.join("sys/devices/system/cpu/cpufreq").join(p);
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(dir.join("scaling_governor"), format!("{g}\n")).unwrap();
        }
        let gov = |p: &str| std::fs::read_to_string(d.join("sys/devices/system/cpu/cpufreq").join(p).join("scaling_governor")).unwrap();
        // The player chose performance: left alone.
        assert_eq!(super::settle_governors_in(&d, "system.cpugovernor=performance\n"), 0);
        assert_eq!(gov("policy4").trim(), "performance");
        // Otherwise the system's governor (ondemand when the key is missing).
        assert_eq!(super::settle_governors_in(&d, "system.cpugovernor=schedutil\n"), 2);
        assert_eq!((gov("policy0").trim(), gov("policy4").trim(), gov("policy7").trim()), ("ondemand", "schedutil", "schedutil"));
        std::fs::write(d.join("sys/devices/system/cpu/cpufreq/policy7/scaling_governor"), "performance\n").unwrap();
        assert_eq!(super::settle_governors_in(&d, ""), 1);
        assert_eq!(gov("policy7").trim(), "ondemand");
    }

    #[test]
    fn pocket_core_active_after_ten_seconds_keeps_the_performance_governor() {
        let d = scratch("hosted-governor");
        let policy = d.join("sys/devices/system/cpu/cpufreq/policy0");
        std::fs::create_dir_all(&policy).unwrap();
        let gov = policy.join("scaling_governor");
        std::fs::write(&gov, "performance\n").unwrap();
        let live = ["pocket-core-logd", "pocket-core"];
        let mut elapsed = Duration::ZERO;
        // The cleanup's first poll is delayed until ten seconds after the previous game ended.
        // It must cancel, rather than overwrite the next hosted game's CPU lease.
        assert_eq!(settle_governors_after(&d, || elapsed += Duration::from_secs(10), || {
            emulator_running_with(|name| live.iter().any(|comm| process_name_matches(comm, name)))
        }), 0);
        assert_eq!(elapsed, Duration::from_secs(10));
        assert_eq!(std::fs::read_to_string(&gov).unwrap(), "performance\n");
        // A helper alone is not a game: abandoned performance still returns to the system default.
        assert_eq!(settle_governors_after(&d, || {}, || {
            emulator_running_with(|name| process_name_matches("pocket-core-logd", name))
        }), 1);
        assert_eq!(std::fs::read_to_string(&gov).unwrap(), "ondemand");
    }

    fn scratch(tag: &str) -> crate::testutil::TestDir {
        TestDir::new(&format!("standalone-{tag}"))
    }

    #[test]
    fn azahar_states_are_named_after_the_title_id() {
        let dir = scratch("tid");
        // NCCH (.cxi): magic at 0x100, program id at 0x118.
        let mut cxi = vec![0u8; 0x200];
        cxi[0x100..0x104].copy_from_slice(b"NCCH");
        cxi[0x118..0x120].copy_from_slice(&0x0004_0000_0012_3400u64.to_le_bytes());
        std::fs::write(dir.join("a.cxi"), &cxi).unwrap();
        assert_eq!(azahar::title_id(&dir.join("a.cxi")), Some(0x0004_0000_0012_3400));
        // NCSD (.3ds): partition 0 at the offset in 0x200 units at 0x120, its NCCH header there.
        let mut cci = vec![0u8; 0x400];
        cci[0x100..0x104].copy_from_slice(b"NCSD");
        cci[0x120..0x124].copy_from_slice(&1u32.to_le_bytes());
        cci[0x200..0x400].copy_from_slice(&cxi);
        std::fs::write(dir.join("b.3ds"), &cci).unwrap();
        assert_eq!(azahar::title_id(&dir.join("b.3ds")), Some(0x0004_0000_0012_3400));
        std::fs::write(dir.join("bad.3ds"), [0u8; 0x400]).unwrap();
        assert_eq!(azahar::title_id(&dir.join("bad.3ds")), None);
        // 3DSX and ELF have no program id: Azahar uses 0.
        assert_eq!(azahar::title_id(Path::new("/nonexistent/x.3dsx")), Some(0));
        assert_eq!(state_base(Emu::Azahar, &dir.join("b.3ds")).as_deref(), Some("0004000000123400"));
        let s = Session {
            emu: Emu::Azahar,
            system: "3ds".into(),
            rom: "/storage/roms/3ds/Blockamok.3dsx".into(),
            base: Some("0000000000000000".into()),
            id: 1,
        };
        // Save/Load: Azahar's quick slot (HOME+R1/L1); Quit/resume and "Before load": files of our own, named after the ROM.
        assert_eq!(s.state_path(Target::Slot(1)).unwrap(), PathBuf::from("/storage/roms/savestates/3ds/0000000000000000.00.cst"));
        assert_eq!(s.state_path(Target::Auto).unwrap(), PathBuf::from("/storage/roms/savestates/3ds/Blockamok.3dsx.auto.cst"));
        assert_eq!(s.state_path(Target::Undo).unwrap(), PathBuf::from("/storage/roms/savestates/3ds/Blockamok.3dsx.undo.cst"));
        assert_eq!(s.state_path(Target::Slot(2)), None, "one slot");
    }

    #[test]
    fn azahar_is_driven_by_its_own_keyboard_shortcuts() {
        // qt-config.ini: Quick Save = Alt+S, Quick Load = Alt+L (what ROCKNIX's HOME+R1/L1 send via gptokeyb).
        assert_eq!(azahar::SAVE, &["Keyboard:KeyLeftAlt", "Keyboard:KeyS"]);
        assert_eq!(azahar::LOAD, &["Keyboard:KeyLeftAlt", "Keyboard:KeyL"]);
        // Azahar reads `key\default=true` as "use the built-in default", so both lines are written.
        let ini = "[UI]\nconfirmClose=true\nconfirmClose\\default=true\nfullscreen=true\n[Utility]\nx=1\n";
        let t = azahar::qt_set(ini, "UI", "confirmClose", "false");
        assert_eq!(t, "[UI]\nconfirmClose=false\nconfirmClose\\default=false\nfullscreen=true\n[Utility]\nx=1\n");
        assert_eq!(azahar::qt_set(&t, "UI", "confirmClose", "false"), t);
        let t = azahar::qt_set(ini, "UI", "saveStateWarning", "false");
        assert!(
            t.starts_with(
                "[UI]\nconfirmClose=true\nconfirmClose\\default=true\nfullscreen=true\nsaveStateWarning=false\nsaveStateWarning\\default=false\n[Utility]"
            ),
            "{t}"
        );
    }

    #[test]
    fn azahar_game_window_is_the_one_with_a_title() {
        let idle = r#"{"nodes":[{"name":"pocket-ui","app_id":"pocket-ui","nodes":[]},{"name":"Azahar 2126.2","app_id":"org.azahar_emu.Azahar","nodes":[]}]}"#;
        let game = r#"{"nodes":[{"nodes":[{"name":"Azahar 2126.2 | Blockamok Remix","app_id":"org.azahar_emu.Azahar","nodes":[]}]}]}"#;
        assert!(!azahar::game_window(idle));
        assert!(azahar::game_window(game));
        assert!(!azahar::game_window("not json"));
        assert!(dolphin::has_window(r#"{"nodes":[{"name":"Dolphin 2409 | Metroid Prime","nodes":[]}]}"#));
        assert!(!dolphin::has_window(idle));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn dolphin_and_azahar_route_over_ipc_socket_without_swaymsg() {
        use crate::sway_ipc_server::{listen_atomic, serve_conn, ConnState, Criteria, IpcConn, IpcHandler};
        use crate::wm_contract::{tree_json, WindowRecord};
        use std::sync::{Arc, Mutex};

        static ENV_LOCK: Mutex<()> = Mutex::new(());
        let _lock = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());

        struct EnvGuard {
            prev_sock: Option<std::ffi::OsString>,
            prev_ipc: Option<std::ffi::OsString>,
        }
        impl Drop for EnvGuard {
            fn drop(&mut self) {
                match &self.prev_sock {
                    Some(v) => std::env::set_var("SWAYSOCK", v),
                    None => std::env::remove_var("SWAYSOCK"),
                }
                match &self.prev_ipc {
                    Some(v) => std::env::set_var("POCKETUI_SWAY_IPC", v),
                    None => std::env::remove_var("POCKETUI_SWAY_IPC"),
                }
            }
        }
        let _guard = EnvGuard {
            prev_sock: std::env::var_os("SWAYSOCK"),
            prev_ipc: std::env::var_os("POCKETUI_SWAY_IPC"),
        };

        struct State {
            windows: Vec<WindowRecord>,
            actions: Vec<(Option<Criteria>, String, Option<i32>)>,
            tree_peers: Vec<Option<i32>>,
        }
        struct FakeBridge(Arc<Mutex<State>>);
        impl IpcHandler for FakeBridge {
            fn version(&self) -> serde_json::Value {
                serde_json::json!({"major": 1, "minor": 10, "patch": 0, "human_readable": "fake"})
            }
            fn workspaces(&self) -> serde_json::Value {
                serde_json::json!([])
            }
            fn outputs(&self) -> serde_json::Value {
                serde_json::json!([])
            }
            fn tree(&self) -> serde_json::Value {
                let s = self.0.lock().unwrap();
                tree_json(&s.windows)
            }
            fn run_action(&mut self, criteria: Option<&Criteria>, action: &str, peer_pid: Option<i32>) -> bool {
                self.0.lock().unwrap().actions.push((criteria.cloned(), action.to_string(), peer_pid));
                true
            }
        }

        let dir = scratch("standalone-ipc");
        let sock = dir.join("sway.sock");
        let listener = listen_atomic(&sock).unwrap();
        let state = Arc::new(Mutex::new(State {
            windows: vec![
                WindowRecord {
                    id: 11,
                    app_id: None,
                    class: None,
                    name: "Dolphin 2409 | Luigi".into(),
                    pid: Some(4100),
                    focused: true,
                    visible: true,
                    floating: false,
                    output: Some("DSI-2".into()),
                },
                WindowRecord {
                    id: 12,
                    app_id: Some("org.azahar_emu.Azahar".into()),
                    class: None,
                    name: "Azahar 2126.2 | Mario".into(),
                    pid: Some(4200),
                    focused: false,
                    visible: true,
                    floating: false,
                    output: Some("DSI-2".into()),
                },
            ],
            actions: Vec::new(),
            tree_peers: Vec::new(),
        }));
        let state_bg = state.clone();
        let (stop_tx, stop_rx) = std::sync::mpsc::channel::<()>();
        let server = std::thread::spawn(move || {
            let mut handler = FakeBridge(state_bg.clone());
            let mut conns: Vec<IpcConn> = Vec::new();
            let deadline = std::time::Instant::now() + Duration::from_secs(5);
            while stop_rx.try_recv().is_err() && std::time::Instant::now() < deadline {
                while let Ok((stream, _)) = listener.accept() {
                    let conn = IpcConn::new(stream);
                    state_bg.lock().unwrap().tree_peers.push(conn.peer_pid());
                    conns.push(conn);
                }
                conns.retain_mut(|c| serve_conn(&mut handler, c) != ConnState::Closed);
                std::thread::sleep(Duration::from_millis(2));
            }
        });

        std::env::remove_var("POCKETUI_SWAY_IPC");
        std::env::set_var("SWAYSOCK", &sock);

        assert!(dolphin::window_open(), "Dolphin window_open must read compact GET_TREE directly over SWAYSOCK");
        assert!(azahar::game_running(), "Azahar game_running must read GET_TREE directly over SWAYSOCK");
        assert!(azahar::close_window(4200));
        assert!(azahar::close_windows(&[4200, 4201]));

        let _ = stop_tx.send(());
        server.join().unwrap();

        let my_pid = std::process::id() as i32;
        let s = state.lock().unwrap();
        assert!(!s.tree_peers.is_empty() && s.tree_peers.iter().all(|p| *p == Some(my_pid)), "all requests must come directly from this process, not a swaymsg subprocess: {:?}", s.tree_peers);
        assert_eq!(
            s.actions,
            vec![
                (Some(Criteria::Pid(4200)), "kill".into(), Some(my_pid)),
                (Some(Criteria::Pid(4200)), "kill".into(), Some(my_pid)),
                (Some(Criteria::Pid(4201)), "kill".into(), Some(my_pid)),
            ]
        );
    }

    #[test]
    fn dolphins_parked_slot_is_recovered_at_the_next_start_and_never_parked_over() {
        // `.s00` (a player's own state, A) parked as `.s00.pocket-ui` while our auto state B passes through;
        // pocket-ui ends in between. Only Azahar's quick slot was recovered at the next start, so the next transit
        // parked B over A's backup.
        let dir = scratch("dolphin-transit");
        let (transit, auto, undo) = (dir.join("Game.iso.s00"), dir.join("Game.iso.pocket-auto"), dir.join("Game.iso.pocket-undo"));
        std::fs::write(&transit, "PLAYER-A").unwrap();
        let backup = azahar::park(&transit).unwrap().expect("parked");
        std::fs::write(&transit, "AUTO-B").unwrap(); // Dolphin's save into the transit slot, then pocket-ui ends
        // A second park while that backup is there refuses rather than replacing it.
        assert!(azahar::park(&transit).is_err());
        assert_eq!(std::fs::read_to_string(&backup).unwrap(), "PLAYER-A");
        // The next start puts it back, keeping what was saved meanwhile as the auto state.
        let wii = Session {
            emu: Emu::Dolphin,
            system: "wii".into(),
            rom: "/storage/roms/wii/Game.iso".into(),
            base: Some("Game.iso".into()),
            id: 1,
        };
        assert_eq!(
            transit_of(&wii),
            Some((
                PathBuf::from("/storage/roms/savestates/wii/Game.iso.s00"),
                PathBuf::from("/storage/roms/savestates/wii/Game.iso.pocket-auto"),
                PathBuf::from("/storage/roms/savestates/wii/Game.iso.pocket-undo"),
                PathBuf::from("/storage/roms/savestates/wii/Game.iso.pocket-prev")
            ))
        );
        azahar::recover(&transit, &auto, &undo);
        assert_eq!(std::fs::read_to_string(&transit).unwrap(), "PLAYER-A");
        assert_eq!(std::fs::read_to_string(&auto).unwrap(), "AUTO-B");
        assert!(!backup.exists());
        // Interrupted while loading "Before load" (a hard link of it in the transit slot): the link goes, the file stays.
        std::fs::write(&undo, "UNDO").unwrap();
        let backup = azahar::park(&transit).unwrap();
        std::fs::hard_link(&undo, &transit).unwrap();
        assert!(backup.is_some());
        azahar::recover(&transit, &auto, &undo);
        assert_eq!(std::fs::read_to_string(&transit).unwrap(), "PLAYER-A");
        assert_eq!(std::fs::read_to_string(&undo).unwrap(), "UNDO");
        assert_eq!(std::fs::read_to_string(&auto).unwrap(), "AUTO-B", "the auto state is not replaced by the undo");
        // The same while loading Previous quit: its link is no new save either.
        let prev = transit.with_file_name("Game.iso.pocket-prev");
        std::fs::write(&prev, "PREV").unwrap();
        let backup = azahar::park(&transit).unwrap();
        std::fs::hard_link(&prev, &transit).unwrap();
        assert!(backup.is_some());
        azahar::recover_from(&transit, &auto, &[&undo, &prev]);
        assert_eq!(std::fs::read_to_string(&transit).unwrap(), "PLAYER-A");
        assert_eq!(std::fs::read_to_string(&prev).unwrap(), "PREV");
        assert_eq!(std::fs::read_to_string(&auto).unwrap(), "AUTO-B", "the Continue is not replaced by Previous quit");
    }

    #[test]
    fn azahar_quit_save_leaves_the_quick_slot_alone() {
        let dir = scratch("park");
        let (quick, auto) = (dir.join("0000000000000000.00.cst"), dir.join("Game.3dsx.auto.cst"));
        std::fs::write(&quick, "manual").unwrap();
        let backup = azahar::park(&quick).unwrap();
        assert!(backup.is_some() && !quick.exists());
        std::fs::write(&quick, "resume").unwrap(); // what Azahar's Quick Save writes meanwhile
        std::fs::rename(&quick, &auto).unwrap();
        azahar::unpark(&quick, backup);
        assert_eq!(std::fs::read_to_string(&quick).unwrap(), "manual");
        assert_eq!(std::fs::read_to_string(&auto).unwrap(), "resume");
        // Nothing to park: nothing restored.
        let empty = dir.join("1.00.cst");
        assert_eq!(azahar::park(&empty).unwrap(), None);
    }

    #[test]
    #[ignore = "known failure: copied Undo has no durable transit provenance; needs a separately reviewed file protocol"]
    fn save_safety_copied_undo_after_crash_must_not_replace_auto() {
        let d = TestDir::new("copied-undo-crash");
        let quick = d.join("quick" );
        let auto = d.join("auto");
        let undo = d.join("undo");
        std::fs::write(&quick, b"manual slot").unwrap();
        std::fs::write(&auto, b"latest quit").unwrap();
        std::fs::write(&undo, b"before load").unwrap();
        azahar::park(&quick).unwrap();
        // Same fallback as through_transit_load/azahar::load on a filesystem without hard links.
        std::fs::copy(&undo, &quick).unwrap();
        azahar::recover(&quick, &auto, &undo);
        assert_eq!(std::fs::read(&quick).unwrap(), b"manual slot");
        assert_eq!(std::fs::read(&auto).unwrap(), b"latest quit", "an interrupted Undo load is not a new quit moment");
    }

    /// A rename that puts a parked save state back can fail (the card turned read-only): the player is told on the
    /// shelf instead of the state silently staying aside (ANALYSE-2 §1.5).
    #[test]
    fn a_parked_state_that_cannot_go_back_is_told_on_the_shelf() {
        use std::os::unix::fs::PermissionsExt;
        if unsafe { libc::geteuid() } == 0 {
            eprintln!("SKIP: root renames in a read-only folder");
            return;
        }
        let _session = SESSION_TESTS.lock().unwrap_or_else(|e| e.into_inner());
        let _ = crate::save_trouble::take_state_not_back();
        let dir = scratch("unpark-fails");
        let slots = dir.join("states");
        std::fs::create_dir_all(&slots).unwrap();
        let (quick, auto, undo) = (slots.join("T.00.cst"), slots.join("G.auto.cst"), slots.join("G.undo.cst"));
        std::fs::write(&quick, "manual").unwrap();
        let backup = azahar::park(&quick).unwrap();
        let read_only = |on: bool| std::fs::set_permissions(&slots, std::fs::Permissions::from_mode(if on { 0o555 } else { 0o755 })).unwrap();
        read_only(true);
        azahar::unpark(&quick, backup.clone());
        let after_game = crate::save_trouble::take_state_not_back();
        let again = crate::save_trouble::take_state_not_back();
        // The next start's recover can't put it back either: told again.
        azahar::recover(&quick, &auto, &undo);
        let after_recover = crate::save_trouble::take_state_not_back();
        read_only(false);
        assert_eq!(after_game, Some(crate::save_trouble::STATE_NOT_BACK), "a silent failure is a lost slot to the player");
        assert_eq!(again, None, "said once");
        assert_eq!(std::fs::read_to_string(backup.as_ref().unwrap()).unwrap(), "manual", "kept beside the slot");
        assert_eq!(after_recover, Some(crate::save_trouble::STATE_NOT_BACK));
        // Once the card can be written again, it goes back without a word.
        azahar::recover(&quick, &auto, &undo);
        assert_eq!(std::fs::read_to_string(&quick).unwrap(), "manual");
        assert_eq!(crate::save_trouble::take_state_not_back(), None);
    }

    #[test]
    fn azahar_leftovers_of_an_interrupted_quit_or_resume_are_put_back() {
        let dir = scratch("recover");
        let (quick, auto) = (dir.join("T.00.cst"), dir.join("G.auto.cst"));
        let backup = PathBuf::from(format!("{}.pocket-ui", quick.display()));
        // Interrupted resume: the quick slot is a link to the resume state.
        std::fs::write(&auto, "resume").unwrap();
        std::fs::write(&backup, "manual").unwrap();
        std::fs::hard_link(&auto, &quick).unwrap();
        azahar::recover(&quick, &auto, &dir.join("G.undo.cst"));
        assert_eq!(std::fs::read_to_string(&quick).unwrap(), "manual");
        assert_eq!(std::fs::read_to_string(&auto).unwrap(), "resume");
        assert!(!backup.exists());
        // Interrupted Quit: the new resume state is still in the quick slot.
        std::fs::write(&backup, "manual").unwrap();
        std::fs::write(&quick, "newer resume").unwrap();
        azahar::recover(&quick, &auto, &dir.join("G.undo.cst"));
        assert_eq!(std::fs::read_to_string(&quick).unwrap(), "manual");
        assert_eq!(std::fs::read_to_string(&auto).unwrap(), "newer resume");
        // The Continue that save replaced is kept apart (it went for good before).
        let kept: Vec<_> = std::fs::read_dir(&*dir).unwrap().flatten().map(|e| e.path()).filter(|p| p.to_string_lossy().contains(".kept-")).collect();
        assert_eq!(kept.len(), 1, "{kept:?}");
        assert_eq!(std::fs::read_to_string(&kept[0]).unwrap(), "resume");
        // Interrupted resume on a card without hard links (exFAT): the slot holds a whole copy of the Continue. Same
        // bytes, not the same file: it is a load and goes; it is never renamed over the Continue.
        std::fs::write(&backup, "manual").unwrap();
        std::fs::write(&quick, "newer resume").unwrap();
        azahar::recover(&quick, &auto, &dir.join("G.undo.cst"));
        assert_eq!(std::fs::read_to_string(&quick).unwrap(), "manual");
        assert_eq!(std::fs::read_to_string(&auto).unwrap(), "newer resume");
        let kept_now = std::fs::read_dir(&*dir).unwrap().flatten().filter(|e| e.file_name().to_string_lossy().contains(".kept-")).count();
        assert_eq!(kept_now, 1, "a load's copy is no new save: nothing more to keep");
        // Nothing parked: nothing touched.
        azahar::recover(&quick, &auto, &dir.join("G.undo.cst"));
        assert_eq!(std::fs::read_to_string(&quick).unwrap(), "manual");
    }

    #[test]
    fn quit_saves_first_then_asks_then_forces() {
        use Step::*;
        for emu in [Emu::Armsx2, Emu::Dolphin, Emu::Azahar] {
            let plan = quit_plan(emu);
            assert_eq!(plan.first(), Some(&SaveResume), "{emu:?}");
            assert_eq!(plan.last(), Some(&Signal(libc::SIGKILL)), "{emu:?}");
            // SIGKILL only after a wait for the process to end by itself.
            assert!(matches!(plan[plan.len() - 2], Exit(_)), "{emu:?}");
            assert!(QUIT_GRACE >= quit_worst(emu) + Duration::from_secs(2), "{emu:?}: {:?}", quit_worst(emu));
        }
        // Quit without saving: the same shutdown and escalation, only the resume state is left out.
        for emu in [Emu::Armsx2, Emu::Dolphin, Emu::Azahar] {
            let plain: Vec<Step> = quit_steps(emu, false).collect();
            assert!(!plain.contains(&SaveResume), "{emu:?}");
            assert_eq!(plain, quit_plan(emu)[1..], "{emu:?}");
            assert_eq!(quit_steps(emu, true).collect::<Vec<_>>(), quit_plan(emu), "{emu:?}");
            assert_eq!(quit_worst_of(emu, false) + SAVE_WAIT, quit_worst(emu), "{emu:?}: closing starts without the save wait");
        }
        // ARMSX2: the first SIGTERM ends the VM, a second one the process.
        assert_eq!(
            quit_plan(Emu::Armsx2),
            &[
                SaveResume,
                Signal(libc::SIGTERM),
                VmDown(VM_SHUTDOWN_WAIT),
                Exit(EXIT_WAIT),
                Signal(libc::SIGTERM),
                Exit(KILL_WAIT),
                Signal(libc::SIGKILL)
            ]
        );
        assert_eq!(quit_worst(Emu::Armsx2), ARMSX2_QUIT_WORST);
        assert_eq!(
            quit_plan(Emu::Dolphin),
            &[SaveResume, Signal(libc::SIGTERM), Exit(KILL_WAIT), Signal(libc::SIGKILL)]
        );
        // Azahar: its window in front, then asked to close (Qt saves its config); covered, the close waited until SIGKILL
        // (20.7 s on the Mini V2, 06.11.2026). No SIGTERM: Azahar's SDL takes it over and does nothing with it.
        assert_eq!(quit_plan(Emu::Azahar), &[SaveResume, ShowGame, CloseWindow, Exit(AZAHAR_EXIT_WAIT), Signal(libc::SIGKILL)]);
        let show = quit_plan(Emu::Azahar).iter().position(|s| *s == ShowGame);
        assert!(show < quit_plan(Emu::Azahar).iter().position(|s| *s == CloseWindow), "in front before the close request");
        assert!(!quit_plan(Emu::Azahar).contains(&Signal(libc::SIGTERM)));
    }

    #[test]
    fn state_names_follow_each_emulator() {
        let rom = PathBuf::from("/storage/roms/gamecube/Mario Kart - Double Dash!! (USA).nkit.iso");
        let gc = Session {
            emu: Emu::Dolphin,
            system: "gamecube".into(),
            base: state_base(Emu::Dolphin, &rom),
            rom,
            id: 1,
        };
        // Slot 1 is Dolphin's slot 1 (.s01); the auto state is a file of ours, never one of the slots.
        assert_eq!(
            gc.state_path(Target::Slot(1)).unwrap(),
            PathBuf::from("/storage/roms/savestates/gamecube/Mario Kart - Double Dash!! (USA).nkit.iso.s01")
        );
        assert_eq!(
            gc.state_path(Target::Auto).unwrap(),
            PathBuf::from("/storage/roms/savestates/gamecube/Mario Kart - Double Dash!! (USA).nkit.iso.pocket-auto")
        );
        let ps2 = Session {
            emu: Emu::Armsx2,
            system: "ps2".into(),
            rom: "/x.chd".into(),
            base: None,
            id: 1,
        };
        assert_eq!(ps2.state_path(Target::Slot(1)), None);
        let ps2 = Session {
            base: Some("SLUS-21050 (12345678)".into()),
            ..ps2
        };
        assert_eq!(
            ps2.state_path(Target::Slot(1)).unwrap(),
            PathBuf::from("/storage/roms/savestates/ps2/SLUS-21050 (12345678).01.p2s")
        );
        // The autosave is slot 99 and "Before load" 98: the player's slots 0 to 10 are never touched by them.
        assert_eq!(ps2.state_path(Target::Auto).unwrap(), PathBuf::from("/storage/roms/savestates/ps2/SLUS-21050 (12345678).99.p2s"));
        assert_eq!(ps2.state_path(Target::Undo).unwrap(), PathBuf::from("/storage/roms/savestates/ps2/SLUS-21050 (12345678).98.p2s"));
        assert_eq!([Target::Slot(1), Target::Slot(8), Target::Auto, Target::Undo].map(armsx2_slot), [1, 8, 99, 98]);
    }

    #[test]
    fn no_state_the_menu_writes_lands_in_a_manual_slot_but_save_itself() {
        // Auto (Quit, sleep) and Before load (Load) have places of their own in every emulator, so a Save to slot N
        // is the only thing that ever writes slot N.
        let rom = PathBuf::from("/storage/roms/gamecube/Game.iso");
        let sessions = [
            Session { emu: Emu::Armsx2, system: "ps2".into(), rom: "/x.chd".into(), base: Some("SLUS-1 (AB)".into()), id: 1 },
            Session { emu: Emu::Dolphin, system: "gamecube".into(), base: state_base(Emu::Dolphin, &rom), rom, id: 1 },
            Session { emu: Emu::Azahar, system: "3ds".into(), rom: "/storage/roms/3ds/G.3dsx".into(), base: Some("0000000000000000".into()), id: 1 },
        ];
        for s in &sessions {
            let st = s.states().unwrap();
            let manual: Vec<PathBuf> = st.save_targets().into_iter().filter_map(|t| s.state_path(t)).collect();
            assert!(!manual.is_empty());
            for t in [Target::Auto, Target::Undo] {
                let p = s.state_path(t).unwrap();
                assert!(!manual.contains(&p), "{:?}: {t:?} is {p:?}, a manual slot", s.emu);
            }
        }
        // Dolphin's hotkey start slot (.s00) is not one of the eight either: states only pass through it.
        let gc = sessions[1].states().unwrap();
        assert!(!gc.slots.contains(&StateSet::dolphin_transit("gamecube", sessions[1].base.as_deref().unwrap())));
        assert_eq!(gc.slots.len(), 8);
    }

    #[test]
    fn armsx2_moves_its_old_auto_state_out_of_slot_0_only_when_pocket_ui_wrote_it() {
        let dir = scratch("armsx2-migrate");
        let f = |n: &str| dir.join(format!("SLUS-1 (AB).{n}.p2s"));
        // A player's own slot 0 (no preview): stays, and no auto state appears.
        std::fs::write(f("00"), b"player").unwrap();
        migrate_armsx2_in(&dir, "SLUS-1 (AB)");
        assert_eq!(std::fs::read(f("00")).unwrap(), b"player");
        assert!(!f("99").exists());
        // pocket-ui's (with the preview it writes): moves with its preview, byte for byte.
        std::fs::write(f("00"), b"auto").unwrap();
        std::fs::write(crate::slots::preview_path(&f("00")), b"png").unwrap();
        std::fs::write(f("01"), b"manual 1").unwrap();
        migrate_armsx2_in(&dir, "SLUS-1 (AB)");
        assert_eq!(std::fs::read(f("99")).unwrap(), b"auto");
        assert_eq!(std::fs::read(crate::slots::preview_path(&f("99"))).unwrap(), b"png");
        assert!(!f("00").exists());
        assert_eq!(std::fs::read(f("01")).unwrap(), b"manual 1", "manual slots are not touched");
        // A new auto state is never replaced by an old one.
        std::fs::write(f("00"), b"old").unwrap();
        std::fs::write(crate::slots::preview_path(&f("00")), b"png").unwrap();
        migrate_armsx2_in(&dir, "SLUS-1 (AB)");
        assert_eq!(std::fs::read(f("99")).unwrap(), b"auto");
        assert_eq!(std::fs::read(f("00")).unwrap(), b"old");
    }

    #[test]
    fn dolphin_moves_its_old_states_once_and_never_overwrites() {
        let dir = scratch("dolphin-migrate");
        let marker = dir.join("marker");
        let f = |sfx: &str| dir.join(format!("Game.iso{sfx}"));
        let png = crate::slots::preview_path;
        // Before: Save wrote .s00, Quit wrote .s01 (both with previews).
        std::fs::write(f(".s00"), b"old save").unwrap();
        std::fs::write(png(&f(".s00")), b"p0").unwrap();
        std::fs::write(f(".s01"), b"old auto").unwrap();
        std::fs::write(png(&f(".s01")), b"p1").unwrap();
        std::fs::write(f(".s02"), b"manual 2").unwrap();
        migrate_dolphin_in(&dir, "Game.iso", &marker);
        assert_eq!(std::fs::read(f(".pocket-auto")).unwrap(), b"old auto", "the resume state is kept");
        assert_eq!(std::fs::read(png(&f(".pocket-auto"))).unwrap(), b"p1");
        assert_eq!(std::fs::read(f(".s01")).unwrap(), b"old save", "the old Save is slot 1 now");
        assert_eq!(std::fs::read(png(&f(".s01"))).unwrap(), b"p0");
        assert!(!f(".s00").exists());
        assert_eq!(std::fs::read(f(".s02")).unwrap(), b"manual 2");
        // Once: a later .s00 (a way through) and a new slot 1 are left alone.
        std::fs::write(f(".s00"), b"in transit").unwrap();
        migrate_dolphin_in(&dir, "Game.iso", &marker);
        assert_eq!(std::fs::read(f(".s00")).unwrap(), b"in transit");
        assert_eq!(std::fs::read(f(".s01")).unwrap(), b"old save");
        // A slot 1 without a preview is a player's (Dolphin writes none): it is not the auto state, and .s00 doesn't land on it.
        let dir2 = scratch("dolphin-migrate-player");
        let g = |sfx: &str| dir2.join(format!("G.iso{sfx}"));
        std::fs::write(g(".s00"), b"old save").unwrap();
        std::fs::write(g(".s01"), b"player's slot 1").unwrap();
        migrate_dolphin_in(&dir2, "G.iso", &dir2.join("marker"));
        assert!(!g(".pocket-auto").exists());
        assert_eq!(std::fs::read(g(".s01")).unwrap(), b"player's slot 1");
        assert_eq!(std::fs::read(g(".s00")).unwrap(), b"old save", "nothing is lost");
    }

    #[test]
    fn only_tested_emulators_are_handled() {
        assert_eq!(Emu::detect("ps2", "armsx2", "armsx2-sa"), Some(Emu::Armsx2));
        assert_eq!(Emu::detect("ps2", "aethersx2", "aethersx2-sa"), None);
        assert_eq!(Emu::detect("gamecube", "dolphin", "dolphin-sa-gc"), Some(Emu::Dolphin));
        assert_eq!(Emu::detect("gamecube", "dolphin", "dolphin-qt-gc"), None);
    }

    #[cfg(target_os = "linux")]
    #[test]
    #[ignore = "timing tier: scripts/test-timing.sh (serial)"]
    fn timing_a_header_peek_is_not_taken_for_the_state_load() {
        use std::io::Read;
        let dir = scratch("opened");
        let path = dir.join("T.00.cst");
        std::fs::write(&path, vec![7u8; 1 << 16]).unwrap();
        let watch = azahar::opened::Watch::new(&path).unwrap();
        let (peeked, peeks_done) = std::sync::mpsc::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel();
        let reader = {
            let path = path.clone();
            std::thread::spawn(move || {
                // Azahar lists the slots first (header reads), then loads: the file stays open meanwhile. The reads are
                // over before pocket-ui looks (it is busy with its own frame), so their open/close pairs are there as
                // events and cancel out instead of being timed one by one: a peek lasts microseconds, but a thread
                // paused by a loaded machine must not look like a load (a gate saw exactly that, 2026-10-28).
                for _ in 0..3 {
                    let mut head = [0u8; 256];
                    std::fs::File::open(&path).unwrap().read_exact(&mut head).unwrap();

                }
                let mut f = std::fs::File::open(&path).unwrap();
                let started = Instant::now();
                peeked.send(()).unwrap();
                release_rx.recv_timeout(crate::testutil::timeout(Duration::from_secs(5))).unwrap();
                let _ = f.read_to_end(&mut Vec::new());
                started
            })
        };
        peeks_done.recv().unwrap();
        assert_eq!(watch.outcome(Duration::from_millis(25), Duration::from_secs(3)), Opened::Held);
        let seen = Instant::now();
        release_tx.send(()).unwrap();
        let load_started = reader.join().unwrap();
        // Recognised during the load, not at one of the header reads before it.
        assert!(seen >= load_started, "taken for a header read");
        // Nobody opens it: no load.
        let quiet = azahar::opened::Watch::new(&path).unwrap();
        assert_eq!(quiet.outcome(Duration::from_millis(25), Duration::from_millis(300)), Opened::Never);
        // Only a header read (Dolphin turning down a state of another game or version): opened, never read whole.
        let peek = azahar::opened::Watch::new(&path).unwrap();
        let mut head = [0u8; 16];
        std::fs::File::open(&path).unwrap().read_exact(&mut head).unwrap();
        assert_eq!(peek.outcome(Duration::from_millis(25), Duration::from_millis(300)), Opened::Brief);
    }

    // ---- Wii: what the emulated Wiimote sees of our chords

    /// The name Dolphin gives an InputPlumber button (evdev; West and North cross over, measured on the device).
    fn dolphin_input(button: &str) -> &'static str {
        match button {
            "Gamepad:Button:LeftStick" => "Thumb L",
            "Gamepad:Button:RightStick" => "Thumb R",
            "Gamepad:Button:Select" => "Back",
            "Gamepad:Button:Guide" => "Guide",
            "Gamepad:Button:DPadUp" => "Pad N",
            "Gamepad:Button:DPadDown" => "Pad S",
            "Gamepad:Button:South" => "Button S",
            "Gamepad:Button:East" => "Button E",
            "Gamepad:Button:West" => "Button N",
            "Gamepad:Button:North" => "Button W",
            other => panic!("unknown button {other}"),
        }
    }

    /// Dolphin's control expressions as the stock profiles use them: `` `Input` ``, `!`, `&`, `|`, parentheses.
    /// Inputs not in `held` (axes included) are off.
    fn eval(expr: &str, held: &[&str]) -> bool {
        fn or(t: &mut &str, held: &[&str]) -> bool {
            let mut v = and(t, held);
            while let Some(rest) = t.trim_start().strip_prefix('|') {
                *t = rest;
                v |= and(t, held);
            }
            v
        }
        fn and(t: &mut &str, held: &[&str]) -> bool {
            let mut v = not(t, held);
            while let Some(rest) = t.trim_start().strip_prefix('&') {
                *t = rest;
                v &= not(t, held);
            }
            v
        }
        fn not(t: &mut &str, held: &[&str]) -> bool {
            *t = t.trim_start();
            if let Some(rest) = t.strip_prefix('!') {
                *t = rest;
                return !not(t, held);
            }
            if let Some(rest) = t.strip_prefix('(') {
                *t = rest;
                let v = or(t, held);
                *t = t.trim_start().strip_prefix(')').expect("closing parenthesis");
                return v;
            }
            let rest = t.strip_prefix('`').expect("an input in backticks");
            let end = rest.find('`').expect("closing backtick");
            let name = &rest[..end];
            *t = &rest[end + 1..];
            held.contains(&name)
        }
        let mut t = expr;
        let v = or(&mut t, held);
        assert!(t.trim().is_empty(), "left over in {expr:?}: {t:?}");
        v
    }

    /// Every chord pocket-ui sends to Dolphin in a Wii game: save and load on every slot it uses (0, which carries
    /// Auto and Before load, and the player's 1 to 8), and the three setting hotkeys with the buttons of the GC
    /// profile start_dolphin_wii.sh copies.
    fn wii_chords(hk: &'static str) -> Vec<Vec<&'static str>> {
        use dolphin::Action::*;
        let gc = include_str!("fixtures/dolphin-gcpad-south.ini");
        let mut v = Vec::new();
        for slot in 0..=8u8 {
            for action in [Save, Load] {
                v.extend(dolphin::chords(slot, action, hk));
            }
        }
        for gc_button in ["Y", "X", "B"] {
            let button = crate::emu_settings::profile_button(gc, gc_button).expect("the stock profile binds it");
            v.push(dolphin::toggle(button, hk));
        }
        v
    }

    /// What is held after each step of a chord: pressed in order, released in reverse.
    fn chord_steps(chord: &[&str]) -> Vec<Vec<&'static str>> {
        let names: Vec<&'static str> = chord.iter().map(|b| dolphin_input(b)).collect();
        let mut steps: Vec<Vec<&'static str>> = (1..=names.len()).map(|n| names[..n].to_vec()).collect();
        steps.extend((0..names.len()).rev().map(|n| names[..n].to_vec()));
        steps
    }

    #[test]
    fn no_chord_of_ours_presses_a_wiimote_button() {
        let profiles = [
            ("classic", include_str!("fixtures/dolphin-wii-classic.ini")),
            ("hremote", include_str!("fixtures/dolphin-wii-hremote.ini")),
            ("nunchuck", include_str!("fixtures/dolphin-wii-nunchuck.ini")),
            ("vremote", include_str!("fixtures/dolphin-wii-vremote.ini")),
        ];
        for (name, stock) in profiles {
            let quiet = defaults::with_quiet_wiimote(stock);
            assert_eq!(defaults::with_quiet_wiimote(&quiet), quiet, "{name}: a second start changes nothing");
            let bindings: Vec<(&str, &str)> = quiet
                .lines()
                .filter_map(|l| l.split_once('='))
                .map(|(k, v)| (k.trim(), v.trim()))
                .filter(|(_, v)| v.contains('`'))
                .collect();
            for hk in [dolphin::hotkey_name(false), dolphin::hotkey_name(true)] {
                for chord in wii_chords(hk) {
                    for held in chord_steps(&chord) {
                        for (key, expr) in &bindings {
                            assert!(!eval(expr, &held), "{name}: {key} = {expr} is pressed by {chord:?} while {held:?} are held");
                        }
                    }
                }
            }
            // The game itself still works: every button the profile binds still presses its Wiimote button.
            for (key, expr) in quiet.lines().filter_map(|l| l.split_once('=')).map(|(k, v)| (k.trim(), v.trim())) {
                let Some(input) = stock
                    .lines()
                    .find_map(|l| l.split_once('=').filter(|(k, _)| k.trim() == key))
                    .and_then(|(_, v)| v.split('`').nth(1))
                else {
                    continue;
                };
                assert!(eval(expr, &[input]), "{name}: {key} no longer answers to {input}");
            }
        }
    }

    #[test]
    fn setting_hotkeys_hold_both_stick_clicks_first() {
        // Like the slot steps: with both clicks held the profiles' extra L/R bindings stay off.
        let c = dolphin::toggle("Gamepad:Button:North", dolphin::hotkey_name(true));
        assert_eq!(c, ["Gamepad:Button:LeftStick", "Gamepad:Button:RightStick", "Gamepad:Button:Guide", "Gamepad:Button:North"]);
        let p = defaults::with_extra_triggers("Triggers/L = `Trigger L`\nTriggers/R = `Trigger R`\n", "Guide");
        assert!(p.contains("(`Guide` & `Thumb L` & !`Thumb R`)") && p.contains("(`Guide` & `Thumb R` & !`Thumb L`)"));
    }

    fn xbox_session() -> Session {
        Session {
            emu: Emu::Hakux,
            system: "xbox".into(),
            rom: PathBuf::from("/storage/roms/xbox/Jade Empire (USA).iso"),
            base: state_base(Emu::Hakux, Path::new("/storage/roms/xbox/Jade Empire (USA).iso")),
            id: 7,
        }
    }

    #[test]
    fn only_hakux_brings_the_game_window_forward_before_quitting() {
        // `Step::RaQuit` is what shows the game's window (control::show_game) before RetroArch's QUIT; no other guest's plan has it.
        for emu in [Emu::Armsx2, Emu::Dolphin, Emu::Azahar] {
            assert!(!quit_plan(emu).contains(&Step::RaQuit), "{emu:?}");
        }
        assert_eq!(quit_plan(Emu::Hakux).iter().filter(|s| **s == Step::RaQuit).count(), 1);
    }

    #[test]
    fn hakux_quits_with_retroarchs_own_command_then_signals_then_the_group() {
        use Step::*;
        let plan = quit_plan(Emu::Hakux);
        let at = |s: Step| plan.iter().position(|p| *p == s).unwrap();
        assert_eq!(plan.first(), Some(&SaveResume));
        assert!(at(RaQuit) < at(Signal(libc::SIGTERM)), "RetroArch's QUIT before any signal");
        assert_eq!(plan.last(), Some(&KillGroup), "the process group is the last resort");
        assert!(matches!(plan[plan.len() - 2], Exit(_)), "a wait before the group goes");
        // With save states the main loop waits for the whole Xbox save; without them (no state to write) the usual grace.
        assert!(XBOX_STATES_GRACE >= quit_worst(Emu::Hakux) + XBOX_SAVE_WAIT + Duration::from_secs(2), "a Save or load ahead, then the Quit's own: {:?}", quit_worst(Emu::Hakux));
        assert!(QUIT_GRACE >= quit_worst_of(Emu::Hakux, false) + Duration::from_secs(2), "{:?}", quit_worst_of(Emu::Hakux, false));
        assert_eq!(Emu::Hakux.process(), "retroarch");
    }

    #[test]
    fn hakux_offers_save_and_load_only_when_the_core_has_states() {
        let s = xbox_session();
        assert_eq!(s.base.as_deref(), Some("Jade Empire (USA)"), "RetroArch names states after the content without its extension");
        // Save states off (the default, `hakux::states_for`): no states, and the menu says why.
        assert!(s.states_with(false).is_none());
        let line = Some(crate::hakux::NO_STATES);
        assert_eq!(crate::pause_saves::Saves::of(crate::quit::Saver::Standalone, false, line), crate::pause_saves::Saves::InGame(crate::hakux::NO_STATES));
        // Turned on for a core that has them: Save, Load and the auto state of Quit appear without another change.
        let st = s.states_with(true).expect("states with a core that has them");
        assert_eq!(st.slot_count(), 8);
        assert_eq!(st.target_path(Target::Slot(1)), Some(Path::new("/storage/roms/savestates/xbox/Jade Empire (USA).state1")));
        assert_eq!(st.target_path(Target::Auto), Some(Path::new("/storage/roms/savestates/xbox/Jade Empire (USA).state.auto")));
        assert_eq!(st.target_path(Target::Undo), Some(Path::new("/storage/roms/savestates/xbox/Jade Empire (USA).state98")));
        assert_eq!(crate::pause_saves::Saves::of(crate::quit::Saver::Standalone, true, line), crate::pause_saves::Saves::Slots);
        assert_eq!((hakux_slot(Target::Auto), hakux_slot(Target::Undo), hakux_slot(Target::Slot(3))), (-1, 98, 3));
    }

    /// A fake RetroArch for `hakux_save_in`: after `after`, it appends `line` to the log and writes `bytes` to `transit` in
    /// two parts with the file held open between them for longer than two of the save's looks (as RetroArch's task
    /// writing 250 MiB does); `writer` = this process, so only the closed file may pass.
    fn fake_xbox_save(transit: PathBuf, bytes: Vec<u8>, log: PathBuf, line: &'static str, after: Duration) -> impl FnOnce() -> bool {
        move || {
            std::thread::spawn(move || {
                use std::io::Write;
                std::thread::sleep(after);
                let mut l = std::fs::OpenOptions::new().append(true).open(&log).unwrap();
                l.write_all(line.as_bytes()).unwrap();
                if !bytes.is_empty() {
                    let mut f = std::fs::File::create(&transit).unwrap();
                    f.write_all(&bytes[..bytes.len() / 2]).unwrap();
                    std::thread::sleep(Duration::from_millis(900));
                    f.write_all(&bytes[bytes.len() / 2..]).unwrap();
                }
            });
            true
        }
    }

    fn me() -> Option<i32> {
        Some(std::process::id() as i32)
    }

    fn xbox_state(files: u32, mem_len: u32) -> Vec<u8> {
        let mut v = b"RASTATE\x01MEM ".to_vec();
        v.extend_from_slice(&mem_len.to_le_bytes());
        let mut mem = b"HXLR".to_vec();
        mem.extend_from_slice(&1u32.to_le_bytes());
        mem.extend_from_slice(&u64::from(mem_len - 16).to_le_bytes());
        mem.extend_from_slice(&files.to_le_bytes());
        mem.resize(mem_len as usize, 7);
        v.extend_from_slice(&mem);
        v.resize(16 + (mem_len as usize).div_ceil(8) * 8, 0);
        v.extend_from_slice(b"END \0\0\0\0");
        v
    }

    /// An Xbox save reaches its name only by a rename once the core said it saved and the file checks out (RetroArch writes
    /// in place: a cut write would otherwise destroy the Continue). A save that takes longer than the others' `SAVE_WAIT`
    /// is kept; a refusal, a cut file or no word in time leave the Continue as it was and keep the transit file aside.
    #[test]
    fn an_xbox_state_replaces_the_continue_only_when_whole_and_confirmed() {
        let d = crate::testutil::TestDir::new("hakux-transit");
        std::fs::create_dir_all(&*d).unwrap();
        let log = d.join("pocket-ui.log");
        std::fs::write(&log, "").unwrap();
        let base = "Jade Empire (USA)";
        let slot = crate::hakux::TRANSIT_SLOTS[0];
        let auto = crate::hakux::state_file(&d, base, crate::hakux::AUTO_SLOT);
        let transit = crate::hakux::state_file(&d, base, slot);
        let old = b"the Continue before".to_vec();
        std::fs::write(&auto, &old).unwrap();
        let aside = || std::fs::read_dir(&*d).unwrap().flatten().filter(|e| e.file_name().to_string_lossy().contains(".failed-")).count();
        const DONE: &str = "hakuX-lr: save state: 1.0 MiB of 1.0, in 9000 ms\n";
        let mark = || crate::hakux::CoreLog::mark_at(&log);

        // Refused by the core: nothing written, the Continue stays.
        let refuse = fake_xbox_save(transit.clone(), Vec::new(), log.clone(), "hakuX-lr: Save state: refused, the console's network is or was on for this content\n", Duration::from_millis(100));
        assert_eq!(hakux_save_in(base, &auto, slot, mark(), refuse, Duration::from_secs(5), me()), XboxEnd::Failed);
        assert_eq!(std::fs::read(&auto).unwrap(), old);

        // The core said done, but the file is cut short: set aside, never renamed over the Continue.
        let mut cut = xbox_state(2, 4096);
        cut.truncate(3000);
        let cut_save = fake_xbox_save(transit.clone(), cut, log.clone(), DONE, Duration::from_millis(100));
        assert_eq!(hakux_save_in(base, &auto, slot, mark(), cut_save, Duration::from_secs(5), me()), XboxEnd::Failed);
        assert_eq!(std::fs::read(&auto).unwrap(), old);
        assert!(!transit.exists());
        assert_eq!(aside(), 1, "the unfinished file is kept apart, not deleted");

        // No word from the core in time: the Continue stays.
        let silent = fake_xbox_save(transit.clone(), Vec::new(), log.clone(), "hakuX-lr-native: busy\n", Duration::from_millis(100));
        assert_eq!(hakux_save_in(base, &auto, slot, mark(), silent, Duration::from_millis(800), me()), XboxEnd::Silent, "no word: the session asks for no more states");
        assert_eq!(std::fs::read(&auto).unwrap(), old);

        // A whole state the core confirmed, slower than every other emulator's SAVE_WAIT would allow in a real run (here
        // scaled down), held open while it is written: renamed over the Continue once closed, no transit left.
        let whole = xbox_state(3, 8192);
        let save = fake_xbox_save(transit.clone(), whole.clone(), log.clone(), DONE, Duration::from_millis(300));
        assert_eq!(hakux_save_in(base, &auto, slot, mark(), save, Duration::from_secs(10), me()), XboxEnd::Done);
        // Without the log to read, nothing is asked for: only the core's word confirms a state.
        let never = || -> bool { panic!("asked without a log") };
        assert_eq!(hakux_save_in(base, &auto, slot, crate::hakux::CoreLog::mark_at(&d.join("none.log")), never, Duration::from_secs(1), me()), XboxEnd::Failed);
        assert_eq!(std::fs::read(&auto).unwrap(), whole);
        assert!(!transit.exists());
        assert!(XBOX_SAVE_WAIT > SAVE_WAIT * 5, "an Xbox state gets far longer than the others");
    }

    /// A save that ran out of time can still be written by RetroArch later: the next save goes through the other transit
    /// slot, so that late file never passes for it, and it is set aside (kept) at the save after.
    #[test]
    fn a_late_earlier_xbox_save_never_passes_for_the_next_one() {
        let d = crate::testutil::TestDir::new("hakux-late");
        std::fs::create_dir_all(&*d).unwrap();
        let log = d.join("pocket-ui.log");
        std::fs::write(&log, "").unwrap();
        let base = "Halo (USA)";
        let [first, second] = crate::hakux::TRANSIT_SLOTS;
        assert_ne!(first, second);
        let slot1 = crate::hakux::state_file(&d, base, 1);
        std::fs::write(&slot1, b"slot 1 before").unwrap();
        // The earlier save (first slot) lands late, while the next one (second slot) waits: its own file never comes.
        let late = fake_xbox_save(crate::hakux::state_file(&d, base, first), xbox_state(2, 2048), log.clone(), "hakuX-lr: save state: 1.0 MiB of 1.0, in 9000 ms\n", Duration::from_millis(100));
        assert_ne!(hakux_save_in(base, &slot1, second, crate::hakux::CoreLog::mark_at(&log), late, Duration::from_millis(2500), me()), XboxEnd::Done);
        assert_eq!(std::fs::read(&slot1).unwrap(), b"slot 1 before");
        // The save after that sets the late file aside first (kept) and works.
        let next = fake_xbox_save(crate::hakux::state_file(&d, base, first), xbox_state(3, 4096), log.clone(), "hakuX-lr: save state: 2.0 MiB of 2.0, in 9000 ms\n", Duration::from_millis(100));
        assert_eq!(hakux_save_in(base, &slot1, first, crate::hakux::CoreLog::mark_at(&log), next, Duration::from_secs(10), me()), XboxEnd::Done);
        assert_eq!(std::fs::read(&slot1).unwrap(), xbox_state(3, 4096));
        let kept = std::fs::read_dir(&*d).unwrap().flatten().filter(|e| e.file_name().to_string_lossy().contains(".failed-")).count();
        assert_eq!(kept, 1, "the late file is kept apart");
    }

    /// A leftover transit file is never written over: set aside under a name nothing has, also twice in one second.
    #[test]
    fn leftover_xbox_transit_files_are_set_aside_never_overwritten() {
        let d = crate::testutil::TestDir::new("hakux-aside");
        std::fs::create_dir_all(&*d).unwrap();
        let t = d.join("Halo (USA).state96");
        assert!(set_aside_failed(&t), "nothing there");
        for n in 0..3 {
            std::fs::write(&t, format!("leftover {n}")).unwrap();
            assert!(set_aside_failed(&t));
            assert!(!t.exists());
        }
        let mut kept: Vec<String> = std::fs::read_dir(&*d).unwrap().flatten().map(|e| std::fs::read_to_string(e.path()).unwrap()).collect();
        kept.sort();
        assert_eq!(kept, ["leftover 0", "leftover 1", "leftover 2"]);
    }

    /// Power gone between a Quit's new Continue and its Previous quit: the replaced Continue, left only as the staged name,
    /// becomes Previous quit at the next start.
    #[test]
    fn a_cut_previous_quit_swap_is_finished_at_the_next_start() {
        let d = crate::testutil::TestDir::new("hakux-prev");
        std::fs::create_dir_all(&*d).unwrap();
        let prev = d.join("Halo (USA).state97");
        let auto = d.join("Halo (USA).state.auto");
        let staged = d.join("Halo (USA).state97.new");
        let (older, replaced, new) = (xbox_state(1, 1024), xbox_state(2, 2048), xbox_state(3, 4096));
        std::fs::write(&prev, &older).unwrap();
        std::fs::write(crate::slots::preview_path(&prev), b"older picture").unwrap();
        std::fs::write(&auto, &new).unwrap();
        // Cut after the new Continue: the staged name holds the Continue it replaced, which becomes Previous quit (with no
        // picture of its own, the older one's goes).
        std::fs::write(&staged, &replaced).unwrap();
        recover_staged_prev_at(&prev, &auto);
        assert_eq!(std::fs::read(&prev).unwrap(), replaced);
        assert!(!staged.exists() && !crate::slots::preview_path(&prev).exists());
        recover_staged_prev_at(&prev, &auto);
        assert_eq!(std::fs::read(&prev).unwrap(), replaced, "nothing staged: as it is");
        // Cut before the new Continue: the staged name is still the Continue (a second name, or a whole copy where the
        // card has none); Previous quit stays as it was.
        for still_the_continue in [true, false] {
            if still_the_continue { std::fs::hard_link(&auto, &staged).unwrap() } else { std::fs::copy(&auto, &staged).unwrap(); }
            recover_staged_prev_at(&prev, &auto);
            assert_eq!(std::fs::read(&prev).unwrap(), replaced);
            assert!(!staged.exists());
            assert_eq!(std::fs::read(&auto).unwrap(), new);
        }
        // A copy cut short is never promoted (and never deleted).
        std::fs::write(&staged, &older[..older.len() / 2]).unwrap();
        recover_staged_prev_at(&prev, &auto);
        assert_eq!(std::fs::read(&prev).unwrap(), replaced);
        assert!(staged.exists());
    }

    /// The Continue this start didn't load is kept by a second name for Xbox (no 250 MiB copy): a later save renames over
    /// the Continue and leaves the kept one as it was.
    #[test]
    fn an_xbox_continue_is_kept_by_a_second_name_that_a_later_save_leaves_alone() {
        let d = crate::testutil::TestDir::new("hakux-keep");
        std::fs::create_dir_all(&*d).unwrap();
        let auto = d.join("Halo (USA).state.auto");
        std::fs::write(&auto, b"the unloaded moment").unwrap();
        let kept = keep_linked(&auto).expect("kept");
        use std::os::unix::fs::MetadataExt;
        assert_eq!(std::fs::metadata(&kept).unwrap().ino(), std::fs::metadata(&auto).unwrap().ino(), "a second name, not a copy");
        let transit = d.join("Halo (USA).state96");
        std::fs::write(&transit, b"a new state").unwrap();
        std::fs::rename(&transit, &auto).unwrap();
        assert_eq!(std::fs::read(&kept).unwrap(), b"the unloaded moment");
        assert_eq!(std::fs::read(&auto).unwrap(), b"a new state");
    }

    /// No room for an Xbox state (twice the last one plus 1 GB): it isn't started, so a full card never ends with half a
    /// state; a card with room is fine.
    #[test]
    fn an_xbox_state_needs_room_for_itself_beside_the_old_one() {
        let d = crate::testutil::TestDir::new("hakux-room");
        std::fs::create_dir_all(&*d).unwrap();
        let (free, _) = crate::storage_space::free_space(&d).expect("statvfs");
        let auto = d.join("Halo (USA).state.auto");
        assert_eq!(xbox_room_short(&d, &auto).is_none(), free >= 1_600_000_000, "a first state: 600 MB + 1 GB");
        // A last state as big as half the free space: twice that plus 1 GB can't fit.
        let f = std::fs::File::create(&auto).unwrap();
        f.set_len(free / 2 + 1).unwrap();
        assert!(xbox_room_short(&d, &auto).is_some());
    }

    #[test]
    fn the_shipped_hakux_info_does_not_claim_states() {
        // If this fails the core has been updated with save states: the pause menu then offers them (`Session::states`),
        // so the device test of docs/XBOX.md "Save states" has to be done first.
        assert!(!crate::hakux::states_supported(include_str!("../deploy/hakux/hakux_libretro.info")));
    }

    /// Continue's freeze guard against a fake ARMSX2 (RG556 01.12.2026): its save writes slot 99 as PINE's would, its
    /// emulog says what the real one said. One test: the session marker for Previous quit is process-wide.
    #[test]
    fn a_stuck_armsx2_keeps_the_continue_and_a_running_one_keeps_the_previous() {
        // The shelf's flags are process-wide: not beside another test that saves a Continue or takes them.
        let _session = SESSION_TESTS.lock().unwrap_or_else(|e| e.into_inner());
        let dir = crate::testutil::TestDir::new("freeze-guard-armsx2");
        let auto = dir.join("SLES-53303 (72DFC7D6).99.p2s");
        let prev = dir.join("SLES-53303 (72DFC7D6).97.p2s");
        let places = || Some((auto.clone(), prev.clone()));
        let (running, hung) = (dir.join("emulog-running.txt"), dir.join("emulog-hung.txt"));
        std::fs::write(&running, "[   32.3370] PerfLog: 41.2 fps | EE 47% GS 30% VU 20% GPU 32% | frame 1243\n[   62.6580] PerfLog: 50.0 fps | EE 48% GS 30% VU 19% GPU 33% | frame 2759\n").unwrap();
        std::fs::write(&hung, "[    2.4603] OSD [LoadStateFromSlot]: Loaded state from slot 99.\n[   32.3054] PerfLog: 49.7 fps | EE 15% GS 2% VU 0% GPU 0% | frame 1496\n[   62.5659] PerfLog: 49.3 fps | EE 15% GS 2% VU 0% GPU 0% | frame 2989\n").unwrap();
        let menu = Image { w: 8, h: 8, px: vec![0x00_60_70_a0; 64] };
        // The fake emulator's Save: slot 99 gets the game as it is now.
        // ARMSX2's save (libzip: a temporary file renamed over the slot; with BackupSavestate the old one is renamed first).
        let saves = |what: &'static str| { let auto = auto.clone(); move || { let tmp = auto.with_extension("tmp"); std::fs::write(&tmp, what).unwrap(); std::fs::rename(&tmp, &auto).unwrap(); true } };
        std::fs::write(&auto, "monday").unwrap();
        std::fs::write(crate::slots::preview_path(&auto), "monday png").unwrap();
        let _ = crate::freeze_guard::take_kept_standalone();

        // Playing: the Continue it replaces is Previous quit, with its picture; a second save of the session (sleep,
        // then Quit) leaves Previous quit as the Continue the session found.
        assert_eq!(resume_guarded(Emu::Armsx2, 900_001, Some(&menu), &running, places(), None, keep_dated, saves("tuesday")), Resumed::Written);
        assert_eq!(std::fs::read_to_string(&prev).unwrap(), "monday");
        assert_eq!(std::fs::read_to_string(crate::slots::preview_path(&prev)).unwrap(), "monday png");
        assert_eq!(resume_guarded(Emu::Armsx2, 900_001, Some(&menu), &running, places(), None, keep_dated, saves("tuesday night")), Resumed::Written);
        assert_eq!(std::fs::read_to_string(&prev).unwrap(), "monday", "the session's own save never becomes Previous quit");
        assert_eq!(std::fs::read_to_string(&auto).unwrap(), "tuesday night");
        assert_eq!(crate::freeze_guard::take_kept_standalone(), None);

        // Stuck (the next session loaded it and the game stood): nothing is saved, the Continue stays, the shelf says so.
        let never = || -> bool { panic!("a stuck game's state must not be saved") };
        assert_eq!(resume_guarded(Emu::Armsx2, 900_002, Some(&menu), &hung, places(), None, keep_dated, never), Resumed::Kept);
        assert_eq!(std::fs::read_to_string(&auto).unwrap(), "tuesday night");
        assert_eq!(std::fs::read_to_string(&prev).unwrap(), "monday");
        assert_eq!(crate::freeze_guard::take_kept_standalone(), Some(crate::freeze_guard::KEPT));
        assert_eq!(crate::freeze_guard::take_kept_standalone(), None, "once");
        // The pause menu's picture was black (a loading screen): not judged on one signal less.
        let black = Image { w: 8, h: 8, px: vec![0; 64] };
        let one_interval = dir.join("emulog-one.txt");
        std::fs::write(&one_interval, "[   32.3054] PerfLog: 49.7 fps | EE 15% GS 2% VU 0% GPU 0% | frame 1496\n").unwrap();
        assert_eq!(resume_guarded(Emu::Armsx2, 900_003, Some(&black), &one_interval, None, None, keep_dated, || true), Resumed::Written);

        // The emulator's save fails ("memory card is busy"): the Continue and Previous quit stay, nothing is left over.
        assert_eq!(resume_guarded(Emu::Armsx2, 900_004, Some(&menu), &running, places(), None, keep_dated, || false), Resumed::Failed);
        assert_eq!(std::fs::read_to_string(&auto).unwrap(), "tuesday night");
        assert_eq!(std::fs::read_to_string(&prev).unwrap(), "monday");
        let mut names: Vec<_> = std::fs::read_dir(&*dir).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
        names.sort();
        assert!(names.iter().all(|n| !n.contains(".new")), "{names:?}");
        // The save goes through after that: the session's Continue moves back now, the emulator's save replaced it by a
        // rename (a new file), so the second name kept the old one.
        let renames = || { let auto = auto.clone(); move || { let tmp = auto.with_extension("tmp"); std::fs::write(&tmp, "thursday").unwrap(); std::fs::rename(&tmp, &auto).unwrap(); true } };
        assert_eq!(resume_guarded(Emu::Armsx2, 900_004, Some(&menu), &running, places(), None, keep_dated, renames()), Resumed::Written);
        assert_eq!(std::fs::read_to_string(&prev).unwrap(), "tuesday night");
        assert_eq!(std::fs::read_to_string(&auto).unwrap(), "thursday");

        // No Continue yet: there is nothing to keep, the game's state is written whatever the log says.
        let first = dir.join("SLUS-00001 (00000000).99.p2s");
        let first_places = Some((first.clone(), dir.join("SLUS-00001 (00000000).97.p2s")));
        let writes = { let first = first.clone(); move || { std::fs::write(&first, "x").unwrap(); true } };
        assert_eq!(resume_guarded(Emu::Armsx2, 900_006, Some(&menu), &hung, first_places, None, keep_dated, writes), Resumed::Written);

        // Dolphin reports nothing: it is never judged, whatever the ARMSX2 log says.
        assert_eq!(resume_guarded(Emu::Dolphin, 900_005, Some(&menu), &hung, None, None, keep_dated, || true), Resumed::Written);
    }

    /// Super Mario Sunshine on the Mini V2 (06.12.2026): Dolphin never opened the Continue (`dolphin and the state:
    /// Watched(Never)`, then logged "opened: Some(false)"), the game started from its own save, and two Quits in a row
    /// replaced the good Continue (17 MB with its picture) with early ones (5.5 MB): the first moved it to Previous quit,
    /// the second moved the first's early state over it. Now the Continue a start didn't load also gets a dated copy
    /// that no later Quit replaces. Every emulator of this path (Dolphin, ARMSX2, Azahar, hakuX) goes through here.
    #[test]
    fn a_continue_the_start_never_loaded_survives_the_next_quits() {
        let _session = SESSION_TESTS.lock().unwrap_or_else(|e| e.into_inner());
        let dir = crate::testutil::TestDir::new("not-resumed");
        let auto = dir.join("Super Mario Sunshine (USA).rvz.pocket-auto");
        let prev = dir.join("Super Mario Sunshine (USA).rvz.pocket-prev");
        let places = || Some((auto.clone(), prev.clone()));
        let log = dir.join("no-emulog.txt");
        let menu = Image { w: 8, h: 8, px: vec![0x00_60_70_a0; 64] };
        // Dolphin's save through `.s00`: a new file renamed over the Continue (`move_saved_state`).
        let saves = |what: &'static str| { let auto = auto.clone(); move || { let tmp = auto.with_extension("tmp"); std::fs::write(&tmp, what).unwrap(); std::fs::rename(&tmp, &auto).unwrap(); true } };
        std::fs::write(&auto, "good 17 MB").unwrap();
        std::fs::write(crate::slots::preview_path(&auto), "good png").unwrap();
        std::fs::write(&prev, "older").unwrap();
        let kept = || -> Vec<PathBuf> {
            let mut v: Vec<_> = std::fs::read_dir(&*dir).unwrap().flatten().map(|e| e.path()).filter(|p| p.to_string_lossy().contains(".kept-")).collect();
            v.sort();
            v
        };

        // 14:01: the start didn't load it; Quit (and a sleep before it) save the fresh game.
        assert_eq!(resume_guarded(Emu::Dolphin, 910_001, Some(&menu), &log, places(), Some(auto.clone()), keep_dated, saves("early one")), Resumed::Written);
        assert_eq!(std::fs::read_to_string(&auto).unwrap(), "early one");
        assert_eq!(std::fs::read_to_string(&prev).unwrap(), "good 17 MB", "one Load away: Previous quit");
        let copies = kept();
        assert_eq!(copies.len(), 2, "the state and its picture: {copies:?}");
        assert_eq!(std::fs::read_to_string(&copies[0]).unwrap(), "good 17 MB");
        assert_eq!(std::fs::read_to_string(&copies[1]).unwrap(), "good png");
        assert!(copies[0].file_name().unwrap().to_string_lossy().starts_with("Super Mario Sunshine (USA).rvz.pocket-auto.kept-20"));
        assert_eq!(crate::storage::auto_state_base(&copies[0].file_name().unwrap().to_string_lossy()), None, "never counted among the automatic states");
        assert_eq!(resume_guarded(Emu::Dolphin, 910_001, Some(&menu), &log, places(), Some(auto.clone()), keep_dated, saves("early one, later")), Resumed::Written);
        assert_eq!(kept().len(), 2, "one copy per session");

        // 14:02: the next start (loaded or not) and its Quit move the early state to Previous quit; the good one stays.
        assert_eq!(resume_guarded(Emu::Dolphin, 910_002, Some(&menu), &log, places(), None, keep_dated, saves("early two")), Resumed::Written);
        assert_eq!(std::fs::read_to_string(&prev).unwrap(), "early one, later");
        let copies = kept();
        assert_eq!(copies.len(), 2);
        assert_eq!(std::fs::read_to_string(&copies[0]).unwrap(), "good 17 MB", "the good moment is still on the card");

        // The copy can't be written (a full card): the Continue that didn't load stays as it is, nothing is saved over
        // it, Previous quit too stays, and nothing of the attempt is left.
        fn no_room(_: &Path) -> Option<PathBuf> { None }
        std::fs::write(&auto, "good again").unwrap();
        let never = || -> bool { panic!("nothing may be saved over a Continue that has no copy") };
        assert_eq!(resume_guarded(Emu::Dolphin, 910_004, Some(&menu), &log, places(), Some(auto.clone()), no_room, never), Resumed::Failed);
        assert_eq!(std::fs::read_to_string(&auto).unwrap(), "good again");
        assert_eq!(std::fs::read_to_string(&prev).unwrap(), "early one, later");
        assert!(std::fs::read_dir(&*dir).unwrap().flatten().all(|e| !e.file_name().to_string_lossy().ends_with(".new")));
        // The shelf says this session wasn't saved (`take_not_resumed`), unless a later save of it goes through.
        assert_eq!(NO_ROOM_FOR.load(std::sync::atomic::Ordering::Relaxed), 910_004);
        assert_eq!(resume_guarded(Emu::Dolphin, 910_004, Some(&menu), &log, places(), Some(auto.clone()), keep_dated, saves("room again")), Resumed::Written);
        assert_eq!(NO_ROOM_FOR.load(std::sync::atomic::Ordering::Relaxed), 0);
        assert_eq!(std::fs::read_to_string(&prev).unwrap(), "good again");

        // hakuX keeps no Previous quit (RetroArch writes in place): the copy is a real one, not a second name.
        let ra = dir.join("Jade Empire (USA).state.auto");
        std::fs::write(&ra, "xbox good").unwrap();
        let in_place = { let ra = ra.clone(); move || { std::fs::write(&ra, "xbox fresh").unwrap(); true } };
        assert_eq!(resume_guarded(Emu::Hakux, 910_003, Some(&menu), &log, None, Some(ra.clone()), keep_dated, in_place), Resumed::Written);
        let xbox: Vec<_> = kept().into_iter().filter(|p| p.to_string_lossy().contains("Jade")).collect();
        assert_eq!(xbox.len(), 1);
        assert_eq!(std::fs::read_to_string(&xbox[0]).unwrap(), "xbox good");
    }

    /// Mario Kart: Double Dash!!, Retro Track GP and Beach Spikers on the Mini V2 (06.12.2026): the Continue wasn't in the
    /// game yet, the player saw the intro, took it for a fresh start and quit 7.5 s in; each Quit wrote the fresh boot (2.2 MB)
    /// as the new Continue, so the next start "went back" to that. A session that short after a Continue that didn't load
    /// now leaves Continue and Previous quit exactly as they were, for every emulator of this path; a longer one saves as
    /// before (dated copy, Previous quit, new Continue). Fails on the old code: the Continue is "fresh boot".
    #[test]
    fn a_quick_quit_after_a_continue_that_did_not_load_keeps_the_continue() {
        let _session = SESSION_TESTS.lock().unwrap_or_else(|e| e.into_inner());
        let dir = crate::testutil::TestDir::new("quick-quit");
        let log = dir.join("no-emulog.txt");
        let menu = Image { w: 8, h: 8, px: vec![0x00_60_70_a0; 64] };
        let entries = || -> Vec<(String, String)> {
            let mut v: Vec<_> = std::fs::read_dir(&*dir).unwrap().flatten().map(|e| (e.file_name().to_string_lossy().into_owned(), std::fs::read_to_string(e.path()).unwrap_or_default())).collect();
            v.sort();
            v
        };
        for (n, emu) in [Emu::Dolphin, Emu::Armsx2, Emu::Azahar, Emu::Hakux].into_iter().enumerate() {
            let id = 940_001 + n as u64;
            let auto = dir.join(format!("Beach Spikers {n}.ciso.pocket-auto"));
            let prev = dir.join(format!("Beach Spikers {n}.ciso.pocket-prev"));
            let places = || if emu == Emu::Hakux { None } else { Some((auto.clone(), prev.clone())) };
            std::fs::write(&auto, "real 23 MB").unwrap();
            std::fs::write(crate::slots::preview_path(&auto), "real png").unwrap();
            std::fs::write(&prev, "older").unwrap();
            let before = entries();
            // 7.5 s after the start: no new Continue, no rotation, no copy.
            *STARTED.lock().unwrap() = Some((id, Instant::now() - Duration::from_millis(7_500)));
            let never = || -> bool { panic!("{emu:?}: a quick Quit after a Continue that didn't load saves nothing over it") };
            assert_eq!(resume_guarded(emu, id, Some(&menu), &log, places(), Some(auto.clone()), keep_dated, never), Resumed::Kept, "{emu:?}");
            assert_eq!(entries(), before, "{emu:?}: every file as it was");
            // A loaded Continue saves at once, however short the session.
            let saves = |what: &'static str| { let auto = auto.clone(); move || { let tmp = auto.with_extension("tmp"); std::fs::write(&tmp, what).unwrap(); std::fs::rename(&tmp, &auto).unwrap(); true } };
            assert_eq!(resume_guarded(emu, id, Some(&menu), &log, places(), None, keep_dated, saves("loaded, played 7 s")), Resumed::Written, "{emu:?}");
            assert_eq!(std::fs::read_to_string(&auto).unwrap(), "loaded, played 7 s");
            std::fs::write(&auto, "real 23 MB").unwrap();
            // The player loaded a slot of their own (or saved): their play is saved, the old Continue kept apart first.
            MOVED_FOR.store(id, std::sync::atomic::Ordering::Relaxed);
            assert_eq!(resume_guarded(emu, id, Some(&menu), &log, places(), Some(auto.clone()), keep_dated, saves("own slot, 20 s")), Resumed::Written, "{emu:?}");
            assert_eq!(std::fs::read_to_string(&auto).unwrap(), "own slot, 20 s");
            assert!(entries().iter().any(|(name, text)| name.starts_with(&format!("Beach Spikers {n}.ciso.pocket-auto.kept-")) && text == "real 23 MB"), "{emu:?}");
            MOVED_FOR.store(0, std::sync::atomic::Ordering::Relaxed);
            // Only asked for (a Load turned away before it reached the game): still the fresh boot, still held back.
            TOUCHED_FOR.store(id, std::sync::atomic::Ordering::Relaxed);
            *STARTED.lock().unwrap() = Some((id, Instant::now() - Duration::from_millis(7_500)));
            let never = || -> bool { panic!("{emu:?}: a refused Load leaves the fresh boot, nothing is saved over the Continue") };
            assert_eq!(resume_guarded(emu, id, Some(&menu), &log, places(), Some(auto.clone()), keep_dated, never), Resumed::Kept, "{emu:?}");
            TOUCHED_FOR.store(0, std::sync::atomic::Ordering::Relaxed);
            std::fs::write(&auto, "real 23 MB").unwrap();
            // A minute and more after a Continue that didn't load: saved as before, the old one kept apart.
            *STARTED.lock().unwrap() = Some((id + 100, Instant::now() - SHORT_SESSION - Duration::from_secs(1)));
            assert_eq!(resume_guarded(emu, id + 100, Some(&menu), &log, places(), Some(auto.clone()), keep_dated, saves("played 61 s")), Resumed::Written, "{emu:?}");
            assert_eq!(std::fs::read_to_string(&auto).unwrap(), "played 61 s");
            assert!(entries().iter().any(|(name, text)| name.starts_with(&format!("Beach Spikers {n}.ciso.pocket-auto.kept-")) && text == "real 23 MB"), "{emu:?}: {:?}", entries());
        }
        *STARTED.lock().unwrap() = None;
    }

    /// A Dolphin Continue start (`-s`, `dolphin_launch`): Dolphin reads the file while it boots, long before the window
    /// check; the watch from before the start confirms it, so no load chord follows. Nobody opening it ends the watch
    /// within moments of `finish`, not after its two minutes, and the chord takes over as before.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_dolphin_start_on_the_continue_is_confirmed_from_the_start() {
        use std::io::Read;
        use std::sync::atomic::Ordering::Relaxed;
        let _session = SESSION_TESTS.lock().unwrap_or_else(|e| e.into_inner());
        let dir = crate::testutil::TestDir::new("boot-watch");
        let auto = dir.join("Mario Kart - Double Dash!! (USA).nkit.iso.pocket-auto");
        std::fs::write(&auto, vec![7u8; 1 << 16]).unwrap();
        UNLOADED_FOR.store(950_001, Relaxed);
        let boot = BootWatch::on(&auto, 950_001).unwrap();
        // Dolphin's CPU thread reads the state (kept open here until the watch has answered).
        let mut f = std::fs::File::open(&auto).unwrap();
        let _ = f.read_to_end(&mut Vec::new());
        let deadline = Instant::now() + crate::testutil::timeout(Duration::from_secs(10));
        while UNLOADED_FOR.load(Relaxed) == 950_001 && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(UNLOADED_FOR.load(Relaxed), 0, "in the game from the moment Dolphin read it, before any Quit asks");
        assert_eq!(boot.finish(), Opened::Held);
        drop(f);
        assert!(!not_resumed(950_001), "the resume sends no load chord");

        // ROCKNIX's script as it is (no `-s`): nothing opens the file; the chord's turn comes right after.
        UNLOADED_FOR.store(950_002, Relaxed);
        let boot = BootWatch::on(&auto, 950_002).unwrap();
        let asked = Instant::now();
        assert_eq!(boot.finish(), Opened::Never);
        assert!(asked.elapsed() < crate::testutil::timeout(Duration::from_secs(10)), "{:?}", asked.elapsed());
        assert!(not_resumed(950_002), "still to be loaded by the chord");
        UNLOADED_FOR.store(0, Relaxed);
        // Dropped without an answer (no window): its thread ends too.
        let _ = BootWatch::on(&auto, 950_003).unwrap();

        // A worker of an ended game (quit during its settle) never takes the next launch's watch.
        *BOOT.lock().unwrap() = Some((950_005, BootWatch::on(&auto, 950_005).unwrap()));
        assert!(take_boot(950_004).is_none(), "the old launch's worker gets nothing");
        assert!(take_boot(950_005).is_some(), "the new launch's own resume still finds it");
        assert!(BOOT.lock().unwrap().is_none());
    }

    /// The resume's second try only when the emulator never opened the file, the Continue is still out of the game and
    /// the player (or a sleep) did nothing with states meanwhile: a manual Load of a slot must not be undone by it.
    /// Only the running launch's finished Quit shortens its wait (`quit::Escalation::own_quit_done`): an earlier game's
    /// counts for nothing, and neither does no game.
    #[test]
    fn a_finished_quit_counts_only_for_its_own_launch() {
        use std::sync::atomic::Ordering::Relaxed;
        let _session = SESSION_TESTS.lock().unwrap_or_else(|e| e.into_inner());
        QUIT_CLOSED.store(960_001, Relaxed);
        QUIT_NOT_FOUND.store(960_003, Relaxed);
        assert_eq!(quit_finished_for(Some(960_001)), Some(PlanEnd::Closed));
        assert_eq!(quit_finished_for(Some(960_003)), Some(PlanEnd::NotFound));
        assert_eq!(quit_finished_for(Some(960_002)), None, "a later launch still quitting keeps its grace");
        assert_eq!(quit_finished_for(None), None);
        QUIT_CLOSED.store(0, Relaxed);
        QUIT_NOT_FOUND.store(0, Relaxed);
    }

    /// A plan whose emulator isn't there did nothing (the Xbox stand-in, another build's process name); one whose
    /// emulator ends says so. Real processes: a `sleep` in its own group stands for the emulator.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_quit_plan_tells_closed_from_nothing_found() {
        use std::os::unix::process::CommandExt;
        // A group id above any pid_max: nothing can be in it.
        assert_eq!(run_plan(&[Step::Signal(libc::SIGTERM), Step::Exit(Duration::from_secs(2))], "no-such-emu", Some(2_147_000_000)), PlanEnd::NotFound);
        let mut child = std::process::Command::new("sleep").arg("30").process_group(0).spawn().unwrap();
        let pgid = Some(child.id() as i32);
        // Generous: the wait ends as soon as the process is gone (a loaded test host reaps late).
        let plan = [Step::Signal(libc::SIGTERM), Step::Exit(crate::testutil::timeout(Duration::from_secs(20)))];
        // Reaped by a thread so the ended process leaves /proc (a zombie would still look alive).
        let reaper = std::thread::spawn(move || child.wait());
        assert_eq!(run_plan(&plan, "sleep", pgid), PlanEnd::Closed);
        let _ = reaper.join();
        let mut stubborn = std::process::Command::new("sleep").arg("30").process_group(0).spawn().unwrap();
        assert_eq!(run_plan(&[Step::Exit(Duration::from_millis(200))], "sleep", Some(stubborn.id() as i32)), PlanEnd::StillAlive);
        let _ = stubborn.kill();
        let _ = stubborn.wait();
    }

    #[test]
    fn the_resume_asks_again_only_when_nothing_happened_meanwhile() {
        use std::sync::atomic::Ordering::Relaxed;
        let _session = SESSION_TESTS.lock().unwrap_or_else(|e| e.into_inner());
        UNLOADED_FOR.store(930_001, Relaxed);
        let seq = ACTIONS_DONE.load(Relaxed);
        assert!(retry_wanted(Loaded::Watched(Opened::Never), 930_001, seq));
        assert!(!retry_wanted(Loaded::Watched(Opened::Brief), 930_001, seq), "turned down: asking again changes nothing");
        TOUCHED_FOR.store(930_001, Relaxed);
        assert!(!retry_wanted(Loaded::Watched(Opened::Never), 930_001, seq), "a Save or Load asked for in the pause menu goes first");
        TOUCHED_FOR.store(0, Relaxed);
        assert!(!retry_wanted(Loaded::NotSent, 930_001, seq));
        assert!(!retry_wanted(Loaded::Watched(Opened::Held), 930_001, seq));
        action_done();
        assert!(!retry_wanted(Loaded::Watched(Opened::Never), 930_001, seq), "a Save, Load or sleep came between");
        let seq = ACTIONS_DONE.load(Relaxed);
        resumed_after_all(930_001);
        assert!(!retry_wanted(Loaded::Watched(Opened::Never), 930_001, seq), "the player's Load of it went in");
        UNLOADED_FOR.store(0, Relaxed);
    }

    /// A load the emulator reads while pocket-ui is still pressing the keys (Dolphin's chord takes about 330 ms) is a load,
    /// not a peek: the watch times it as it happens.
    #[cfg(target_os = "linux")]
    #[test]
    #[ignore = "timing tier: scripts/test-timing.sh (serial)"]
    fn timing_a_load_read_during_the_request_counts() {
        use std::io::Read;
        let dir = scratch("watched");
        let path = dir.join("Game.iso.s00");
        std::fs::write(&path, vec![3u8; 1 << 16]).unwrap();
        let p = path.clone();
        let loaded = watched(&path, move || {
            let mut f = std::fs::File::open(&p).unwrap();
            std::thread::sleep(Duration::from_millis(200));
            let _ = f.read_to_end(&mut Vec::new());
            drop(f);
            std::thread::sleep(Duration::from_millis(150));
            true
        });
        assert_eq!(loaded, Loaded::Watched(Opened::Held));
        let p = path.clone();
        let peeked = watched(&path, move || {
            let mut head = [0u8; 16];
            std::fs::File::open(&p).unwrap().read_exact(&mut head).unwrap();
            true
        });
        assert_eq!(peeked, Loaded::Watched(Opened::Brief));
        assert_eq!(watched(&path, || false), Loaded::NotSent);
    }

    #[test]
    fn only_a_state_the_emulator_read_whole_counts_as_loaded() {
        assert!(Loaded::Watched(Opened::Held).confirmed());
        // Dolphin's "opened the state: Some(false)" (a peek it turned down, or never opened), no watch, nothing sent.
        for l in [Loaded::Watched(Opened::Brief), Loaded::Watched(Opened::Never), Loaded::Sent, Loaded::NotSent] {
            assert!(!l.confirmed(), "{l:?}");
        }
    }

    /// The pause menu says it while the game runs, the shelf once after it; a Load of the Continue that the emulator
    /// reads takes both back.
    #[test]
    fn a_continue_that_did_not_load_is_told_in_the_menu_and_once_on_the_shelf() {
        use std::sync::atomic::Ordering::Relaxed;
        let _session = SESSION_TESTS.lock().unwrap_or_else(|e| e.into_inner());
        let _ = crate::freeze_guard::take_kept_standalone();
        let _ = crate::save_trouble::take_state_not_back();
        *SESSION.lock().unwrap() = Some(session(920_001));
        UNLOADED_FOR.store(920_001, Relaxed);
        // Still loading: no line yet.
        assert_eq!(not_resumed_line(), None);
        RESUME_FAILED.store(920_001, Relaxed);
        assert_eq!(not_resumed_line(), Some(NOT_RESUMED_MENU));
        // The player's Load → Continue went in after all.
        resumed_after_all(920_001);
        assert_eq!(not_resumed_line(), None);
        assert_eq!(take_not_resumed(), None);

        // The game never got to load it (it didn't start, or quit before) and nothing was saved: the shelf keeps its own
        // notice for a game that didn't start.
        UNLOADED_FOR.store(920_001, Relaxed);
        RESUME_FAILED.store(0, Relaxed);
        assert_eq!(take_not_resumed(), None);

        // Not taken back: the shelf tells it once, with the manual's section.
        UNLOADED_FOR.store(920_001, Relaxed);
        RESUME_FAILED.store(920_001, Relaxed);
        let n = crate::notice::Notice::take_after_standalone().expect("the shelf says it");
        assert_eq!(n.text(), NOT_RESUMED);
        assert_eq!(take_not_resumed(), None, "once");
        // An older game's mark says nothing about this one.
        UNLOADED_FOR.store(919_999, Relaxed);
        assert_eq!(take_not_resumed(), None);
        assert_eq!(not_resumed_line(), None);
        UNLOADED_FOR.store(0, Relaxed);
        RESUME_FAILED.store(0, Relaxed);
        *SESSION.lock().unwrap() = None;
    }
}
