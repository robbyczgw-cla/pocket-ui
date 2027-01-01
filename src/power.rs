//! The Extras that touch the system: the CPU performance profile and the fan, through sysfs.
//!
//! How ROCKNIX does it (SM8250, `runemu.sh` and `bin/fancontrol`):
//! - CPU: it writes a governor (`ondemand`, `schedutil`, `performance`, `powersave`) into
//!   `cpufreq/policy{0,4,7}/scaling_governor` for the little, big and prime cluster, per game, and sets
//!   `performance` while a game loads. `ondemand` is its default.
//! - Fan: the PWM fan (`hwmon/pwmfan`) is a thermal cooling device of the cluster1 zone. The profiles
//!   quiet, moderate and aggressive only differ in the temperatures of the zone's six `active` trip
//!   points; `fancontrol` writes them to `trip_point_N_temp` and leaves the fan to the kernel.
//!
//! We do the same writes, but keep what we found and put it back when the game ends (`restore`), so
//! nothing outlives the game. The originals are also written to a file, so pocket-ui can undo a
//! change after a crash or a kill (`pocket-core --restore-system`).
//!
//! pocket-ui itself uses the fan half for Settings > Performance & fan's "Fan outside games"
//! (`perf_fan::FanKeeper`), with its own note in [`OUTSIDE_RESTORE_FILE`]. Only the zone's `active` trip
//! points are ever written; its `passive`, `hot` and `critical` trips stay as the kernel set them.
//!
//! **The note comes first**: the whole restore plan is written atomically
//! (`fsutil::write_atomic`) before the first sysfs write; when that fails nothing is changed (the game runs
//! with the system's settings, and the log says so). The note goes only once everything is back; a damaged one
//! is kept as `<note>.bad` and the CPU goes to safe settings (`schedutil`, full speed). One whose read fails says nothing
//! about what it holds: it stays as it is for the next try, and nothing is noted over it until then. What could not
//! be put back (a write that failed, a file that couldn't be read just then) stays in the note, and the next game takes
//! it over with its originals ([`Power::take_up_open`]) instead of writing its own note over it.
//!
//! **One owner at a time**: whoever changes the CPU for a game (pocket-core, a port's
//! session in pocket-ui, a PS2/GameCube/Wii/3DS game) holds the [`Lease`] (`flock` on [`LEASE_FILE`]) from before
//! it notes the originals until it has put them back. So the next game notes the system's own limits, never the
//! caps of the one before that is still putting them back, and two owners never share a note. pocket-core and a native
//! port each have a note of their own, but BaseOS H700 has one GPU: a floor that one of them couldn't put back moves into
//! the note of whoever starts next ([`Power::start_after`]), so there is never more than one record of the floor before.
//! While that note can't be read or the move can't be written, the GPU is left alone: what is in there may not be the system's.
//!
//! **No lease, no write**: a game that starts while the one before still has the lease ([`LEASE_WAIT`] is over) changes nothing,
//! neither a clock, the fan's trips nor a note, at its start, at a later choice or at its end. What is in there is the other's and
//! only its note knows the system's own values. Once the lease is free, the game takes it and its profile goes in (`extras::Extras::catch_up`).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

pub const RESTORE_FILE: &str = "/tmp/pocket-core.restore";
/// pocket-ui's note while "Fan outside games" has changed the fan (`perf_fan::FanKeeper`); `pocket-core
/// --restore-system` undoes it too, so a pocket-ui that crashed leaves nothing behind (`deploy/run-pocket-ui.sh`).
pub const OUTSIDE_RESTORE_FILE: &str = "/tmp/pocket-ui-fan.restore";
/// The lock whoever changes the CPU for a game holds until it is back ([`Lease`]).
pub const LEASE_FILE: &str = "/tmp/pocket-perf.lock";
/// How long a game's start waits for the one before to put the CPU back (milliseconds in practice).
pub const LEASE_WAIT: Duration = Duration::from_secs(3);
/// The governor a note that can't be read is undone with ([`Power::recover`]).
const SAFE_GOVERNOR: &str = "schedutil";

/// The right to change the CPU's governors and limits for a game, held from before the originals are noted until
/// they are back: an exclusive `flock` on [`LEASE_FILE`], released when this is dropped (or the process ends,
/// a crash included). Each [`Lease::take`] opens the file anew, so two threads of one process exclude each other too.
#[derive(Debug)]
pub struct Lease {
    _file: crate::fsutil::FlockGuard,
}

impl Lease {
    /// Waits up to `wait` for the lease (polling every few milliseconds, so `give_up` can end the wait early: a
    /// port that ended meanwhile). None when it didn't come, `give_up` said so, or the lock file can't be opened.
    pub fn take(path: &Path, wait: Duration, give_up: impl Fn() -> bool) -> Option<Lease> {
        let file = std::fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(path)
            .map_err(|e| eprintln!("power: can't open {}: {e}", path.display()))
            .ok()?;
        let end = Instant::now() + wait;
        crate::fsutil::FlockGuard::poll(file, Duration::from_millis(5), || give_up() || Instant::now() >= end)
            .map_err(|e| eprintln!("power: can't lock {}: {e}", path.display()))
            .ok()?
            .map(|lock| Lease { _file: lock })
    }

    /// A game's start (pocket-core, a standalone emulator): the lease on the real system, after the game before has
    /// put the CPU back. Says in the log when it had to wait, and when it didn't come (after [`LEASE_WAIT`]): then nothing may be changed.
    pub fn for_game(who: &str) -> Option<Lease> {
        let t0 = Instant::now();
        let lease = Lease::take(Path::new(LEASE_FILE), LEASE_WAIT, || false);
        let ms = t0.elapsed().as_secs_f32() * 1000.0;
        match &lease {
            Some(_) if ms >= 5.0 => println!("{who}: waited {ms:.0} ms for the game before to put the CPU back"),
            Some(_) => {}
            None => eprintln!("{who}: the CPU is still another game's after {ms:.0} ms; its settings stay as they are"),
        }
        lease
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Performance {
    /// Lower top speeds: enough for Game Boy, Game Boy Color and NES.
    Battery,
    /// Leave the system's governor and limits alone: the system decides. Shown as "Auto"; files written before
    /// 2026-10-23 call it "balanced" (read as Auto, `from_value`).
    #[default]
    #[serde(alias = "balanced")]
    Auto,
    /// Highest clocks all the time. Shown as "Max"; the files keep "performance".
    Performance,
}

impl Performance {
    pub fn parse(s: &str) -> Self {
        Self::from_value(s).unwrap_or(Self::Auto)
    }

    /// The settings files' value, None for anything else (a hand-edited file). "balanced", the old name of Auto,
    /// is still Auto.
    pub fn from_value(s: &str) -> Option<Self> {
        match s {
            "battery" => Some(Self::Battery),
            "auto" | "balanced" => Some(Self::Auto),
            "performance" => Some(Self::Performance),
            _ => None,
        }
    }

    /// The value in the settings files (`options.rs`' choice values).
    pub fn value(self) -> &'static str {
        match self {
            Self::Battery => "battery",
            Self::Auto => "auto",
            Self::Performance => "performance",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Fan {
    /// Off until it gets warm (60 °C): the device is noticeably warmer, the fan is rarely heard.
    VeryQuiet,
    /// Starts later: the device gets warmer, the fan stays quiet.
    Quiet,
    /// Whatever the system's cooling profile is.
    #[default]
    Auto,
    /// Starts early and runs faster.
    Cool,
}

impl Fan {
    pub fn parse(s: &str) -> Self {
        match s {
            "veryquiet" => Self::VeryQuiet,
            "quiet" => Self::Quiet,
            "cool" => Self::Cool,
            _ => Self::Auto,
        }
    }

    /// The value in the settings files (`options.rs`' choice values).
    pub fn value(self) -> &'static str {
        match self {
            Self::VeryQuiet => "veryquiet",
            Self::Quiet => "quiet",
            Self::Auto => "auto",
            Self::Cool => "cool",
        }
    }

    /// Where the fan starts, in °C: the first trip of the profile (None for Auto, the system's own).
    pub fn starts_at(self) -> Option<u32> {
        self.trips().map(|t| t[0] / 1000)
    }

    /// Trip temperatures (millidegrees) of ROCKNIX's quiet and aggressive cooling profiles.
    fn trips(self) -> Option<[u32; 6]> {
        match self {
            // Smooth fan off: the six trips 8 °C above Quiet's first (top two stay below `hot` 90 °C).
            Fan::VeryQuiet => Some([60_000, 68_000, 74_000, 79_000, 83_000, 86_000]),
            Fan::Quiet => Some([52_000, 62_000, 69_000, 75_000, 80_000, 85_000]),
            Fan::Cool => Some([40_000, 48_000, 55_000, 61_000, 66_000, 71_000]),
            Fan::Auto => None,
        }
    }
}

/// The GPU's devfreq node on BaseOS H700 (Mali-G31, kernel 4.9.170). Its `min_freq` is what holds the clock: 420 MHz in
/// 3D games without it, 648 MHz with it.
const BASEOS_GPU: &str = "sys/class/devfreq/gpu";

/// The share of a cluster's top speed that Battery allows.
const BATTERY_SHARE: f64 = 0.5;

#[derive(Serialize, Deserialize, Default, Debug, PartialEq, Clone)]
struct Saved {
    /// policy directory → (governor, scaling_max_freq) as we found them
    cpu: BTreeMap<String, (String, String)>,
    /// trip file name (`trip_point_2_temp`) → temperature, in the fan's thermal zone
    fan_zone: String,
    fan: BTreeMap<String, String>,
    /// Set by `set_standalone`: the CPU is in `ours` too, and `restore` only undoes what is still as we wrote it.
    #[serde(default)]
    standalone: bool,
    /// The GPU's devfreq device → governor as we found it.
    #[serde(default)]
    gpu: BTreeMap<String, String>,
    /// File below the root → (what we wrote, what was there before). Outside `standalone` only the BaseOS GPU's floor.
    #[serde(default)]
    ours: BTreeMap<String, (String, String)>,
    /// File in `ours` → what we wrote there before: until the newer value is in, a crash or a refused write leaves this one.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    earlier: BTreeMap<String, Vec<String>>,
}

pub struct Power {
    root: PathBuf,
    restore_file: PathBuf,
    saved: Saved,
    /// `note_cpu` has looked at every cluster for this game (`saved.cpu` may hold what an earlier one left open).
    cpu_noted: bool,
    /// [`Power::set_gpu_floor`].
    gpu_floor: bool,
    /// Active system id (e.g. `"gb"`, `"gba"`, `"n64"`), used by TrimUI Brick `Auto` clock tiers
    /// and BaseOS H700 hybrid CPU governor selection.
    system: Option<String>,
    /// Last performance profile requested on this handle (restored after BaseOS boost states end).
    active_mode: Performance,
    /// Whether BaseOS fast-forward currently forces the `performance` governor.
    fast_forward_boost: bool,
    /// Whether the picture on BaseOS H700 costs enough to hold the GPU at its top clock ([`Power::set_heavy_picture`]).
    heavy_picture: bool,
    /// Whether BaseOS Rewind or Run-Ahead currently boosts light-2D `Auto` games to `performance`.
    extra_load_boost: bool,
    /// Whether this handle manages a BaseOS native game (PortMaster / native `pico8_64` / Splore),
    /// which always lifts to `performance` under `Auto` and `Performance`.
    native_boost: bool,
    /// Notes of the other start path whose GPU floor is still to be taken over ([`Power::start_after`]). Only while the lease is held.
    floors_elsewhere: Vec<PathBuf>,
    /// The note on disk couldn't be read just now ([`Power::take_up_open`]): what it holds is unknown, so nothing is written over it.
    note_unread: bool,
    /// [`Power::start_after`] came without the lease: the clocks and the notes are another game's, and this handle writes none of them.
    no_lease: bool,
}

/// A restore note's text, None when there is none. A read that fails is tried again, and is never taken for a missing note.
fn note_text(note: &Path) -> std::io::Result<Option<String>> {
    let mut looks = 0;
    loop {
        looks += 1;
        #[cfg(test)]
        let text = fake::read_note(note);
        #[cfg(not(test))]
        let text = std::fs::read(note);
        match text {
            Ok(text) => return Ok(Some(String::from_utf8_lossy(&text).into_owned())),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(e) if looks == 3 => return Err(e),
            Err(_) => std::thread::sleep(Duration::from_millis(5)),
        }
    }
}

fn read(p: &Path) -> Option<String> {
    std::fs::read_to_string(p).ok().map(|s| s.trim().to_string())
}

fn write(p: &Path, v: &str) -> bool {
    std::fs::write(p, v).is_ok()
}

/// What [`quick_ondemand`] found.
#[derive(Debug, PartialEq, Eq)]
pub enum Sampling {
    /// `ondemand` samples at the kernel's quickest rate now (it did not before).
    Set,
    /// It already did.
    Quick,
    /// No cluster is on `ondemand` (a game's profile, `powersave` behind a dark screen): nothing written.
    NotOndemand,
}

/// `ondemand` load threshold for menus: kernels default to 80-95%, keeping light UI animations on the idle floor until
/// a thread saturates a core. Lowering it to 55% lifts the clock promptly while keeping idle power unchanged.
const MENU_UP_THRESHOLD: u64 = 55;

/// The TrimUI Brick's kernel lets `ondemand` look at the load only every 2 s: its default, set again each time the
/// governor starts, so after every game too. The menus idle at 408 MHz of 2000, so an animation after a pause ran at a
/// fraction of the CPU until the next look: the box turned over in hitches (15.11.2026). The kernel's quickest rate
/// (`min_sampling_rate`, 40 ms there), together with a lower `up_threshold` and `io_is_busy`, lifts the clock within a
/// couple of frames and lets it drop as quickly when nothing moves. Written only where it differs, and only to the
/// tunables of `ondemand` (global, or per cluster).
pub fn quick_ondemand(root: &Path) -> Sampling {
    let cpufreq = root.join("sys/devices/system/cpu/cpufreq");
    let ondemand: Vec<PathBuf> = std::fs::read_dir(&cpufreq)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| read(&p.join("scaling_governor")).as_deref() == Some("ondemand"))
        .collect();
    if ondemand.is_empty() {
        return Sampling::NotOndemand;
    }
    let mut set = false;
    for dir in std::iter::once(cpufreq.join("ondemand")).chain(ondemand.iter().map(|p| p.join("ondemand"))) {
        let num = |f: &str| read(&dir.join(f)).and_then(|v| v.parse::<u64>().ok());
        if let (Some(now), Some(min)) = (num("sampling_rate"), num("min_sampling_rate")) {
            if now != min && write(&dir.join("sampling_rate"), &min.to_string()) {
                set = true;
            }
        }
        if let Some(up) = num("up_threshold") {
            if up > MENU_UP_THRESHOLD && write(&dir.join("up_threshold"), &MENU_UP_THRESHOLD.to_string()) {
                set = true;
            }
        }
        if num("io_is_busy") == Some(0) && write(&dir.join("io_is_busy"), "1") {
            set = true;
        }
    }
    if set { Sampling::Set } else { Sampling::Quick }
}

/// [`quick_ondemand`] once `ondemand` is back: a game's profile is put back by its own process, a little after the
/// game is gone, and that start of `ondemand` brings the 2 s with it. `wait` between up to `tries` looks.
pub fn quick_ondemand_once_back(root: &Path, tries: u32, mut wait: impl FnMut()) -> Sampling {
    for _ in 1..tries {
        match quick_ondemand(root) {
            Sampling::NotOndemand => wait(),
            found => return found,
        }
    }
    quick_ondemand(root)
}

/// Prefers `schedutil` when listed in `scaling_available_governors`, falling back to `ondemand`
/// (BaseOS's stock 4.9.170 kernel offers `ondemand` rather than `schedutil`).
fn preferred_dynamic_governor(policy: &Path) -> &'static str {
    match read(&policy.join("scaling_available_governors")) {
        Some(avail) if avail.split_whitespace().any(|g| g == "schedutil") => "schedutil",
        Some(_) => "ondemand",
        None => "schedutil",
    }
}

/// Writes `schedutil` (or `ondemand` fallback) to `policy/scaling_governor` and tunes `ondemand` sampling when selected.
/// Silently returns `false` when sysfs is missing or read-only.
fn write_dynamic_governor(policy: &Path, root: &Path) -> bool {
    let preferred = preferred_dynamic_governor(policy);
    let gov_path = policy.join("scaling_governor");
    let chosen = if write(&gov_path, preferred) {
        preferred
    } else if preferred != "ondemand" && write(&gov_path, "ondemand") {
        "ondemand"
    } else {
        return false;
    };
    if chosen == "ondemand" {
        let _ = quick_ondemand(root);
    }
    true
}

/// Switches every cpufreq policy under `root` to dynamic scaling (`schedutil`, fallback `ondemand` with quick sampling)
/// at full frequency ceiling. Used on BaseOS after the first shelf frame (keeping boot on `performance`) and on game exit.
pub fn baseos_set_shelf_governor_under(root: &Path) -> bool {
    let cpufreq = root.join("sys/devices/system/cpu/cpufreq");
    let mut policies: Vec<PathBuf> = std::fs::read_dir(&cpufreq)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.starts_with("policy")))
        .collect();
    policies.sort();
    let mut ok = false;
    for p in policies {
        if let Some(top) = read(&p.join("cpuinfo_max_freq")) {
            let _ = write(&p.join("scaling_max_freq"), &top);
        }
        ok |= write_dynamic_governor(&p, root);
    }
    ok
}

/// BaseOS shelf governor switch (called after the first frame at boot and when returning from a game).
pub fn baseos_shelf_governor() {
    if crate::device::baseos_host() && !crate::proc::mock() {
        if baseos_set_shelf_governor_under(Path::new("/")) {
            println!("power: BaseOS shelf governor switched to dynamic scaling");
        }
    }
}

/// The menus have the screen (pocket-ui's start, a game's end): on the Brick, `ondemand` at its quickest rate again
/// ([`quick_ondemand`]), on a thread that waits up to 10 s for the game's profile to be put back.
pub fn ui_took_over() {
    #[cfg(feature = "brick")]
    if crate::device::brick() && !crate::proc::mock() {
        std::thread::spawn(|| {
            if quick_ondemand_once_back(Path::new("/"), 20, || std::thread::sleep(Duration::from_millis(500))) == Sampling::Set {
                println!("power: ondemand looks at the load every 40 ms again (the kernel's 2 s made the menus stutter)");
            }
        });
    }
}

impl Power {
    /// The real system.
    pub fn system() -> Self {
        Self::with_root("/", RESTORE_FILE)
    }

    /// Paths below `root` (a fake sysfs in tests); originals are noted in `restore_file`.
    pub fn with_root(root: impl Into<PathBuf>, restore_file: impl Into<PathBuf>) -> Self {
        Power {
            root: root.into(),
            restore_file: restore_file.into(),
            saved: Saved::default(),
            cpu_noted: false,
            gpu_floor: false,
            system: None,
            active_mode: Performance::Auto,
            fast_forward_boost: false,
            heavy_picture: false,
            extra_load_boost: false,
            native_boost: false,
            floors_elsewhere: Vec::new(),
            note_unread: false,
            no_lease: false,
        }
    }

    /// Whether `what` has to be left alone: another game has the lease ([`Power::start_after`]). Asked before anything is read or written.
    fn not_ours(&self, what: &str) -> bool {
        if self.no_lease {
            eprintln!("power: {what} not applied: the CPU is still another game's");
        }
        self.no_lease
    }

    /// Associates a game system id with this `Power` handle so TrimUI Brick `Auto` clock tiers and
    /// BaseOS H700 hybrid CPU governor selection know whether the active system is light 2D or heavy.
    pub fn with_system(mut self, system: impl Into<String>) -> Self {
        self.system = Some(system.into());
        self
    }

    /// Whether this handle has already captured and journaled the original CPU policy state.
    pub(crate) fn has_saved_cpu(&self) -> bool {
        self.cpu_noted && !self.saved.cpu.is_empty()
    }

    /// Where the GPU's devfreq has no `performance` governor (the RG556's kernel: `simple_ondemand` only, which dropped
    /// to 153-686 MHz in scene changes), Performance raises the GPU's `min_freq` to its `max_freq` instead, noted as
    /// ours like every other write and put back by `restore`. Off unless switched on (`rg556_tuning::gpu_floor`).
    pub fn set_gpu_floor(&mut self, on: bool) {
        self.gpu_floor = on;
    }

    fn policies(&self) -> Vec<PathBuf> {
        let dir = self.root.join("sys/devices/system/cpu/cpufreq");
        let mut v: Vec<PathBuf> = std::fs::read_dir(dir)
            .into_iter()
            .flatten()
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.starts_with("policy")))
            .collect();
        v.sort();
        v
    }

    /// The thermal zone the PWM fan is a cooling device of.
    fn fan_zone(&self) -> Option<PathBuf> {
        fan_zone(&self.root)
    }

    /// The `active` trip points of the fan zone, in order: (file name of the temperature, temperature).
    pub(crate) fn active_trips(zone: &Path) -> Vec<(String, String)> {
        let mut v: Vec<(usize, String, String)> = Vec::new();
        for e in std::fs::read_dir(zone).into_iter().flatten().flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            let Some(idx) = name
                .strip_prefix("trip_point_")
                .and_then(|n| n.strip_suffix("_type"))
                .and_then(|n| n.parse::<usize>().ok())
            else {
                continue;
            };
            if read(&e.path()).as_deref() != Some("active") {
                continue;
            }
            let temp_file = format!("trip_point_{idx}_temp");
            if let Some(t) = read(&zone.join(&temp_file)) {
                v.push((idx, temp_file, t));
            }
        }
        v.sort();
        v.into_iter().map(|(_, f, t)| (f, t)).collect()
    }

    /// Writes the whole restore plan (`saved`) atomically. False (and a line on stderr) when it isn't on disk: the
    /// caller then changes nothing.
    fn persist(&self) -> bool {
        let written = serde_json::to_vec_pretty(&self.saved)
            .map_err(std::io::Error::other)
            .and_then(|json| crate::fsutil::write_atomic(&self.restore_file, &json));
        match written {
            Ok(()) => true,
            Err(e) => {
                eprintln!("power: can't write the restore note {}: {e}", self.restore_file.display());
                false
            }
        }
    }

    /// The plan in `self.saved` is on disk, or everything is as before: `before` is what was saved until now.
    /// False: nothing may be written (the caller says what wasn't applied).
    fn journal_or_rollback(&mut self, before: Saved, what: &str) -> bool {
        if !self.note_unread && self.persist() {
            return true;
        }
        self.saved = before;
        self.cpu_noted = false;
        eprintln!("power: {what} not applied: without its restore note it couldn't be undone after a crash");
        false
    }

    /// Notes the governors and limits before the first change (in memory; the caller writes the note).
    fn note_cpu(&mut self) {
        if self.has_saved_cpu() {
            return;
        }
        self.cpu_noted = true;
        for p in self.policies() {
            // Left open by an earlier game: its original counts, not the profile that is still in there.
            if self.saved.cpu.contains_key(&*p.file_name().unwrap().to_string_lossy()) {
                continue;
            }
            if let (Some(gov), Some(max)) = (read(&p.join("scaling_governor")), read(&p.join("scaling_max_freq"))) {
                self.saved.cpu.insert(p.file_name().unwrap().to_string_lossy().into_owned(), (gov, max));
            }
        }
    }

    fn note_fan(&mut self) -> Option<PathBuf> {
        let zone = self.fan_zone()?;
        if self.saved.fan.is_empty() {
            // Smooth fan drives the fan (its backstop is in the trips): these are not the system's trips to note.
            let backstop = crate::fan_curve::BACKSTOP_TRIP.to_string();
            if Self::active_trips(&zone).iter().any(|(_, t)| *t == backstop) {
                return None;
            }
            self.saved.fan_zone = zone.file_name().unwrap().to_string_lossy().into_owned();
            self.saved.fan = Self::active_trips(&zone).into_iter().collect();
        }
        Some(zone)
    }

    /// The game waits behind a dark screen (the TrimUI Brick, where a dark screen is no suspend): every cluster at its lowest speed
    /// (`powersave` under the lowest available limit), noted like any profile so the end of the game puts the originals back.
    /// `set_performance` with the game's profile brings its speed back on waking.
    #[cfg(feature = "brick")]
    pub fn set_dark(&mut self) -> bool {
        if self.not_ours("dark") {
            return false;
        }
        self.take_up_open();
        let before = self.saved.clone();
        self.note_cpu();
        if !self.journal_or_rollback(before, "dark") {
            return false;
        }
        let mut ok = false;
        for p in self.policies() {
            let low = read(&p.join("scaling_available_frequencies"))
                .and_then(|f| f.split_whitespace().filter_map(|v| v.parse::<u64>().ok()).min())
                .or_else(|| read(&p.join("cpuinfo_min_freq")).and_then(|v| v.parse().ok()));
            let Some(low) = low else { continue };
            ok |= write(&p.join("scaling_governor"), "powersave") & write(&p.join("scaling_max_freq"), &low.to_string());
        }
        ok
    }

    /// Applies a CPU profile. Returns false when nothing could be written (or the restore note couldn't be, so
    /// nothing was).
    #[cfg(not(feature = "brick"))]
    pub fn set_performance(&mut self, mode: Performance) -> bool {
        if crate::device::baseos_host() {
            return self.set_performance_baseos(mode);
        }
        self.set_performance_on(mode, crate::device::current().model.is_some_and(|m| m.h700_class()))
    }

    /// Whether BaseOS H700 should select the steady `performance` governor for `mode` given the active
    /// system and boost flags (Fast-Forward, Rewind/Run-Ahead, or native PortMaster/PICO-8 game).
    fn baseos_wants_performance(&self, mode: Performance) -> bool {
        if self.fast_forward_boost {
            return true;
        }
        match mode {
            Performance::Performance => true,
            Performance::Battery => false,
            Performance::Auto => {
                self.native_boost
                    || self.extra_load_boost
                    || self.system.as_deref().is_some_and(baseos_heavy_system)
            }
        }
    }

    /// BaseOS H700 hybrid CPU governor policy:
    /// - Shelf / menu / idle / game exit use dynamic scaling (`schedutil`, fallback `ondemand` + quick
    ///   sampling) at full `cpuinfo_max_freq` (`baseos_shelf_governor` / `Power::restore`).
    /// - Light 2D systems under `Auto` stay on dynamic scaling at full `cpuinfo_max_freq` unless Rewind,
    ///   Run-Ahead, or Fast-Forward is active (which immediately boosts to `performance` @ `cpuinfo_max_freq`).
    /// - Heavy / 3D / arcade systems (`baseos_heavy_system`) and native PortMaster / `pico8_64` games
    ///   under `Auto` (and every system under `Performance`) run on `performance` @ `cpuinfo_max_freq`.
    /// - Explicit `Battery` runs on dynamic scaling with `battery_cap` (temporarily lifted to `performance`
    ///   @ `cpuinfo_max_freq` only while Fast-Forward is active).
    /// The GPU follows with a floor of its own ([`Power::plan_baseos_gpu`]). Returns `false` cleanly when the CPU's sysfs
    /// is missing or read-only.
    pub(crate) fn set_performance_baseos(&mut self, mode: Performance) -> bool {
        self.active_mode = mode;
        if self.not_ours(&format!("performance {}", mode.value())) {
            return false;
        }
        let policies = self.policies();
        if policies.is_empty() {
            return false;
        }
        let gpu_known = self.take_over_floors();
        self.take_up_open();
        let before = self.saved.clone();
        self.note_cpu();
        if self.saved.cpu.is_empty() {
            return false;
        }
        // With a floor of the other start path still in its note, what the GPU has now may be that one: neither noted nor changed.
        let gpu = if gpu_known { self.plan_baseos_gpu(mode) } else { None };
        if !self.journal_or_rollback(before, &format!("performance {}", mode.value())) {
            return false;
        }
        let want_perf = self.baseos_wants_performance(mode);
        let mut ok = false;
        for p in policies {
            let key = p.file_name().unwrap().to_string_lossy().into_owned();
            let Some((_, max)) = self.saved.cpu.get(&key).cloned() else { continue };
            let full = read(&p.join("cpuinfo_max_freq")).unwrap_or_else(|| max.clone());
            let want_max = if mode == Performance::Battery && !self.fast_forward_boost {
                battery_cap(&p, &full)
            } else {
                full
            };
            let max_ok = write(&p.join("scaling_max_freq"), &want_max);
            let gov_ok = if want_perf {
                write(&p.join("scaling_governor"), "performance")
            } else {
                write_dynamic_governor(&p, &self.root)
            };
            ok |= max_ok & gov_ok;
        }
        if let Some((floor, hz)) = gpu {
            if write(&floor, &hz) {
                self.settle(&[floor]);
            } else {
                eprintln!("power: the GPU's lowest clock stays as it is ({} takes no {hz})", floor.display());
            }
        }
        ok
    }

    /// Whether the BaseOS H700 GPU is held at its top clock: heavy systems, native games and a costly picture
    /// (`heavy_picture`) under `Auto`, every system under `Performance`, and Fast-Forward. Never under `Battery`, and not
    /// for Rewind or Run-Ahead, which only cost CPU.
    fn baseos_wants_gpu(&self, mode: Performance) -> bool {
        match mode {
            Performance::Performance => true,
            Performance::Battery => false,
            Performance::Auto => {
                self.fast_forward_boost
                    || self.native_boost
                    || self.heavy_picture
                    || self.system.as_deref().is_some_and(baseos_heavy_system)
            }
        }
    }

    /// The GPU floor `mode` asks for as (file, Hz), noted in `saved` before anything is written: the top clock the kernel
    /// lists, or the floor found before this game once that is no longer wanted. None: nothing to write.
    fn plan_baseos_gpu(&mut self, mode: Performance) -> Option<(PathBuf, String)> {
        let floor = self.root.join(BASEOS_GPU).join("min_freq");
        let rel = format!("{BASEOS_GPU}/min_freq");
        let noted = self.saved.ours.get(&rel).map(|(_, original)| original.clone());
        if !self.baseos_wants_gpu(mode) {
            // The note keeps the pair: a crash before this write still finds the floor ours and undoes it.
            return noted.map(|original| (floor, original));
        }
        let top = gpu_top(&self.root.join(BASEOS_GPU))?;
        let original = noted.or_else(|| read(&floor))?;
        self.note_ours(rel, &top, &original);
        Some((floor, top))
    }

    /// On BaseOS H700, lifts the CPU governor to `performance` while Fast-Forward is active and returns to the
    /// core's configured profile once Fast-Forward ends. No-op off BaseOS or when unchanged (zero per-frame sysfs I/O).
    pub fn set_fast_forward(&mut self, active: bool) -> bool {
        self.set_fast_forward_for_host(active, crate::device::baseos_host())
    }

    pub(crate) fn set_fast_forward_for_host(&mut self, active: bool, is_baseos: bool) -> bool {
        if !is_baseos || self.fast_forward_boost == active {
            return false;
        }
        self.fast_forward_boost = active;
        self.set_performance_baseos(self.active_mode)
    }

    /// On BaseOS H700, holds the GPU at its top clock under `Auto` while the picture needs it ([`baseos_heavy_picture`])
    /// and lets it go when that ends. No-op off BaseOS or when the clock wanted stays the same (zero per-frame sysfs I/O).
    pub fn set_heavy_picture(&mut self, heavy: bool) -> bool {
        self.set_heavy_picture_for_host(heavy, crate::device::baseos_host())
    }

    pub(crate) fn set_heavy_picture_for_host(&mut self, heavy: bool, is_baseos: bool) -> bool {
        if !is_baseos || self.heavy_picture == heavy {
            return false;
        }
        let before = self.baseos_wants_gpu(self.active_mode);
        self.heavy_picture = heavy;
        if before == self.baseos_wants_gpu(self.active_mode) {
            return false;
        }
        self.set_performance_baseos(self.active_mode)
    }

    /// Updates the cached Rewind / Run-Ahead boost flag without touching sysfs (used right before
    /// `set_performance_baseos` when both `performance` and Rewind/Run-Ahead change together).
    pub(crate) fn set_extra_load_flag(&mut self, active: bool) {
        self.extra_load_boost = active;
    }

    /// On BaseOS H700, boosts light-2D `Auto` games to `performance` while Rewind or Run-Ahead is enabled
    /// and returns to dynamic scaling when both are off. No-op off BaseOS or when the effective governor
    /// does not change (zero per-frame sysfs I/O).
    pub fn set_extra_load(&mut self, active: bool) -> bool {
        self.set_extra_load_for_host(active, crate::device::baseos_host())
    }

    pub(crate) fn set_extra_load_for_host(&mut self, active: bool, is_baseos: bool) -> bool {
        if !is_baseos || self.extra_load_boost == active {
            return false;
        }
        let before = self.baseos_wants_performance(self.active_mode);
        self.extra_load_boost = active;
        let after = self.baseos_wants_performance(self.active_mode);
        if before == after {
            return false;
        }
        self.set_performance_baseos(self.active_mode)
    }

    #[allow(dead_code)]
    fn set_performance_on(&mut self, mode: Performance, h700: bool) -> bool {
        if self.not_ours(&format!("performance {}", mode.value())) {
            return false;
        }
        // H700 games bypass runemu.sh: Auto and Battery keep the existing full-speed game profile.
        // Battery saves in menus/idle, not by imposing a half-speed cap while audio must meet deadlines.
        // Preserve the kernel's maximum (no overclock), and journal/restore through the existing lease.
        let mode = if h700 && matches!(mode, Performance::Auto | Performance::Battery) {
            Performance::Performance
        } else { mode };
        self.take_up_open();
        if mode == Performance::Auto && self.saved.cpu.is_empty() {
            return true; // never touched: nothing to undo
        }
        let before = self.saved.clone();
        self.note_cpu();
        // Auto writes the originals back: that needs no note. Anything else does, before the first write.
        if mode != Performance::Auto && !self.journal_or_rollback(before, &format!("performance {}", mode.value())) {
            return false;
        }
        let mut ok = false;
        for p in self.policies() {
            let key = p.file_name().unwrap().to_string_lossy().into_owned();
            let Some((gov, max)) = self.saved.cpu.get(&key).cloned() else { continue };
            let (want_gov, want_max) = match mode {
                Performance::Auto => (gov, max),
                Performance::Performance => ("performance".to_string(), max),
                Performance::Battery => (gov, battery_cap(&p, &max)),
            };
            // Raising the limit first lets a governor change to `performance` take its full effect.
            ok |= write(&p.join("scaling_max_freq"), &want_max) & write(&p.join("scaling_governor"), &want_gov);
        }
        ok
    }

    #[cfg(feature = "brick")]
    pub fn set_performance(&mut self, mode: Performance) -> bool {
        if crate::device::baseos_host() {
            return self.set_performance_baseos(mode);
        }
        self.set_performance_brick(mode, crate::device::brick())
    }

    /// TrimUI Brick CPU profile application (separated so host tests can verify sysfs writes with a mock root).
    #[cfg(any(feature = "brick", test))]
    fn set_performance_brick(&mut self, mode: Performance, is_brick: bool) -> bool {
        if self.not_ours(&format!("performance {}", mode.value())) {
            return false;
        }
        self.take_up_open();
        if !is_brick && mode == Performance::Auto && self.saved.cpu.is_empty() {
            return true; // never touched: nothing to undo
        }
        let before = self.saved.clone();
        self.note_cpu();
        // On Brick even Auto writes `performance` + a per-system frequency cap, so journal before the first write.
        let needs_journal = is_brick || mode != Performance::Auto;
        if needs_journal && !self.journal_or_rollback(before, &format!("performance {}", mode.value())) {
            return false;
        }
        let mut ok = false;
        for p in self.policies() {
            let key = p.file_name().unwrap().to_string_lossy().into_owned();
            let Some((gov, max)) = self.saved.cpu.get(&key).cloned() else { continue };
            let (want_gov, want_max) = if is_brick {
                match mode {
                    Performance::Performance => ("performance".to_string(), max),
                    Performance::Auto => match self.system.as_deref().and_then(brick_auto_target_khz) {
                        Some(target) => ("performance".to_string(), freq_at_least(&p, &max, target)),
                        None => ("performance".to_string(), max),
                    },
                    Performance::Battery => {
                        let target = self
                            .system
                            .as_deref()
                            .and_then(brick_auto_target_khz)
                            .map_or(BRICK_BATTERY_KHZ, |auto| auto.min(BRICK_BATTERY_KHZ));
                        ("performance".to_string(), freq_at_least(&p, &max, target))
                    }
                }
            } else {
                match mode {
                    Performance::Auto => (gov, max),
                    Performance::Performance => ("performance".to_string(), max),
                    Performance::Battery => (gov, battery_cap(&p, &max)),
                }
            };
            // Setting the limit first lets a governor change to `performance` take full effect immediately.
            ok |= write(&p.join("scaling_max_freq"), &want_max) & write(&p.join("scaling_governor"), &want_gov);
        }
        ok
    }

    /// Applies a fan profile (the trip temperatures of the fan's thermal zone).
    pub fn set_fan(&mut self, fan: Fan) -> bool {
        if self.not_ours(&format!("fan {}", fan.value())) {
            return false;
        }
        self.take_up_open();
        self.apply_fan(fan)
    }

    fn apply_fan(&mut self, fan: Fan) -> bool {
        if crate::device::rocknix_cooling(&self.root) {
            return true;
        }
        if fan == Fan::Auto && self.saved.fan.is_empty() {
            return true;
        }
        let before = self.saved.clone();
        let Some(zone) = self.note_fan() else { return false };
        if fan != Fan::Auto && !self.journal_or_rollback(before, &format!("fan {}", fan.value())) {
            return false;
        }
        let originals = self.saved.fan.clone();
        let now = Self::active_trips(&zone);
        let mut ok = !now.is_empty();
        for (i, (file, _)) in now.iter().enumerate() {
            let want = match fan.trips() {
                Some(t) => t.get(i).map(|v| v.to_string()),
                None => originals.get(file).cloned(),
            };
            if let Some(v) = want {
                ok &= write(&zone.join(file), &v);
            }
        }
        ok
    }

    /// The GPU's devfreq devices (`/sys/class/devfreq/3d00000.gpu` on the SM8250).
    fn gpus(&self) -> Vec<PathBuf> {
        let mut v: Vec<PathBuf> = std::fs::read_dir(self.root.join("sys/class/devfreq"))
            .into_iter()
            .flatten()
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.file_name().is_some_and(|n| n.to_string_lossy().contains("gpu")))
            .collect();
        v.sort();
        v
    }

    fn note_gpu(&mut self) {
        if !self.saved.gpu.is_empty() {
            return;
        }
        for g in self.gpus() {
            if let Some(gov) = read(&g.join("governor")) {
                self.saved.gpu.insert(g.file_name().unwrap().to_string_lossy().into_owned(), gov);
            }
        }
    }

    /// Notes `value` for `file` (below the root) as ours, with what was there before; written once the note is.
    fn plan_ours(&mut self, plan: &mut Vec<(PathBuf, String)>, file: PathBuf, value: &str, original: &str) {
        let rel = file.strip_prefix(&self.root).unwrap_or(&file).to_string_lossy().into_owned();
        self.note_ours(rel, value, original);
        plan.push((file, value.to_string()));
    }

    /// `value` for `rel` as ours. An original noted before stays, and so does a value of ours that `value` has yet to replace.
    fn note_ours(&mut self, rel: String, value: &str, original: &str) {
        let (wrote, original) = self.saved.ours.entry(rel.clone()).or_insert_with(|| (value.to_string(), original.to_string()));
        if wrote == value {
            return;
        }
        let old = std::mem::replace(wrote, value.to_string());
        let old = (old != *original).then_some(old);
        let mut earlier = self.saved.earlier.remove(&rel).unwrap_or_default();
        earlier.retain(|v| v != value && Some(v) != old.as_ref());
        earlier.extend(old);
        if !earlier.is_empty() {
            self.saved.earlier.insert(rel, earlier);
        }
    }

    /// `files` hold what was planned last: what we wrote there before is no longer ours, in the note either.
    fn settle(&mut self, files: &[PathBuf]) {
        let mut changed = false;
        for f in files {
            let rel = f.strip_prefix(&self.root).unwrap_or(f).to_string_lossy().into_owned();
            changed |= self.saved.earlier.remove(&rel).is_some();
        }
        if changed {
            let _ = self.persist();
        }
    }

    /// A standalone emulator's game (PS2, GameCube, Wii, 3DS), after runemu.sh has set ROCKNIX's governor:
    /// Performance puts the big and prime clusters (every cpufreq policy but the first, the little one) and the
    /// GPU on `performance`; Battery caps those clusters like `set_performance`; Auto is what we found. The GPU
    /// stays under its own `max_freq` (pocket-ui's stock cap, `system_ctl::cap_gpu_if_unset`).
    pub fn set_standalone(&mut self, mode: Performance) -> bool {
        self.set_guest(mode, false)
    }

    /// A PortMaster port (`port_perf`), once its own process runs and runemu.sh has set ROCKNIX's governor: as
    /// [`Power::set_standalone`], except that Battery caps every cluster, the little one too, as pocket-core's Battery
    /// does. On BaseOS H700, delegates to the BaseOS in-game policy (`performance` at full clock for Auto/Performance,
    /// dynamic scaling with `battery_cap` for Battery).
    pub fn set_port(&mut self, mode: Performance) -> bool {
        self.set_guest(mode, true)
    }

    /// Host-parameterized variant of [`Power::set_port`] so tests can verify BaseOS native games offline.
    pub(crate) fn set_port_for_host(&mut self, mode: Performance, is_baseos: bool) -> bool {
        if is_baseos {
            self.native_boost = true;
            return self.set_performance_baseos(mode);
        }
        self.set_port(mode)
    }

    /// `set_standalone` and `set_port`: what is written is noted as ours, so `restore` only undoes what nobody changed since.
    /// The whole plan (every file, what goes in, what was there) is noted and written to the note first; only then
    /// is sysfs touched, so a crash at any point leaves a note that undoes all of it.
    fn set_guest(&mut self, mode: Performance, battery_caps_all: bool) -> bool {
        if crate::device::baseos_host() {
            self.native_boost = true;
            return self.set_performance_baseos(mode);
        }
        self.set_guest_on(mode, battery_caps_all, crate::device::current().model.is_some_and(|m| m.h700_class()))
    }

    fn set_guest_on(&mut self, mode: Performance, battery_caps_all: bool, h700: bool) -> bool {
        if self.not_ours(&format!("performance {}", mode.value())) {
            return false;
        }
        // runemu.sh has already chosen the game's governor. H700 Battery retains it and its existing limit.
        let mode = if h700 && mode == Performance::Battery { Performance::Auto } else { mode };
        self.take_up_open();
        let before = self.saved.clone();
        self.note_cpu();
        self.note_gpu();
        self.saved.standalone = true;
        let policies = self.policies();
        let skip = usize::from(policies.len() > 1 && !(battery_caps_all && mode == Performance::Battery));
        // Per cluster: the limit, then the governor (raising the limit first lets `performance` take full effect).
        let mut clusters = Vec::new();
        for p in policies.into_iter().skip(skip) {
            let key = p.file_name().unwrap().to_string_lossy().into_owned();
            let Some((gov, max)) = self.saved.cpu.get(&key).cloned() else { continue };
            let (want_gov, want_max) = match mode {
                Performance::Auto => (gov.clone(), max.clone()),
                Performance::Performance => ("performance".to_string(), max.clone()),
                Performance::Battery => (gov.clone(), battery_cap(&p, &max)),
            };
            let mut pair = Vec::new();
            self.plan_ours(&mut pair, p.join("scaling_max_freq"), &want_max, &max);
            self.plan_ours(&mut pair, p.join("scaling_governor"), &want_gov, &gov);
            clusters.push(pair);
        }
        let mut gpus = Vec::new();
        for (dev, gov) in self.saved.gpu.clone() {
            let dir = self.root.join("sys/class/devfreq").join(&dev);
            let no_performance = read(&dir.join("available_governors")).is_some_and(|a| !a.split_whitespace().any(|g| g == "performance"));
            // min_freq as found before this game: a floor of ours from an earlier switch in it is not the original.
            let floor = dir.join("min_freq");
            let rel = floor.strip_prefix(&self.root).unwrap_or(&floor).to_string_lossy().into_owned();
            let noted = self.saved.ours.get(&rel).map(|(_, original)| original.clone());
            if mode == Performance::Performance && self.gpu_floor && no_performance {
                // The floor instead of a governor the kernel hasn't got (`set_gpu_floor`).
                if let (Some(min), Some(max)) = (noted.or_else(|| read(&floor)), read(&dir.join("max_freq"))) {
                    self.plan_ours(&mut gpus, floor, &max, &min);
                }
                continue;
            }
            // A floor of ours from an earlier Performance in this game goes when the game switches to Battery or Auto.
            // The note keeps (floor, original): a crash before this write still finds the floor ours and undoes it.
            if let Some(original) = noted {
                gpus.push((floor, original));
            }
            let want = if mode == Performance::Performance { "performance" } else { gov.as_str() };
            self.plan_ours(&mut gpus, dir.join("governor"), want, &gov);
        }
        if !self.journal_or_rollback(before, &format!("performance {}", mode.value())) {
            return false;
        }
        let mut ok = false;
        let mut done = Vec::new();
        let mut put = |f: PathBuf, v: String| {
            let ok = write(&f, &v);
            if ok {
                done.push(f);
            }
            ok
        };
        for pair in clusters {
            ok |= pair.into_iter().fold(true, |all, (f, v)| put(f, v) & all);
        }
        for (f, v) in gpus {
            ok &= put(f, v);
        }
        self.settle(&done);
        ok
    }

    /// Puts back everything we changed. After a standalone game only what is still as we wrote it: runemu.sh puts
    /// ROCKNIX's own governors back when the emulator ends, and those stay. The note goes only when everything is
    /// back; otherwise what is still open stays in it for the next `recover` or game (and the log says so). True when
    /// all is back. Without the lease nothing is this game's to put back, and a note that is there may be the other's.
    pub fn restore(&mut self) -> bool {
        if self.no_lease {
            return false;
        }
        // The last chance with the lease; what is still in the other note then stays there for the next start or `recover`.
        let mut ok = self.take_over_floors();
        self.floors_elsewhere.clear();
        if self.saved == Saved::default() {
            // Nothing of this game's; a note that is there all the same is what one before couldn't put back.
            match self.noted_on_disk() {
                Ok(open) => self.saved = open.unwrap_or_default(),
                Err(_) => ok = false,
            }
        }
        ok &= self.saved == Saved::default() || self.undo();
        self.saved = Saved::default();
        self.cpu_noted = false;
        ok
    }

    /// The plan in the note, if there is one that isn't damaged. An error when it can't be read now.
    fn noted_on_disk(&self) -> std::io::Result<Option<Saved>> {
        Ok(note_text(&self.restore_file)?.and_then(|t| serde_json::from_str(&t).ok()))
    }

    /// Whether a GPU floor still waits in another note: [`Power::restore`] tries it once more, so whoever has the lease keeps it until then.
    pub(crate) fn floor_waits(&self) -> bool {
        !self.floors_elsewhere.is_empty()
    }

    /// A game's start, before it notes anything: undoes what a killed run left in this note ([`Power::recover`]), and with the
    /// `lease` also a GPU floor that a game of the other start path left open in one of `others`. What can't be put back now
    /// either stays in this note, and the game takes it over whatever its profile. A note in `others` that can't be moved yet is
    /// tried again at each profile this handle applies and at its `restore`. True when there was something to undo.
    ///
    /// Without the `lease` the game before still runs or is still putting back: its clocks and notes are its own, in this start path's
    /// file too. Nothing is looked at, and this handle writes nothing until it is called again with the lease.
    pub fn start_after(&mut self, lease: Option<&Lease>, others: &[&Path]) -> bool {
        self.no_lease = lease.is_none();
        if self.no_lease {
            return false;
        }
        self.floors_elsewhere = others.iter().map(|o| o.to_path_buf()).collect();
        self.take_over_floors();
        self.recover()
    }

    /// [`Power::inherit_gpu_floor`] from every note still waiting for it. True when none is left.
    fn take_over_floors(&mut self) -> bool {
        let mut waiting = std::mem::take(&mut self.floors_elsewhere);
        waiting.retain(|other| !self.inherit_gpu_floor(other));
        self.floors_elsewhere = waiting;
        self.floors_elsewhere.is_empty()
    }

    /// Moves the BaseOS GPU's floor from the note `other` into this one: written here first, so a crash in between leaves it in
    /// both and never in none. The rest of `other` stays where it is. False when it couldn't be moved now: `other` still has it.
    fn inherit_gpu_floor(&mut self, other: &Path) -> bool {
        let rel = format!("{BASEOS_GPU}/min_freq");
        let mut left = Power::with_root(&self.root, other);
        left.saved = match note_text(other) {
            Ok(text) => text.and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default(),
            Err(e) => {
                eprintln!("power: {} can't be read now ({e}); the GPU's lowest clock stays as it is", other.display());
                return false;
            }
        };
        let Some((mut wrote, mut original)) = left.saved.ours.remove(&rel) else { return true };
        let mut earlier = left.saved.earlier.remove(&rel).unwrap_or_default();
        // A game that already plays has its note in memory too, and goes on with it.
        let before = self.saved.clone();
        let playing = before != Saved::default();
        if !playing {
            match note_text(&self.restore_file).map(|t| t.map(|t| serde_json::from_str(&t))) {
                Ok(Some(Ok(saved))) => self.saved = saved,
                Ok(None) => {}
                Ok(Some(Err(_))) => {
                    // A damaged note of our own: kept aside, and the floor is not guessed, `other` knows it.
                    self.recover_for_host(false);
                }
                Err(_) => return false,
            }
        }
        if let Some((mine, before)) = self.saved.ours.remove(&rel) {
            // In both: a value of the other game's is not what was there before the two of them.
            if before != wrote && !earlier.contains(&before) {
                original = before;
            }
            earlier.push(std::mem::replace(&mut wrote, mine));
            earlier.extend(self.saved.earlier.remove(&rel).unwrap_or_default());
            earlier.sort();
            earlier.dedup();
            earlier.retain(|v| *v != wrote);
        }
        self.saved.ours.insert(rel.clone(), (wrote, original));
        if !earlier.is_empty() {
            self.saved.earlier.insert(rel, earlier);
        }
        let taken = self.persist() || self.persist();
        if !taken || !playing {
            self.saved = before;
        }
        if !taken {
            return false;
        }
        println!("power: the GPU's lowest clock from before {} is this game's to put back", other.display());
        if left.saved == Saved::default() {
            let _ = std::fs::remove_file(other);
        } else {
            let _ = left.persist();
        }
        true
    }

    /// Before this game notes anything: what an earlier one couldn't put back is tried once more, and what is still open
    /// becomes part of this game's plan, so its note never replaces the only record of those originals.
    fn take_up_open(&mut self) {
        self.note_unread = false;
        if self.saved != Saved::default() {
            return;
        }
        match self.noted_on_disk() {
            Ok(Some(open)) => {
                self.saved = open;
                self.undo();
            }
            Ok(None) => {}
            Err(e) => {
                eprintln!("power: {} can't be read now ({e}); nothing is noted over it", self.restore_file.display());
                self.note_unread = true;
            }
        }
    }

    /// Undoes `saved`; what isn't back stays in it and in the note, which goes when nothing is left. True when all is back.
    fn undo(&mut self) -> bool {
        let mut open = Saved::default();
        // Everything a standalone game or port changed, or the GPU's floor on BaseOS H700.
        for (rel, (wrote, original)) in std::mem::take(&mut self.saved.ours) {
            let earlier = self.saved.earlier.remove(&rel).unwrap_or_default();
            if wrote == original && earlier.is_empty() {
                continue;
            }
            let file = self.root.join(&rel);
            let back = match read(&file) {
                Some(now) if now != original && (now == wrote || earlier.contains(&now)) => write(&file, &original),
                // The original, or somebody else's since.
                Some(_) => true,
                // Whose value is in there can't be told now.
                None => false,
            };
            if !back {
                if !earlier.is_empty() {
                    open.earlier.insert(rel.clone(), earlier);
                }
                open.ours.insert(rel, (wrote, original));
            }
        }
        if !self.saved.standalone && !self.saved.cpu.is_empty() {
            let mut restored_ondemand = false;
            for p in self.policies() {
                let key = p.file_name().unwrap().to_string_lossy().into_owned();
                if let Some((gov, max)) = self.saved.cpu.get(&key) {
                    if !(write(&p.join("scaling_max_freq"), max) & write(&p.join("scaling_governor"), gov)) {
                        open.cpu.insert(key, (gov.clone(), max.clone()));
                    }
                    restored_ondemand |= gov == "ondemand";
                }
            }
            if restored_ondemand {
                let _ = quick_ondemand(&self.root);
            }
        }
        if !self.apply_fan(Fan::Auto) {
            open.fan_zone = std::mem::take(&mut self.saved.fan_zone);
            open.fan = std::mem::take(&mut self.saved.fan);
        }
        self.saved = open;
        if self.saved == Saved::default() {
            let _ = std::fs::remove_file(&self.restore_file);
            return true;
        }
        // Not written: the note as it was has all of it too.
        let _ = self.persist();
        eprintln!("power: not everything went back; {} stays for the next try", self.restore_file.display());
        false
    }

    /// After a crash: undoes what a previous pocket-core (or port, or big game) left behind, if anything. A damaged
    /// note is never just deleted: it is kept as `<note>.bad` and the CPU goes to safe settings
    /// ([`SAFE_GOVERNOR`], every cluster's full speed), since what it held is unknown. One whose read fails is not damaged:
    /// it stays where it is, and so does everything else, until it reads again. True when something was undone.
    pub fn recover(&mut self) -> bool {
        self.recover_for_host(crate::device::baseos_host())
    }

    pub(crate) fn recover_for_host(&mut self, is_baseos: bool) -> bool {
        if self.no_lease {
            return false;
        }
        let text = match note_text(&self.restore_file) {
            Ok(Some(t)) => t,
            Ok(None) => return false,
            Err(e) => {
                eprintln!("power: {} can't be read now ({e}); it stays for the next try", self.restore_file.display());
                return false;
            }
        };
        match serde_json::from_str::<Saved>(&text) {
            Ok(saved) => {
                self.saved = saved;
                self.undo();
                self.saved = Saved::default();
                self.cpu_noted = false;
                true
            }
            Err(e) => {
                let bad = PathBuf::from(format!("{}.bad", self.restore_file.display()));
                let kept = std::fs::rename(&self.restore_file, &bad).is_ok();
                let ok = self.safe_defaults(is_baseos && self.may_hold_gpu_floor(&text));
                eprintln!(
                    "power: {} can't be read ({e}); {}; the CPU goes back to {SAFE_GOVERNOR} at full speed{}",
                    self.restore_file.display(),
                    if kept { format!("kept as {}", bad.display()) } else { "left where it is".to_string() },
                    if ok { "" } else { " (not every write worked)" }
                );
                true
            }
        }
    }

    /// Whether a note that doesn't read may be of a BaseOS game that raised the GPU's floor: not pocket-ui's fan note, and not one
    /// without a CPU profile, which every BaseOS game that touches the GPU notes with it.
    fn may_hold_gpu_floor(&self, text: &str) -> bool {
        let compact: String = text.chars().filter(|c| !c.is_whitespace()).collect();
        self.restore_file.file_name() != Path::new(OUTSIDE_RESTORE_FILE).file_name() && !compact.starts_with(r#"{"cpu":{}"#)
    }

    /// Every cluster on [`SAFE_GOVERNOR`] with its full speed allowed (`cpuinfo_max_freq`); with `gpu_floor` a GPU held at its top
    /// clock let go too. True when all worked.
    fn safe_defaults(&self, gpu_floor: bool) -> bool {
        let mut ok = true;
        for p in self.policies() {
            if let Some(top) = read(&p.join("cpuinfo_max_freq")) {
                ok &= write(&p.join("scaling_max_freq"), &top);
            }
            ok &= write(&p.join("scaling_governor"), SAFE_GOVERNOR);
        }
        // After a BaseOS game a floor at the top clock is ours; 0 is the kernel's own "no floor".
        let gpu = self.root.join(BASEOS_GPU);
        if gpu_floor && gpu_top(&gpu).is_some_and(|top| read(&gpu.join("min_freq")) == Some(top)) {
            ok &= write(&gpu.join("min_freq"), "0");
        }
        ok
    }
}

/// The thermal zone below `root` the PWM fan is a cooling device of (also `fan_curve`'s).
pub(crate) fn fan_zone(root: &Path) -> Option<PathBuf> {
    let dir = root.join("sys/class/thermal");
    let mut zones: Vec<PathBuf> = std::fs::read_dir(dir).ok()?.flatten().map(|e| e.path()).filter(|p| p.file_name().is_some_and(|n| n.to_string_lossy().starts_with("thermal_zone"))).collect();
    zones.sort();
    zones.into_iter().find(|z| {
        std::fs::read_dir(z).into_iter().flatten().flatten().any(|e| {
            let name = e.file_name();
            let name = name.to_string_lossy();
            name.starts_with("cdev") && !name.contains('_') && read(&e.path().join("type")).as_deref() == Some("pwm-fan")
        })
    })
}

/// The fan zone's `active` trip temperatures now, in millidegrees and in order (read only; the live readout of
/// Settings > Performance & fan shows the first as "starts at").
pub fn fan_trips(root: &Path) -> Vec<i64> {
    fan_zone(root).map(|z| Power::active_trips(&z).into_iter().filter_map(|(_, t)| t.parse().ok()).collect()).unwrap_or_default()
}

/// The highest clock the devfreq device `gpu` lists that its own `max_freq` allows (0 there: no limit, as BaseOS 4.9.170
/// says it). None without a list: no clock is ever guessed.
fn gpu_top(gpu: &Path) -> Option<String> {
    let limit = read(&gpu.join("max_freq")).and_then(|m| m.parse::<u64>().ok()).filter(|m| *m > 0);
    read(&gpu.join("available_frequencies"))?
        .split_whitespace()
        .filter_map(|f| f.parse::<u64>().ok())
        .filter(|f| *f > 0 && limit.is_none_or(|m| *f <= m))
        .max()
        .map(|f| f.to_string())
}

/// Battery cap on the TrimUI Brick (A133P, one cluster, 408 MHz to 2.0 GHz): steady `performance`
/// under 1.416 GHz (or the system's Auto tier when already lower), avoiding `ondemand` audio crackles.
#[cfg(any(feature = "brick", test))]
const BRICK_BATTERY_KHZ: u64 = 1_416_000;

/// Whether the picture alone needs the H700's GPU at its top clock: a costly Look on a picture of more than 480 lines, which
/// is a TV (a panel mounted upright counts its short side).
pub fn baseos_heavy_picture(effect: crate::video_program::Effect, (w, h): (u32, u32)) -> bool {
    use crate::video_program::Effect;
    matches!(effect, Effect::PixelTransparency | Effect::Trinitron) && w.min(h) > 480
}

/// Systems that always run on `performance` at full clock under BaseOS H700 `Performance::Auto`.
/// Light 2D systems (GB/GBC/GBA/NES/SNES/Mega Drive/PCE/NGP/WonderSwan/FAKE-08 PICO-8, etc.) stay on
/// dynamic scaling (`schedutil` / `ondemand` + quick sampling at full ceiling) under `Auto` unless Rewind,
/// Run-Ahead, Fast-Forward, or explicit `Performance` is active.
pub fn baseos_heavy_system(system: &str) -> bool {
    matches!(
        system.to_ascii_lowercase().as_str(),
        "psx"
            | "ps1"
            | "playstation"
            | "n64"
            | "dreamcast"
            | "dc"
            | "psp"
            | "saturn"
            | "nds"
            | "ndsiware"
            | "naomi"
            | "atomiswave"
            | "arcade"
            | "fbneo"
            | "fbn"
            | "fba"
            | "mame"
            | "cps1"
            | "cps2"
            | "cps3"
            | "neogeo"
            | "neocd"
            | "sega32x"
            | "32x"
            | "3do"
            | "pc98"
            | "pc-9800"
            | "dos"
            | "pc"
            | "scummvm"
            | "ports"
    )
}

/// Target CPU clock (kHz) for `Performance::Auto` on the TrimUI Brick (Allwinner A133P).
/// Keeps the steady `performance` governor while avoiding pinning light and mid-weight 2D systems
/// to the 2.0 GHz peak. Returns `None` for 3D, heavy, or unknown systems so they use full speed.
pub fn brick_auto_target_khz(system: &str) -> Option<u64> {
    match system.to_ascii_lowercase().as_str() {
        "gb" | "gbc" | "sgb" | "nes" | "famicom" | "fds" | "sms" | "mastersystem"
        | "gamegear" | "gg" | "sg-1000" | "sg1000" | "pce" | "pcengine" | "pcenginecd"
        | "turbografx16" | "tg16" | "tg-cd" | "supergrafx" | "ngp" | "ngpc"
        | "wonderswan" | "wonderswancolor" | "atarilynx" | "lynx" | "atari2600"
        | "atari7800" | "colecovision" | "intellivision" | "msx" | "msx2" | "pokemini"
        | "virtualboy" | "pico-8" | "pico8" | "tic-80" | "tic80" => Some(1_200_000),
        "gba" | "snes" | "sfc" | "superfamicom" | "megadrive" | "megadrivejp" | "genesis"
        | "segacd" | "megacd" | "megacdjp" | "sega32x" | "psx" | "ps1" | "fbn" | "fbneo" | "mame"
        | "arcade" | "neogeo" | "cps1" | "cps2" | "cps3" | "dos" | "pc" | "scummvm"
        | "amiga" | "amiga1200" => Some(1_608_000),
        _ => None,
    }
}

/// Lowest available frequency `>= target_khz` (bounded by `current_max`), falling back to `target_khz`
/// clamped to `current_max` when `scaling_available_frequencies` is absent.
#[cfg(any(feature = "brick", test))]
fn freq_at_least(policy: &Path, current_max: &str, target_khz: u64) -> String {
    let max_khz = current_max.parse::<u64>().ok();
    let freqs: Vec<u64> = read(&policy.join("scaling_available_frequencies"))
        .map(|s| s.split_whitespace().filter_map(|f| f.parse().ok()).collect())
        .unwrap_or_default();
    if let Some(chosen) = freqs
        .into_iter()
        .filter(|&f| f >= target_khz && max_khz.is_none_or(|m| f <= m))
        .min()
    {
        return chosen.to_string();
    }
    match max_khz {
        Some(m) => target_khz.min(m).to_string(),
        None => current_max.to_string(),
    }
}

/// `scaling_max_freq` for Battery: the lowest available frequency that is at least `BATTERY_SHARE` of the top one.
fn battery_cap(policy: &Path, current_max: &str) -> String {
    let top: u64 = read(&policy.join("cpuinfo_max_freq")).and_then(|s| s.parse().ok()).or_else(|| current_max.parse().ok()).unwrap_or(0);
    let want = (top as f64 * BATTERY_SHARE) as u64;
    let freqs: Vec<u64> = read(&policy.join("scaling_available_frequencies")).map(|s| s.split_whitespace().filter_map(|f| f.parse().ok()).collect()).unwrap_or_default();
    freqs.into_iter().filter(|f| *f >= want).min().map_or_else(|| current_max.to_string(), |f| f.to_string())
}

/// A fake sysfs for tests here and in `perf_fan`: three cpufreq clusters and the SM8250's fan zone (`hot` and
/// `critical` first, then the six `active` trips of ROCKNIX's quiet profile, then a `passive` one).
#[cfg(test)]
pub(crate) mod fake {
    use super::*;
    use crate::testutil::TestDir;

    pub struct Fake(pub crate::testutil::TestDir);

    impl Fake {
        pub fn new(name: &str) -> Fake {
            let root = TestDir::new(&format!("power-{name}"));
            for (p, gov, freqs) in [("policy0", "ondemand", "300000 979200 1804800"), ("policy4", "ondemand", "710400 1286400 1382400 2419200"), ("policy7", "schedutil", "844800 1401600 1516800 2841600")] {
                let d = root.join("sys/devices/system/cpu/cpufreq").join(p);
                std::fs::create_dir_all(&d).unwrap();
                let top = freqs.split(' ').next_back().unwrap();
                std::fs::write(d.join("scaling_governor"), format!("{gov}\n")).unwrap();
                std::fs::write(d.join("scaling_max_freq"), format!("{top}\n")).unwrap();
                std::fs::write(d.join("cpuinfo_max_freq"), format!("{top}\n")).unwrap();
                std::fs::write(d.join("scaling_available_frequencies"), format!("{freqs} \n")).unwrap();
            }
            // thermal_zone6 drives the fan (cdev0..cdev5 are all the pwm-fan); thermal_zone2 does not.
            let z = root.join("sys/class/thermal/thermal_zone6");
            std::fs::create_dir_all(&z).unwrap();
            let other = root.join("sys/class/thermal/thermal_zone2/cdev0");
            std::fs::create_dir_all(&other).unwrap();
            std::fs::write(other.join("type"), "cpufreq-cpu0\n").unwrap();
            for i in 0..6 {
                let c = z.join(format!("cdev{i}"));
                std::fs::create_dir_all(&c).unwrap();
                std::fs::write(c.join("type"), "pwm-fan\n").unwrap();
                std::fs::write(z.join(format!("cdev{i}_trip_point")), "2\n").unwrap();
            }
            for (i, (kind, t)) in [("hot", 90000), ("critical", 110000), ("active", 52000), ("active", 62000), ("active", 69000), ("active", 75000), ("active", 80000), ("active", 85000), ("passive", 95000)].iter().enumerate() {
                std::fs::write(z.join(format!("trip_point_{i}_type")), format!("{kind}\n")).unwrap();
                std::fs::write(z.join(format!("trip_point_{i}_temp")), format!("{t}\n")).unwrap();
            }
            Fake(root)
        }

        pub fn power(&self) -> Power {
            Power::with_root(&self.0, self.0.join("restore.json"))
        }

        pub fn cpu(&self, policy: &str, file: &str) -> String {
            read(&self.0.join("sys/devices/system/cpu/cpufreq").join(policy).join(file)).unwrap()
        }

        pub fn trip(&self, i: usize) -> String {
            read(&self.0.join(format!("sys/class/thermal/thermal_zone6/trip_point_{i}_temp"))).unwrap()
        }
    }

    /// `min_freq` can't be read for a moment (a folder in its place, which fails for root too); what it held comes back with [`readable`].
    pub fn unreadable(gpu: &Path) {
        std::fs::rename(gpu.join("min_freq"), gpu.join("held")).unwrap();
        std::fs::create_dir(gpu.join("min_freq")).unwrap();
    }

    pub fn readable(gpu: &Path) {
        std::fs::remove_dir(gpu.join("min_freq")).unwrap();
        std::fs::rename(gpu.join("held"), gpu.join("min_freq")).unwrap();
    }

    static FAILING_NOTES: std::sync::Mutex<Vec<PathBuf>> = std::sync::Mutex::new(Vec::new());

    /// The next read of this note fails, once.
    pub fn fail_next_read(note: &Path) {
        FAILING_NOTES.lock().unwrap().push(note.to_path_buf());
    }

    static UNREADABLE_NOTES: std::sync::Mutex<Vec<PathBuf>> = std::sync::Mutex::new(Vec::new());

    /// Every read of this note fails until [`note_readable`]; it can still be seen, moved and written.
    pub fn note_unreadable(note: &Path) {
        UNREADABLE_NOTES.lock().unwrap().push(note.to_path_buf());
    }

    pub fn note_readable(note: &Path) {
        UNREADABLE_NOTES.lock().unwrap().retain(|n| n != note);
    }

    pub fn read_note(note: &Path) -> std::io::Result<Vec<u8>> {
        if UNREADABLE_NOTES.lock().unwrap().iter().any(|n| n == note) {
            return Err(std::io::Error::from_raw_os_error(libc::EIO));
        }
        let mut failing = FAILING_NOTES.lock().unwrap();
        if let Some(i) = failing.iter().position(|n| n == note) {
            failing.remove(i);
            return Err(std::io::Error::from_raw_os_error(libc::EIO));
        }
        drop(failing);
        std::fs::read(note)
    }
}

#[cfg(test)]
mod tests {
    use super::fake::{readable, unreadable, Fake};
    use super::*;
    use crate::testutil::TestDir;

    /// The Brick's cpufreq: one cluster on `governor`, `ondemand`'s global tunables at `rate` while it is the governor.
    fn brick_cpufreq(root: &Path, governor: &str, rate: u64) {
        let d = root.join("sys/devices/system/cpu/cpufreq");
        std::fs::create_dir_all(d.join("policy0")).unwrap();
        std::fs::write(d.join("policy0/scaling_governor"), format!("{governor}\n")).unwrap();
        let tunables = d.join("ondemand");
        if governor == "ondemand" {
            std::fs::create_dir_all(&tunables).unwrap();
            std::fs::write(tunables.join("sampling_rate"), format!("{rate}\n")).unwrap();
            std::fs::write(tunables.join("min_sampling_rate"), "40000\n").unwrap();
        } else {
            let _ = std::fs::remove_dir_all(&tunables);
        }
    }

    fn rate(root: &Path) -> String {
        std::fs::read_to_string(root.join("sys/devices/system/cpu/cpufreq/ondemand/sampling_rate")).unwrap().trim().to_string()
    }

    #[test]
    fn ondemand_looks_at_the_load_at_the_kernels_quickest_rate() {
        let d = TestDir::new("quick-ondemand");
        brick_cpufreq(&d, "ondemand", 2_000_000);
        assert_eq!(quick_ondemand(&d), Sampling::Set);
        assert_eq!(rate(&d), "40000");
        assert_eq!(quick_ondemand(&d), Sampling::Quick, "only where it differs");
        // A game's profile: no ondemand, nothing written.
        brick_cpufreq(&d, "performance", 0);
        assert_eq!(quick_ondemand(&d), Sampling::NotOndemand);
        assert!(!d.join("sys/devices/system/cpu/cpufreq/ondemand").exists());
        // Per-cluster tunables (a kernel with a governor per policy).
        let d = TestDir::new("quick-ondemand-policy");
        brick_cpufreq(&d, "ondemand", 2_000_000);
        let own = d.join("sys/devices/system/cpu/cpufreq/policy0/ondemand");
        std::fs::rename(d.join("sys/devices/system/cpu/cpufreq/ondemand"), &own).unwrap();
        assert_eq!(quick_ondemand(&d), Sampling::Set);
        assert_eq!(std::fs::read_to_string(own.join("sampling_rate")).unwrap(), "40000");
    }

    #[test]
    fn ondemand_lowers_up_threshold_and_enables_io_is_busy_for_menus() {
        let d = TestDir::new("quick-ondemand-threshold");
        brick_cpufreq(&d, "ondemand", 40_000);
        let tunables = d.join("sys/devices/system/cpu/cpufreq/ondemand");
        std::fs::write(tunables.join("up_threshold"), "80\n").unwrap();
        std::fs::write(tunables.join("io_is_busy"), "0\n").unwrap();
        assert_eq!(quick_ondemand(&d), Sampling::Set);
        assert_eq!(std::fs::read_to_string(tunables.join("up_threshold")).unwrap(), "55");
        assert_eq!(std::fs::read_to_string(tunables.join("io_is_busy")).unwrap(), "1");
        assert_eq!(quick_ondemand(&d), Sampling::Quick, "idempotent once tuned");
        // Lower device-chosen threshold is preserved.
        std::fs::write(tunables.join("up_threshold"), "40\n").unwrap();
        assert_eq!(quick_ondemand(&d), Sampling::Quick);
        assert_eq!(std::fs::read_to_string(tunables.join("up_threshold")).unwrap(), "40\n");
    }

    #[test]
    fn after_a_game_ondemand_comes_back_with_2_s_and_is_made_quick_again() {
        // The menus had it quick; the game ran on `performance`; its process puts `ondemand` back a moment after the game
        // ended, and the kernel starts it with its 2 s again.
        let d = TestDir::new("quick-ondemand-game");
        brick_cpufreq(&d, "ondemand", 2_000_000);
        assert_eq!(quick_ondemand(&d), Sampling::Set);
        brick_cpufreq(&d, "performance", 0);
        let mut looks = 0;
        let found = quick_ondemand_once_back(&d, 20, || {
            looks += 1;
            if looks == 3 {
                brick_cpufreq(&d, "ondemand", 2_000_000);
            }
        });
        assert_eq!((found, rate(&d).as_str(), looks), (Sampling::Set, "40000", 3));
        // A game that leaves another governor behind: looked at up to 20 times, then left alone.
        brick_cpufreq(&d, "performance", 0);
        let mut looks = 0;
        assert_eq!(quick_ondemand_once_back(&d, 20, || looks += 1), Sampling::NotOndemand);
        assert_eq!(looks, 19);
    }

    #[cfg(feature = "brick")]
    #[test]
    fn a_game_waiting_in_the_dark_runs_at_the_lowest_speed_and_gets_its_own_back() {
        let f = Fake::new("dark");
        let mut p = f.power();
        assert!(p.set_performance(Performance::Performance));
        assert!(p.set_dark());
        assert_eq!((f.cpu("policy0", "scaling_governor").as_str(), f.cpu("policy0", "scaling_max_freq").as_str()), ("powersave", "300000"));
        assert_eq!(f.cpu("policy7", "scaling_max_freq"), "844800", "each cluster its own lowest");
        assert!(p.set_performance(Performance::Performance));
        assert_eq!((f.cpu("policy0", "scaling_governor").as_str(), f.cpu("policy7", "scaling_max_freq").as_str()), ("performance", "2841600"), "awake: the game's speed again");
        p.restore();
        assert_eq!(f.cpu("policy0", "scaling_governor"), "ondemand", "the game's end: as found");
    }

    #[test]
    fn sm8550_discovers_policy_3_and_never_writes_fan_trips() {
        let f = Fake::new("sm8550");
        let policies = f.0.join("sys/devices/system/cpu/cpufreq");
        std::fs::rename(policies.join("policy4"), policies.join("policy3")).unwrap();
        let dt = f.0.join("sys/firmware/devicetree/base");
        std::fs::create_dir_all(&dt).unwrap();
        std::fs::write(dt.join("compatible"), b"retroidpocket,rp6\0qcom,qcs8550\0qcom,sm8550\0").unwrap();
        let before: Vec<_> = (0..9).map(|i| f.trip(i)).collect();
        let mut power = f.power();
        assert!(power.set_fan(Fan::Cool));
        assert!(power.set_fan(Fan::Quiet));
        assert!(power.set_performance(Performance::Performance));
        for policy in ["policy0", "policy3", "policy7"] {
            assert_eq!(f.cpu(policy, "scaling_governor"), "performance");
        }
        assert!(power.restore());
        assert_eq!(f.cpu("policy3", "scaling_governor"), "ondemand");
        assert_eq!((0..9).map(|i| f.trip(i)).collect::<Vec<_>>(), before);
    }

    #[test]
    fn h700_auto_reaches_full_clock_without_overclock_and_restores_on_exit() {
        let f = Fake::new("h700-game");
        let mut p = f.power();
        assert!(p.set_performance_on(Performance::Auto, true));
        assert_eq!(f.cpu("policy0", "scaling_governor"), "performance");
        assert_eq!(f.cpu("policy0", "scaling_max_freq"), "1804800", "retain the kernel's existing maximum");
        assert!(f.0.join("restore.json").exists(), "crash recovery is recorded before writes");
        assert!(p.restore());
        assert_eq!(f.cpu("policy0", "scaling_governor"), "ondemand");
        assert_eq!(f.cpu("policy0", "scaling_max_freq"), "1804800");
        assert!(!f.0.join("restore.json").exists());
    }

    #[test]
    fn h700_battery_never_halves_the_clock_of_a_running_game() {
        let f = Fake::new("h700-battery");
        let mut p = f.power();
        assert!(p.set_performance_on(Performance::Auto, true));
        let max = f.cpu("policy0", "scaling_max_freq");
        assert!(p.set_performance_on(Performance::Battery, true));
        assert_eq!(f.cpu("policy0", "scaling_max_freq"), max);
        assert_eq!(f.cpu("policy0", "scaling_governor"), "performance");
        assert!(p.restore());
        assert_eq!(f.cpu("policy0", "scaling_governor"), "ondemand", "menus regain their original governor");
    }

    #[test]
    fn h700_guest_battery_keeps_the_emulators_governor_and_limit() {
        for port in [false, true] {
            let f = Fake::new("h700-guest-battery");
            let mut p = f.power();
            let max = f.cpu("policy0", "scaling_max_freq");
            assert!(p.set_guest_on(Performance::Battery, port, true));
            assert_eq!(f.cpu("policy0", "scaling_max_freq"), max);
            assert_eq!(f.cpu("policy0", "scaling_governor"), "ondemand");
            assert!(p.restore());
        }
    }

    #[test]
    fn auto_performance_and_auto_fan_touch_nothing() {
        let f = Fake::new("untouched");
        let mut p = f.power();
        assert!(p.set_performance(Performance::Auto) && p.set_fan(Fan::Auto));
        assert!(!f.0.join("restore.json").exists(), "no files, no restore note");
        assert_eq!((f.cpu("policy0", "scaling_governor"), f.trip(2)), ("ondemand".to_string(), "52000".to_string()));
    }

    #[test]
    fn performance_sets_every_cluster_and_restore_brings_back_each_governor() {
        let f = Fake::new("perf");
        let mut p = f.power();
        assert!(p.set_performance(Performance::Performance));
        for pol in ["policy0", "policy4", "policy7"] {
            assert_eq!(f.cpu(pol, "scaling_governor"), "performance");
        }
        assert_eq!(f.cpu("policy7", "scaling_max_freq"), "2841600");
        assert!(f.0.join("restore.json").exists());
        p.restore();
        assert_eq!(f.cpu("policy0", "scaling_governor"), "ondemand");
        assert_eq!(f.cpu("policy7", "scaling_governor"), "schedutil", "the prime cluster had its own");
        assert!(!f.0.join("restore.json").exists());
    }

    #[test]
    fn battery_caps_every_cluster_at_half_its_top_speed() {
        let f = Fake::new("battery");
        let mut p = f.power();
        assert!(p.set_performance(Performance::Battery));
        assert_eq!(f.cpu("policy0", "scaling_max_freq"), "979200"); // >= 902400
        assert_eq!(f.cpu("policy4", "scaling_max_freq"), "1286400"); // >= 1209600
        assert_eq!(f.cpu("policy7", "scaling_max_freq"), "1516800"); // >= 1420800
        assert_eq!(f.cpu("policy4", "scaling_governor"), "ondemand", "governor untouched");
        // Changing the profile starts from the originals, not from the capped values.
        assert!(p.set_performance(Performance::Performance));
        assert_eq!((f.cpu("policy4", "scaling_max_freq"), f.cpu("policy4", "scaling_governor")), ("2419200".to_string(), "performance".to_string()));
        assert!(p.set_performance(Performance::Auto));
        assert_eq!((f.cpu("policy4", "scaling_max_freq"), f.cpu("policy4", "scaling_governor")), ("2419200".to_string(), "ondemand".to_string()));
    }

    #[test]
    fn fan_profiles_write_the_six_active_trips_and_leave_the_others() {
        let f = Fake::new("fan");
        let mut p = f.power();
        assert!(p.set_fan(Fan::Cool));
        let got: Vec<String> = (0..9).map(|i| f.trip(i)).collect();
        assert_eq!(got, ["90000", "110000", "40000", "48000", "55000", "61000", "66000", "71000", "95000"]);
        assert!(p.set_fan(Fan::Quiet));
        assert_eq!(f.trip(2), "52000");
        assert_eq!(f.trip(7), "85000");
        assert!(p.set_fan(Fan::Cool));
        assert!(p.set_fan(Fan::Auto));
        assert_eq!((f.trip(2), f.trip(5), f.trip(7)), ("52000".to_string(), "75000".to_string(), "85000".to_string()), "Auto gives back the system's own");
    }

    /// The trips that are not the fan's (`hot`, `critical`, `passive`) as the fake has them.
    fn others(f: &Fake) -> [String; 3] {
        [f.trip(0), f.trip(1), f.trip(8)]
    }

    #[test]
    fn hot_critical_and_passive_trips_are_never_written() {
        let f = Fake::new("others");
        let before = others(&f);
        assert_eq!(before, ["90000", "110000", "95000"]);
        let mut p = f.power();
        for fan in [Fan::Cool, Fan::Quiet, Fan::Cool, Fan::Auto, Fan::Cool] {
            assert!(p.set_fan(fan));
            assert_eq!(others(&f), before, "{fan:?}");
        }
        p.restore();
        assert_eq!(others(&f), before);
        p.set_fan(Fan::Quiet);
        drop(p);
        assert!(f.power().recover());
        assert_eq!(others(&f), before, "a recovery after a crash writes only the active trips too");
        assert_eq!(fan_trips(&f.0), [52000, 62000, 69000, 75000, 80000, 85000]);
    }

    #[test]
    fn the_fan_trips_are_read_in_order_and_the_profiles_say_where_they_start() {
        let f = Fake::new("trips");
        let mut p = f.power();
        p.set_fan(Fan::Cool);
        assert_eq!(fan_trips(&f.0)[0], 40000);
        assert_eq!((Fan::Quiet.starts_at(), Fan::Cool.starts_at(), Fan::Auto.starts_at()), (Some(52), Some(40), None));
        let empty = TestDir::new("power-notrips");
        assert!(fan_trips(&empty).is_empty());
    }

    #[test]
    fn trip_profiles_keep_off_while_smooth_fan_drives_the_fan() {
        let f = Fake::new("curve-owned");
        for i in 2..8 {
            std::fs::write(f.0.join(format!("sys/class/thermal/thermal_zone6/trip_point_{i}_temp")), "83500\n").unwrap();
        }
        let mut p = f.power();
        assert!(!p.set_fan(Fan::Cool), "the curve's backstop is never noted as the system's trips");
        assert_eq!(f.trip(2), "83500");
        assert!(!f.0.join("restore.json").exists());
    }

    #[test]
    fn values_are_the_ones_of_the_settings_files() {
        for p in [Performance::Battery, Performance::Auto, Performance::Performance] {
            assert_eq!(Performance::parse(p.value()), p);
            assert_eq!(serde_json::to_string(&p).unwrap(), format!("\"{}\"", p.value()));
        }
        // Auto was called Balanced until 2026-10-23: files that say so still read as Auto, and are written as "auto".
        assert_eq!(Performance::parse("balanced"), Performance::Auto);
        assert_eq!(Performance::from_value("balanced"), Some(Performance::Auto));
        assert_eq!(serde_json::from_str::<Performance>("\"balanced\"").unwrap(), Performance::Auto);
        assert_eq!(serde_json::to_string(&Performance::Auto).unwrap(), "\"auto\"");
        for f in [Fan::Quiet, Fan::Auto, Fan::Cool] {
            assert_eq!(Fan::parse(f.value()), f);
            assert_eq!(serde_json::from_str::<Fan>(&format!("\"{}\"", f.value())).unwrap(), f);
        }
    }

    #[test]
    fn restore_puts_back_a_custom_profile_too() {
        let f = Fake::new("custom");
        std::fs::write(f.0.join("sys/class/thermal/thermal_zone6/trip_point_3_temp"), "58000\n").unwrap();
        let mut p = f.power();
        p.set_fan(Fan::Cool);
        assert_eq!(f.trip(3), "48000");
        p.restore();
        assert_eq!(f.trip(3), "58000");
    }

    #[test]
    fn a_crashed_game_is_undone_from_the_restore_note() {
        let f = Fake::new("crash");
        let mut first = f.power();
        first.set_performance(Performance::Performance);
        first.set_fan(Fan::Cool);
        drop(first); // pocket-core was killed: nothing restored
        assert_eq!(f.cpu("policy0", "scaling_governor"), "performance");
        let mut second = f.power();
        assert!(second.recover());
        assert_eq!((f.cpu("policy0", "scaling_governor"), f.cpu("policy7", "scaling_governor"), f.trip(2)), ("ondemand".to_string(), "schedutil".to_string(), "52000".to_string()));
        assert!(!second.recover(), "nothing left to undo");
    }

    #[test]
    fn systems_without_a_fan_or_cpufreq_do_not_fail_loudly() {
        let root = TestDir::new("power-empty");
        let mut p = Power::with_root(root.to_path_buf(), root.join("r.json"));
        assert!(!p.set_fan(Fan::Cool));
        assert!(!p.set_performance(Performance::Performance));
        p.restore();
    }

    // ---- standalone emulators (PS2, GameCube, Wii, 3DS)

    fn with_gpu(f: &Fake) {
        for (dev, gov) in [("3d00000.gpu", "simple_ondemand"), ("soc:qcom,cpu-cpu-llcc-bw", "bw_hwmon")] {
            let d = f.0.join("sys/class/devfreq").join(dev);
            std::fs::create_dir_all(&d).unwrap();
            std::fs::write(d.join("governor"), format!("{gov}\n")).unwrap();
        }
    }

    fn gpu(f: &Fake, dev: &str) -> String {
        read(&f.0.join("sys/class/devfreq").join(dev).join("governor")).unwrap()
    }

    #[test]
    fn max_for_a_big_game_takes_the_big_cores_and_the_gpu_and_leaves_the_little_ones() {
        let f = Fake::new("standalone");
        with_gpu(&f);
        let mut p = f.power();
        assert!(p.set_standalone(Performance::Performance));
        assert_eq!(f.cpu("policy0", "scaling_governor"), "ondemand", "little cores as ROCKNIX set them");
        assert_eq!(f.cpu("policy4", "scaling_governor"), "performance");
        assert_eq!(f.cpu("policy7", "scaling_governor"), "performance");
        assert_eq!(gpu(&f, "3d00000.gpu"), "performance");
        assert_eq!(gpu(&f, "soc:qcom,cpu-cpu-llcc-bw"), "bw_hwmon", "only the GPU's devfreq");
        assert!(f.0.join("restore.json").exists());
        // Battery caps the big cores instead, from the originals; Auto is ROCKNIX's own again.
        assert!(p.set_standalone(Performance::Battery));
        assert_eq!((f.cpu("policy4", "scaling_governor"), f.cpu("policy4", "scaling_max_freq")), ("ondemand".to_string(), "1286400".to_string()));
        assert_eq!(f.cpu("policy0", "scaling_max_freq"), "1804800");
        assert_eq!(gpu(&f, "3d00000.gpu"), "simple_ondemand");
        assert!(p.set_standalone(Performance::Auto));
        assert_eq!((f.cpu("policy7", "scaling_governor"), f.cpu("policy7", "scaling_max_freq")), ("schedutil".to_string(), "2841600".to_string()));
        p.restore();
        assert!(!f.0.join("restore.json").exists());
    }

    #[test]
    fn a_port_on_battery_caps_every_cluster_and_gets_back_what_it_found() {
        let f = Fake::new("port");
        with_gpu(&f);
        let mut p = f.power();
        assert!(p.set_port(Performance::Battery));
        assert_eq!(f.cpu("policy0", "scaling_max_freq"), "979200", "the little cores too, as pocket-core's Battery");
        assert_eq!(f.cpu("policy4", "scaling_max_freq"), "1286400");
        assert_eq!(f.cpu("policy7", "scaling_max_freq"), "1516800");
        assert_eq!(f.cpu("policy7", "scaling_governor"), "schedutil", "ROCKNIX's governor stays");
        assert_eq!(gpu(&f, "3d00000.gpu"), "simple_ondemand");
        // runemu.sh's clean-up after the port: `performance`, then the system's governor. Only our caps go back.
        let cpufreq = f.0.join("sys/devices/system/cpu/cpufreq");
        for pol in ["policy0", "policy4", "policy7"] {
            std::fs::write(cpufreq.join(pol).join("scaling_governor"), "ondemand\n").unwrap();
        }
        p.restore();
        assert_eq!((f.cpu("policy0", "scaling_max_freq"), f.cpu("policy7", "scaling_max_freq")), ("1804800".to_string(), "2841600".to_string()));
        assert_eq!(f.cpu("policy7", "scaling_governor"), "ondemand", "runemu's choice stays");
        assert!(!f.0.join("restore.json").exists());
        // Performance: the big and prime clusters and the GPU, as for PS2; the little ones as ROCKNIX set them.
        let mut p = f.power();
        assert!(p.set_port(Performance::Performance));
        assert_eq!((f.cpu("policy0", "scaling_governor"), f.cpu("policy4", "scaling_governor")), ("ondemand".to_string(), "performance".to_string()));
        assert_eq!(gpu(&f, "3d00000.gpu"), "performance");
        drop(p); // pocket-ui crashed with the port running
        assert!(f.power().recover());
        assert_eq!((f.cpu("policy4", "scaling_governor"), gpu(&f, "3d00000.gpu")), ("ondemand".to_string(), "simple_ondemand".to_string()));
    }

    #[test]
    fn a_big_game_ending_puts_back_only_what_is_still_ours() {
        let f = Fake::new("standalone-end");
        with_gpu(&f);
        let mut p = f.power();
        p.set_standalone(Performance::Performance);
        // runemu.sh's own clean-up after the emulator ended: its system governor on every cluster, the GPU on auto.
        let cpufreq = f.0.join("sys/devices/system/cpu/cpufreq");
        std::fs::write(cpufreq.join("policy4/scaling_governor"), "schedutil\n").unwrap();
        std::fs::write(f.0.join("sys/class/devfreq/3d00000.gpu/governor"), "msm-adreno-tz\n").unwrap();
        p.restore();
        assert_eq!(f.cpu("policy4", "scaling_governor"), "schedutil", "runemu's choice stays");
        assert_eq!(gpu(&f, "3d00000.gpu"), "msm-adreno-tz");
        assert_eq!(f.cpu("policy7", "scaling_governor"), "schedutil", "still ours: back to what it was");
        assert!(!f.0.join("restore.json").exists());
    }

    /// The RG556's GPU: Panfrost devfreq with `simple_ondemand` only (no `performance` in its kernel).
    fn with_rg556_gpu(f: &Fake) -> PathBuf {
        let d = f.0.join("sys/class/devfreq/23140000.gpu");
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(d.join("governor"), "simple_ondemand\n").unwrap();
        std::fs::write(d.join("available_governors"), "simple_ondemand\n").unwrap();
        std::fs::write(d.join("min_freq"), "153600000\n").unwrap();
        std::fs::write(d.join("max_freq"), "858000000\n").unwrap();
        d
    }

    #[test]
    fn the_gpu_floor_holds_the_top_clock_where_there_is_no_performance_governor_and_goes_back() {
        let f = Fake::new("gpu-floor");
        let d = with_rg556_gpu(&f);
        // Without the floor (every handheld but the RG556): as before, the governor write that this kernel refuses.
        let mut p = f.power();
        p.set_standalone(Performance::Performance);
        assert_eq!(read(&d.join("min_freq")).unwrap(), "153600000");
        p.restore();
        // With it: min_freq = max_freq while the game plays at Performance, the governor untouched.
        let mut p = f.power();
        p.set_gpu_floor(true);
        assert!(p.set_standalone(Performance::Performance));
        assert_eq!(read(&d.join("min_freq")).unwrap(), "858000000");
        assert_eq!(read(&d.join("governor")).unwrap(), "simple_ondemand");
        // Performance again in the same game (Options): the original stays the one found before the game.
        assert!(p.set_standalone(Performance::Performance));
        p.restore();
        assert_eq!(read(&d.join("min_freq")).unwrap(), "153600000", "back at the game's end");
        // A unit capped lower keeps its cap: the floor is its own max_freq, never more.
        std::fs::write(d.join("max_freq"), "686000000\n").unwrap();
        let mut p = f.power();
        p.set_gpu_floor(true);
        p.set_standalone(Performance::Performance);
        assert_eq!(read(&d.join("min_freq")).unwrap(), "686000000");
        // Battery and Auto: no floor.
        p.set_standalone(Performance::Battery);
        assert_eq!(read(&d.join("min_freq")).unwrap(), "153600000");
        p.set_standalone(Performance::Performance);
        // pocket-ui crashed while the game ran: the next start undoes the floor.
        drop(p);
        assert!(f.power().recover());
        assert_eq!(read(&d.join("min_freq")).unwrap(), "153600000");
        // A kernel that has `performance` keeps using it, floor or not.
        std::fs::write(d.join("available_governors"), "simple_ondemand performance\n").unwrap();
        let mut p = f.power();
        p.set_gpu_floor(true);
        p.set_standalone(Performance::Performance);
        assert_eq!((read(&d.join("governor")).unwrap().as_str(), read(&d.join("min_freq")).unwrap().as_str()), ("performance", "153600000"));
        p.restore();
    }

    #[test]
    fn a_big_game_left_behind_by_a_crash_is_undone_at_the_next_start() {
        let f = Fake::new("standalone-crash");
        with_gpu(&f);
        let mut first = Power::with_root(&f.0, f.0.join("standalone.json"));
        first.set_standalone(Performance::Performance);
        drop(first); // pocket-ui died, and runemu.sh was killed with the game
        let mut second = Power::with_root(&f.0, f.0.join("standalone.json"));
        assert!(second.recover());
        assert_eq!((f.cpu("policy4", "scaling_governor"), f.cpu("policy7", "scaling_governor")), ("ondemand".to_string(), "schedutil".to_string()));
        assert_eq!(gpu(&f, "3d00000.gpu"), "simple_ondemand");
        assert!(!second.recover());
    }

    // ---- review: the note first, and never thrown away unread

    #[test]
    fn without_its_restore_note_nothing_is_changed() {
        let f = Fake::new("no-note");
        with_gpu(&f);
        let tops = || {
            (
                f.cpu("policy0", "scaling_max_freq"),
                f.cpu("policy4", "scaling_max_freq"),
                gpu(&f, "3d00000.gpu"),
            )
        };
        let before = tops();
        // /tmp is full: the note can't be written. A port's Battery, pocket-core's Battery and a fan profile all
        // leave the system as it was (the game still runs, with the system's settings).
        let mut p = f.power();
        crate::fsutil::fail_next_write();
        assert!(!p.set_port(Performance::Battery));
        assert_eq!(tops(), before, "no cap without a note");
        crate::fsutil::fail_next_write();
        assert!(!p.set_port(Performance::Performance));
        assert_eq!(f.cpu("policy4", "scaling_governor"), "ondemand");
        assert_eq!(gpu(&f, "3d00000.gpu"), "simple_ondemand", "the GPU neither");
        crate::fsutil::fail_next_write();
        assert!(!p.set_performance(Performance::Battery));
        assert_eq!(tops(), before);
        crate::fsutil::fail_next_write();
        assert!(!p.set_fan(Fan::Cool));
        assert_eq!(f.trip(2), "52000");
        assert!(!f.0.join("restore.json").exists());
        // Nothing was noted either: a restore now changes nothing.
        p.restore();
        assert_eq!(tops(), before);
        // With the note written, the whole plan is in it (every cluster and the GPU), so a crash right after the
        // first write is undone completely.
        let mut p = f.power();
        assert!(p.set_port(Performance::Performance));
        let note: Saved = serde_json::from_str(&std::fs::read_to_string(f.0.join("restore.json")).unwrap()).unwrap();
        assert!(note.ours.keys().any(|k| k.ends_with("3d00000.gpu/governor")), "{:?}", note.ours.keys());
        assert!(note.ours.keys().any(|k| k.ends_with("policy7/scaling_governor")));
        assert!(p.restore());
        assert!(!f.0.join("restore.json").exists());
    }

    #[test]
    fn a_note_that_cant_be_read_is_kept_and_the_cpu_goes_to_safe_settings() {
        let f = Fake::new("bad-note");
        let cpufreq = f.0.join("sys/devices/system/cpu/cpufreq");
        // A port's Battery and a Performance governor left behind; the note is cut off.
        std::fs::write(cpufreq.join("policy4/scaling_max_freq"), "1286400\n").unwrap();
        std::fs::write(cpufreq.join("policy7/scaling_governor"), "performance\n").unwrap();
        std::fs::write(f.0.join("restore.json"), b"{\"cpu\": {\"policy4\": [\"ondem").unwrap();
        assert!(f.power().recover());
        assert_eq!(std::fs::read(f.0.join("restore.json.bad")).unwrap(), b"{\"cpu\": {\"policy4\": [\"ondem", "kept, not deleted");
        assert!(!f.0.join("restore.json").exists());
        for pol in ["policy0", "policy4", "policy7"] {
            assert_eq!(f.cpu(pol, "scaling_governor"), "schedutil", "{pol}");
            assert_eq!(f.cpu(pol, "scaling_max_freq"), f.cpu(pol, "cpuinfo_max_freq"), "{pol}: full speed");
        }
    }

    /// A read error says nothing about what is in the note: neither a clean-up nor the next game may move it or write over it.
    #[test]
    fn h700_a_note_whose_read_fails_stays_as_it_is_until_it_reads_again() {
        let (root, gpu) = h700("read-error");
        let note = root.join("restore.json");
        let governor = || read(&root.join("sys/devices/system/cpu/cpufreq/policy0/scaling_governor")).unwrap();
        std::fs::write(gpu.join("min_freq"), "456000000").unwrap();
        std::fs::write(gpu.join("max_freq"), "600000000").unwrap();
        let mut p = h700_power(&root, "n64");
        assert!(p.set_performance_baseos(Performance::Auto));
        drop(p); // killed
        std::fs::write(gpu.join("max_freq"), "0").unwrap();
        let before = std::fs::read(&note).unwrap();
        super::fake::note_unreadable(&note);
        let untouched = |when: &str| {
            assert_eq!(std::fs::read(&note).ok().as_ref(), Some(&before), "{when}: the note");
            assert!(!root.join("restore.json.bad").exists(), "{when}: it isn't damaged");
            assert_eq!((floor(&gpu).as_str(), governor().as_str()), ("600000000", "performance"), "{when}: nothing is guessed");
        };
        assert!(!h700_power(&root, "gba").recover_for_host(true), "nothing was undone");
        untouched("the clean-up");
        let mut next = h700_power(&root, "gba");
        let lease = Lease::take(&root.join("lock"), Duration::ZERO, || false);
        assert!(lease.is_some() && !next.start_after(lease.as_ref(), &[]));
        assert!(!next.set_performance_baseos(Performance::Battery), "its originals couldn't be noted");
        untouched("the next game");
        assert!(!next.restore(), "not all is back");
        untouched("its end");
        super::fake::note_readable(&note);
        assert!(h700_power(&root, "gba").recover_for_host(true));
        assert_eq!((floor(&gpu).as_str(), governor().as_str()), ("456000000", "ondemand"));
        assert!(!note.exists());
    }

    #[test]
    fn a_restore_that_fails_keeps_its_note_for_the_next_try() {
        let f = Fake::new("restore-fails");
        let mut p = f.power();
        assert!(p.set_performance(Performance::Battery));
        // The cluster's limit can't be written right now.
        let max = f.0.join("sys/devices/system/cpu/cpufreq/policy4/scaling_max_freq");
        std::fs::remove_file(&max).unwrap();
        std::fs::create_dir(&max).unwrap();
        assert!(!p.restore());
        assert!(f.0.join("restore.json").exists(), "what isn't back yet stays noted");
        std::fs::remove_dir(&max).unwrap();
        std::fs::write(&max, "1286400\n").unwrap();
        assert!(f.power().recover());
        assert_eq!(f.cpu("policy4", "scaling_max_freq"), "2419200");
        assert!(!f.0.join("restore.json").exists());
    }

    // ---- review: one owner of the CPU at a time

    #[test]
    fn the_next_game_notes_the_cpu_only_after_the_game_before_put_it_back() {
        // The switcher's hand-over between two pocket-core games: the old process puts the CPU back and only then
        // says "saved", and the new one starts at once. It takes the lease before it notes the originals, so it
        // never notes the old game's caps as the system's.
        let f = Fake::new("handover");
        let lease = f.0.join("perf.lock");
        let (applied, go) = (std::sync::mpsc::channel(), std::sync::mpsc::channel::<()>());
        let old = {
            let (root, lease) = (f.0.to_path_buf(), lease.to_path_buf());
            let (applied, go) = (applied.0, go.1);
            std::thread::spawn(move || {
                let l = Lease::take(&lease, LEASE_WAIT, || false).expect("free");
                let mut p = Power::with_root(root.to_path_buf(), root.join("old.json"));
                assert!(p.set_performance(Performance::Battery));
                applied.send(()).unwrap();
                go.recv().unwrap();
                // The next caller has observed this lease before allowing restore.
                assert!(p.restore());
                drop(l);
            })
        };
        applied.1.recv().unwrap();
        assert_eq!(f.cpu("policy4", "scaling_max_freq"), "1286400", "the old game's cap");
        // give_up is called only after a failed flock. Release the old owner
        // from that observation, not after a guessed overlap of two sleeps.
        let encountered = std::cell::Cell::new(false);
        let l = Lease::take(&lease, crate::testutil::timeout(LEASE_WAIT), || {
            if !encountered.replace(true) { go.0.send(()).unwrap(); }
            false
        }).expect("after the old game's restore");
        assert!(encountered.get(), "the old lease was actually encountered");
        let mut p = Power::with_root(&f.0, f.0.join("new.json"));
        assert!(p.set_performance(Performance::Battery));
        let note: Saved = serde_json::from_str(&std::fs::read_to_string(f.0.join("new.json")).unwrap()).unwrap();
        assert_eq!(note.cpu["policy4"].1, "2419200", "the system's limit, not the old game's cap");
        p.restore();
        drop(l);
        old.join().unwrap();
        assert_eq!(f.cpu("policy4", "scaling_max_freq"), "2419200");
    }

    #[test]
    fn the_lease_is_one_owners_and_a_wait_can_be_given_up() {
        let f = Fake::new("lease");
        let path = f.0.join("perf.lock");
        let a = Lease::take(&path, Duration::ZERO, || false).expect("free");
        assert!(Lease::take(&path, Duration::from_millis(30), || false).is_none(), "held");
        // A wait ends because it was given up, not because the clock ran out: the callback ending it is the event (the
        // wall clock said how loaded the machine was, and this took over 1 s in a gate).
        let gave_up = std::sync::atomic::AtomicBool::new(false);
        assert!(Lease::take(&path, Duration::from_secs(5), || {
            gave_up.store(true, std::sync::atomic::Ordering::SeqCst);
            true
        })
        .is_none());
        assert!(gave_up.load(std::sync::atomic::Ordering::SeqCst), "the 5 s wait was not given up");
        // Free again for the first one who asks, though a program another thread is starting still holds the file.
        let inherited = a._file.try_clone().unwrap();
        drop(a);
        assert!(Lease::take(&path, Duration::ZERO, || false).is_some(), "free again");
        drop(inherited);
        assert!(Lease::take(&f.0.join("no/such/dir/lock"), Duration::ZERO, || false).is_none());
    }

    #[test]
    fn choices_parse_with_fallbacks() {
        assert_eq!(Performance::parse("battery"), Performance::Battery);
        assert_eq!(Performance::parse("performance"), Performance::Performance);
        assert_eq!(Performance::parse("whatever"), Performance::Auto);
        assert_eq!(Performance::from_value("whatever"), None);
        assert_eq!((Fan::parse("quiet"), Fan::parse("cool"), Fan::parse("auto"), Fan::parse("")), (Fan::Quiet, Fan::Cool, Fan::Auto, Fan::Auto));
    }

    #[test]
    fn brick_auto_uses_per_system_frequency_tiers_and_restores_on_exit() {
        let make_brick_sysfs = |label: &str| {
            let root = TestDir::new(&format!("power-brick-{label}"));
            let pol = root.join("sys/devices/system/cpu/cpufreq/policy0");
            std::fs::create_dir_all(&pol).unwrap();
            std::fs::write(pol.join("scaling_governor"), "ondemand\n").unwrap();
            std::fs::write(pol.join("scaling_max_freq"), "2000000\n").unwrap();
            std::fs::write(pol.join("cpuinfo_max_freq"), "2000000\n").unwrap();
            std::fs::write(
                pol.join("scaling_available_frequencies"),
                "408000 600000 816000 1008000 1200000 1416000 1608000 1800000 2000000 \n",
            )
            .unwrap();
            root
        };
        let gov = |root: &Path| read(&root.join("sys/devices/system/cpu/cpufreq/policy0/scaling_governor")).unwrap();
        let max = |root: &Path| read(&root.join("sys/devices/system/cpu/cpufreq/policy0/scaling_max_freq")).unwrap();

        // Light 2D systems: capped at 1200 MHz under Auto (not 2000 MHz), Performance still unlocks 2000 MHz.
        for sys in ["gb", "gbc", "nes", "pce", "pcengine", "sms", "gamegear"] {
            let root = make_brick_sysfs(sys);
            let mut p = Power::with_root(&root, root.join("restore.json")).with_system(sys);
            assert!(p.set_performance_brick(Performance::Auto, true));
            assert_eq!(gov(&root), "performance", "{sys}: steady performance governor");
            assert_eq!(max(&root), "1200000", "{sys}: light 2D must not be pinned to 2000 MHz");
            assert!(root.join("restore.json").exists(), "{sys}: journal written before sysfs change");
            assert!(p.set_performance_brick(Performance::Battery, true));
            assert_eq!(max(&root), "1200000", "{sys}: Battery never exceeds Auto tier");
            assert!(p.set_performance_brick(Performance::Performance, true));
            assert_eq!(max(&root), "2000000", "{sys}: explicit Max reaches full 2000 MHz");
            assert!(p.restore());
            assert_eq!((gov(&root).as_str(), max(&root).as_str()), ("ondemand", "2000000"));
            assert!(!root.join("restore.json").exists());
        }

        // Mid-weight 2D / 16-bit / PS1 systems: 1608 MHz under Auto, 1416 MHz under Battery.
        for sys in ["gba", "snes", "megadrive", "genesis", "psx"] {
            let root = make_brick_sysfs(sys);
            let mut p = Power::with_root(&root, root.join("restore.json")).with_system(sys);
            assert!(p.set_performance_brick(Performance::Auto, true));
            assert_eq!((gov(&root).as_str(), max(&root).as_str()), ("performance", "1608000"), "{sys}");
            assert!(p.set_performance_brick(Performance::Battery, true));
            assert_eq!((gov(&root).as_str(), max(&root).as_str()), ("performance", "1416000"), "{sys}");
            assert!(p.restore());
            assert_eq!((gov(&root).as_str(), max(&root).as_str()), ("ondemand", "2000000"));
        }

        // 3D systems: full 2000 MHz under Auto; crash recovery restores ondemand + 2000 MHz.
        for sys in ["n64", "psp", "dreamcast", "nds"] {
            let root = make_brick_sysfs(sys);
            let mut p = Power::with_root(&root, root.join("restore.json")).with_system(sys);
            assert!(p.set_performance_brick(Performance::Auto, true));
            assert_eq!((gov(&root).as_str(), max(&root).as_str()), ("performance", "2000000"), "{sys}");
            drop(p);
            assert!(Power::with_root(&root, root.join("restore.json")).recover());
            assert_eq!((gov(&root).as_str(), max(&root).as_str()), ("ondemand", "2000000"));
        }
    }

    #[test]
    fn baseos_hybrid_governor_keeps_light_2d_dynamic_boosts_heavy_native_and_assists_and_restores_on_exit() {
        let make_baseos_sysfs = |label: &str, avail: &str, initial_gov: &str| {
            let root = TestDir::new(&format!("power-baseos-{label}"));
            let cpufreq = root.join("sys/devices/system/cpu/cpufreq");
            let pol = cpufreq.join("policy0");
            std::fs::create_dir_all(&pol).unwrap();
            std::fs::write(pol.join("scaling_governor"), format!("{initial_gov}\n")).unwrap();
            std::fs::write(pol.join("scaling_max_freq"), "1512000\n").unwrap();
            std::fs::write(pol.join("cpuinfo_max_freq"), "1512000\n").unwrap();
            std::fs::write(pol.join("scaling_available_governors"), format!("{avail}\n")).unwrap();
            std::fs::write(pol.join("scaling_available_frequencies"), "480000 720000 1008000 1200000 1512000\n").unwrap();
            let od = cpufreq.join("ondemand");
            std::fs::create_dir_all(&od).unwrap();
            std::fs::write(od.join("sampling_rate"), "2000000\n").unwrap();
            std::fs::write(od.join("min_sampling_rate"), "40000\n").unwrap();
            std::fs::write(od.join("up_threshold"), "95\n").unwrap();
            std::fs::write(od.join("io_is_busy"), "0\n").unwrap();
            root
        };
        let gov = |root: &Path| read(&root.join("sys/devices/system/cpu/cpufreq/policy0/scaling_governor")).unwrap();
        let max = |root: &Path| read(&root.join("sys/devices/system/cpu/cpufreq/policy0/scaling_max_freq")).unwrap();

        // 1. Shelf / menu / game exit: prefers schedutil when available, falls back to ondemand + quick sampling on 4.9.170.
        let with_sched = make_baseos_sysfs("shelf-schedutil", "schedutil ondemand performance", "performance");
        assert!(baseos_set_shelf_governor_under(&with_sched));
        assert_eq!((gov(&with_sched).as_str(), max(&with_sched).as_str()), ("schedutil", "1512000"));

        let stock_49 = make_baseos_sysfs("shelf-ondemand", "conservative ondemand userspace powersave interactive performance", "performance");
        assert!(baseos_set_shelf_governor_under(&stock_49));
        assert_eq!((gov(&stock_49).as_str(), max(&stock_49).as_str()), ("ondemand", "1512000"));
        assert_eq!(rate(&stock_49), "40000", "ondemand sampling rate tuned for responsive shelf");

        // 2. Light 2D systems under Auto (without Rewind / Run-Ahead / Fast-Forward) stay on dynamic
        //    scaling (`ondemand` + quick sampling) at full 1512 MHz ceiling; explicit Performance still
        //    switches to `performance`; Rewind/Run-Ahead (`set_extra_load_for_host`) and Fast-Forward
        //    immediately lift Auto to `performance` and drop back to dynamic scaling once turned off.
        for sys in [
            "gb", "gbc", "gba", "nes", "fds", "snes", "megadrive", "genesis", "mastersystem",
            "gamegear", "pcengine", "pcenginecd", "ngp", "ngpc", "wonderswan", "wonderswancolor",
            "lynx", "atarilynx", "atari2600", "pico-8",
        ] {
            let root = make_baseos_sysfs(&format!("light-{sys}"), "ondemand performance", "ondemand");
            let mut p = Power::with_root(&root, root.join("restore.json")).with_system(sys);
            assert!(p.set_performance_baseos(Performance::Auto));
            assert_eq!((gov(&root).as_str(), max(&root).as_str()), ("ondemand", "1512000"), "{sys} Auto stays dynamic");
            assert_eq!(rate(&root), "40000", "{sys} Auto tunes ondemand sampling");
            // Rewind / Run-Ahead boost lifts light 2D Auto to performance @ 1512 MHz; repeated ON is a no-op.
            assert!(!p.set_extra_load_for_host(true, false), "{sys} off-BaseOS must be a no-op");
            assert!(p.set_extra_load_for_host(true, true), "{sys} extra load boosts Auto");
            assert_eq!((gov(&root).as_str(), max(&root).as_str()), ("performance", "1512000"), "{sys} Auto + extra load");
            assert!(!p.set_extra_load_for_host(true, true), "{sys} steady extra load must not rewrite sysfs");
            // Turning Rewind / Run-Ahead off returns to dynamic scaling @ 1512 MHz.
            assert!(p.set_extra_load_for_host(false, true), "{sys} clearing extra load returns to dynamic");
            assert_eq!((gov(&root).as_str(), max(&root).as_str()), ("ondemand", "1512000"), "{sys} Auto after extra load");
            // Fast-Forward lifts light 2D Auto to performance and drops back on release.
            assert!(p.set_fast_forward_for_host(true, true));
            assert_eq!((gov(&root).as_str(), max(&root).as_str()), ("performance", "1512000"), "{sys} Auto + FF");
            assert!(p.set_fast_forward_for_host(false, true));
            assert_eq!((gov(&root).as_str(), max(&root).as_str()), ("ondemand", "1512000"), "{sys} Auto after FF");
            // Explicit Performance always selects performance @ 1512 MHz; exit restores dynamic shelf.
            assert!(p.set_performance_baseos(Performance::Performance));
            assert_eq!((gov(&root).as_str(), max(&root).as_str()), ("performance", "1512000"), "{sys} Performance");
            assert!(p.restore());
            assert_eq!((gov(&root).as_str(), max(&root).as_str()), ("ondemand", "1512000"), "{sys} exit restore");
            assert_eq!(rate(&root), "40000", "{sys} restored shelf keeps quick sampling");
            assert!(!root.join("restore.json").exists());
        }

        // 3. Heavy / 3D / Arcade systems always run `performance` @ 1512 MHz under Auto (even without
        //    Rewind/Run-Ahead) and restore dynamic shelf scaling on exit.
        for sys in [
            "psx", "ps1", "playstation", "n64", "dreamcast", "dc", "psp", "saturn", "nds",
            "ndsiware", "naomi", "atomiswave", "arcade", "fbneo", "fbn", "fba", "mame", "cps1",
            "cps2", "cps3", "neogeo", "neocd", "sega32x", "32x", "3do", "pc98", "pc-9800", "dos",
            "pc", "scummvm",
        ] {
            let root = make_baseos_sysfs(&format!("heavy-{sys}"), "ondemand performance", "ondemand");
            let mut p = Power::with_root(&root, root.join("restore.json")).with_system(sys);
            assert!(p.set_performance_baseos(Performance::Auto));
            assert_eq!((gov(&root).as_str(), max(&root).as_str()), ("performance", "1512000"), "{sys} Auto");
            assert!(p.set_performance_baseos(Performance::Performance));
            assert_eq!((gov(&root).as_str(), max(&root).as_str()), ("performance", "1512000"), "{sys} Performance");
            assert!(p.restore());
            assert_eq!((gov(&root).as_str(), max(&root).as_str()), ("ondemand", "1512000"), "{sys} exit restore");
            assert!(!root.join("restore.json").exists());
        }

        // 4. Explicit Battery uses dynamic scaling (`ondemand` + quick sampling) + battery_cap (1008 MHz = lowest step >= 50% of 1512 MHz),
        //    even on heavy systems or with Rewind/Run-Ahead enabled; only active Fast-Forward temporarily lifts
        //    Battery to `performance` @ 1512 MHz and returns on release.
        for sys in ["gba", "psx"] {
            let root_bat = make_baseos_sysfs(&format!("battery-ff-{sys}"), "ondemand performance", "ondemand");
            let mut p_bat = Power::with_root(&root_bat, root_bat.join("restore.json")).with_system(sys);
            assert!(p_bat.set_performance_baseos(Performance::Battery));
            assert_eq!((gov(&root_bat).as_str(), max(&root_bat).as_str()), ("ondemand", "1008000"), "{sys} Battery caps and scales dynamically");
            assert_eq!(rate(&root_bat), "40000", "{sys} Battery tunes ondemand sampling");
            // Rewind / Run-Ahead does not override explicit Battery (but is remembered for switching back to Auto).
            assert!(!p_bat.set_extra_load_for_host(true, true), "{sys} Battery ignores extra-load governor override");
            assert_eq!((gov(&root_bat).as_str(), max(&root_bat).as_str()), ("ondemand", "1008000"));
            // Off-BaseOS host must be a no-op for fast-forward boost.
            assert!(!p_bat.set_fast_forward_for_host(true, false));
            assert_eq!((gov(&root_bat).as_str(), max(&root_bat).as_str()), ("ondemand", "1008000"));
            // Fast-Forward ON overrides Battery to performance @ 1512 MHz; repeated ON is a no-op.
            assert!(p_bat.set_fast_forward_for_host(true, true));
            assert_eq!((gov(&root_bat).as_str(), max(&root_bat).as_str()), ("performance", "1512000"));
            assert!(!p_bat.set_fast_forward_for_host(true, true), "steady FF must not rewrite sysfs every frame");
            // Fast-Forward OFF drops back to Battery (ondemand @ 1008 MHz).
            assert!(p_bat.set_fast_forward_for_host(false, true));
            assert_eq!((gov(&root_bat).as_str(), max(&root_bat).as_str()), ("ondemand", "1008000"));
            // Switching Battery -> Auto while extra_load_boost is active boosts immediately to performance.
            assert!(p_bat.set_performance_baseos(Performance::Auto));
            assert_eq!((gov(&root_bat).as_str(), max(&root_bat).as_str()), ("performance", "1512000"));
            // Exit restores original shelf governor + full ceiling, and shelf helper puts dynamic scaling back.
            assert!(p_bat.restore());
            assert_eq!((gov(&root_bat).as_str(), max(&root_bat).as_str()), ("ondemand", "1512000"));
            assert!(baseos_set_shelf_governor_under(&root_bat));
            assert_eq!((gov(&root_bat).as_str(), max(&root_bat).as_str()), ("ondemand", "1512000"));
        }

        // 5. Missing or unwritable sysfs fails gracefully (returns false, never panics; works under root too via EISDIR).
        let empty = TestDir::new("power-baseos-missing");
        assert!(!baseos_set_shelf_governor_under(&empty));
        let mut p_missing = Power::with_root(&empty, empty.join("restore.json")).with_system("n64");
        assert!(!p_missing.set_performance_baseos(Performance::Auto));

        let ro = make_baseos_sysfs("ro", "ondemand performance", "performance");
        let gov_file = ro.join("sys/devices/system/cpu/cpufreq/policy0/scaling_governor");
        std::fs::remove_file(&gov_file).unwrap();
        std::fs::create_dir(&gov_file).unwrap();
        let ro_result = baseos_set_shelf_governor_under(&ro);
        assert!(!ro_result, "unwritable scaling_governor must return false cleanly");

        // 6. BaseOS native games (`set_port_for_host(..., true)`) lift from dynamic shelf (`ondemand`)
        //    to `performance` @ 1512 MHz for Auto/Performance (distinct from FAKE-08 `pico-8`),
        //    keep dynamic + battery_cap for Battery, and cleanly restore dynamic shelf + quick sampling on exit.
        for (mode, want_gov, want_max) in [
            (Performance::Auto, "performance", "1512000"),
            (Performance::Performance, "performance", "1512000"),
            (Performance::Battery, "ondemand", "1008000"),
        ] {
            let root = make_baseos_sysfs(&format!("native-{}", mode.value()), "ondemand performance", "ondemand");
            let mut p = Power::with_root(&root, root.join("port.restore"));
            assert!(p.set_port_for_host(mode, true));
            assert_eq!((gov(&root).as_str(), max(&root).as_str()), (want_gov, want_max), "mode {}", mode.value());
            assert!(root.join("port.restore").exists());
            assert!(p.restore());
            assert_eq!((gov(&root).as_str(), max(&root).as_str()), ("ondemand", "1512000"), "restore {}", mode.value());
            assert_eq!(rate(&root), "40000", "restored ondemand shelf keeps quick sampling");
            assert!(!root.join("port.restore").exists());
        }
    }

    // ---- the GPU on BaseOS H700

    const H700_TOP: &str = "648000000";

    /// BaseOS H700 as its kernel 4.9.170 shows it: one CPU cluster and the GPU's devfreq, whose limits read 0 (none).
    fn h700(name: &str) -> (TestDir, PathBuf) {
        let root = TestDir::new(&format!("power-h700-gpu-{name}"));
        let cpu = root.join("sys/devices/system/cpu/cpufreq/policy0");
        std::fs::create_dir_all(&cpu).unwrap();
        for (file, value) in [
            ("scaling_governor", "ondemand"),
            ("scaling_max_freq", "1512000"),
            ("cpuinfo_max_freq", "1512000"),
            ("scaling_available_governors", "ondemand performance"),
            ("scaling_available_frequencies", "480000 1008000 1512000"),
        ] {
            std::fs::write(cpu.join(file), format!("{value}\n")).unwrap();
        }
        let gpu = root.join("sys/class/devfreq/gpu");
        std::fs::create_dir_all(&gpu).unwrap();
        for (file, value) in [
            ("governor", "simple_ondemand"),
            ("available_frequencies", "648000000 600000000 552000000 504000000 456000000 420000000"),
            ("min_freq", "0"),
            ("max_freq", "0"),
        ] {
            std::fs::write(gpu.join(file), format!("{value}\n")).unwrap();
        }
        (root, gpu)
    }

    fn h700_power(root: &Path, system: &str) -> Power {
        Power::with_root(root, root.join("restore.json")).with_system(system)
    }

    fn floor(gpu: &Path) -> String {
        read(&gpu.join("min_freq")).unwrap()
    }

    #[test]
    fn h700_heavy_systems_hold_the_gpu_at_its_top_clock_and_give_it_back() {
        for system in ["psp", "n64", "dc", "dreamcast", "nds", "saturn", "psx"] {
            let (root, gpu) = h700(system);
            let mut p = h700_power(&root, system);
            assert!(p.set_performance_baseos(Performance::Auto));
            assert_eq!(floor(&gpu), H700_TOP, "{system} Auto");
            // Again, and Performance, in the same game: the floor to go back to stays the one before the game.
            assert!(p.set_performance_baseos(Performance::Performance));
            assert_eq!(floor(&gpu), H700_TOP, "{system} Performance");
            assert!(p.restore());
            assert_eq!(floor(&gpu), "0", "{system} after the game");
            assert_eq!(read(&gpu.join("governor")).unwrap(), "simple_ondemand", "{system}: the governor is never touched");
            assert!(!root.join("restore.json").exists());
        }
    }

    #[test]
    fn h700_costly_look_on_a_tv_holds_the_gpu_at_its_top_clock_under_auto_and_lets_go() {
        use crate::video_program::Effect;
        const PANEL: (u32, u32) = (640, 480);
        const TV: (u32, u32) = (1280, 720);
        let (root, gpu) = h700("tv-look");
        let mut p = h700_power(&root, "gb");
        assert!(p.set_performance_baseos(Performance::Auto));
        let as_found = floor(&gpu);
        // What the game does each turn.
        let draw = |p: &mut Power, effect: Effect, view: (u32, u32)| {
            p.set_heavy_picture_for_host(baseos_heavy_picture(effect, view), true);
            floor(&gpu)
        };
        for view in [PANEL, (480, 640)] {
            assert_eq!(draw(&mut p, Effect::PixelTransparency, view), as_found, "{view:?} is the handheld's own screen");
        }
        for effect in [Effect::PixelTransparency, Effect::Trinitron] {
            assert_eq!(draw(&mut p, effect, TV), H700_TOP, "{effect:?} on a TV");
            for cheap in [Effect::Grid, Effect::CrtPhosphor] {
                assert_eq!(draw(&mut p, cheap, TV), as_found, "back with {cheap:?}");
            }
        }
        assert_eq!(draw(&mut p, Effect::Trinitron, TV), H700_TOP);
        assert_eq!(draw(&mut p, Effect::Trinitron, PANEL), as_found, "the TV is gone");
        // Battery, chosen by the player, comes first.
        assert_eq!(draw(&mut p, Effect::PixelTransparency, TV), H700_TOP);
        assert!(p.set_performance_baseos(Performance::Battery));
        assert_eq!(floor(&gpu), as_found, "Battery");
        assert_eq!(draw(&mut p, Effect::Grid, TV), as_found);
        assert_eq!(draw(&mut p, Effect::PixelTransparency, TV), as_found, "a costly Look under Battery");
        assert!(p.set_performance_baseos(Performance::Auto));
        assert_eq!(floor(&gpu), H700_TOP);
        assert!(p.restore());
        assert_eq!(floor(&gpu), as_found, "after the game");
    }

    #[test]
    fn h700_gpu_floor_left_by_a_crash_is_undone_at_the_next_start() {
        let (root, gpu) = h700("crash");
        std::fs::write(gpu.join("min_freq"), "456000000\n").unwrap();
        let mut p = h700_power(&root, "n64");
        assert!(p.set_performance_baseos(Performance::Auto));
        assert_eq!(floor(&gpu), H700_TOP);
        drop(p); // killed: no restore
        assert!(h700_power(&root, "gba").recover());
        assert_eq!(floor(&gpu), "456000000", "the floor found before the game, not a fixed 0");
        assert!(!root.join("restore.json").exists());
        // A game's note that can't be read says nothing about the floor: one at the top clock is lifted all the same.
        std::fs::write(gpu.join("min_freq"), H700_TOP).unwrap();
        std::fs::write(root.join("restore.json"), b"{\"cpu\": {").unwrap();
        assert!(h700_power(&root, "gba").recover_for_host(true));
        assert_eq!(floor(&gpu), "0");
    }

    #[test]
    fn h700_gpu_floor_that_cant_be_read_at_the_games_end_goes_back_later() {
        let (root, gpu) = h700("unreadable");
        let note = root.join("restore.json");
        std::fs::write(gpu.join("min_freq"), "456000000\n").unwrap();
        let mut p = h700_power(&root, "n64");
        assert!(p.set_performance_baseos(Performance::Auto));
        unreadable(&gpu);
        assert!(!p.restore(), "whose value is in there can't be told");
        assert!(note.exists());
        let _ = h700_power(&root, "gba").recover();
        assert!(note.exists(), "still open");
        readable(&gpu);
        assert_eq!(floor(&gpu), H700_TOP);
        assert!(h700_power(&root, "gba").recover());
        assert_eq!(floor(&gpu), "456000000");
        assert!(!note.exists());
    }

    #[test]
    fn h700_a_floor_left_open_outlives_the_next_games_note() {
        for system in ["gba", "n64"] {
            let (root, gpu) = h700(&format!("open-{system}"));
            std::fs::write(gpu.join("min_freq"), "456000000\n").unwrap();
            let mut p = h700_power(&root, "n64");
            assert!(p.set_performance_baseos(Performance::Auto));
            unreadable(&gpu);
            p.restore();
            // The next game starts and notes its own while the floor still can't be read; then it is killed.
            let mut next = h700_power(&root, system);
            next.recover();
            assert!(next.set_performance_baseos(Performance::Auto));
            drop(next);
            readable(&gpu);
            assert!(h700_power(&root, "gba").recover());
            assert_eq!(floor(&gpu), "456000000", "{system}: the floor before the first game");
            assert!(!root.join("restore.json").exists());
            // Readable again when the next game starts: never noted as the system's own.
            let mut p = h700_power(&root, "n64");
            assert!(p.set_performance_baseos(Performance::Auto));
            unreadable(&gpu);
            p.restore();
            readable(&gpu);
            let mut next = h700_power(&root, system);
            assert!(next.set_performance_baseos(Performance::Auto));
            assert_eq!(floor(&gpu), if system == "gba" { "456000000" } else { H700_TOP });
            assert!(next.restore());
            assert_eq!(floor(&gpu), "456000000", "{system}");
        }
    }

    #[test]
    fn a_note_with_something_open_outlives_a_game_that_changes_nothing() {
        let (root, gpu) = h700("open-idle");
        let mut p = h700_power(&root, "n64");
        assert!(p.set_performance_baseos(Performance::Auto));
        unreadable(&gpu);
        p.restore();
        assert!(!h700_power(&root, "gba").restore());
        assert!(root.join("restore.json").exists(), "the only record of the floor before");
        readable(&gpu);
        assert!(h700_power(&root, "gba").restore());
        assert_eq!(floor(&gpu), "0");
        assert!(!root.join("restore.json").exists());
    }

    #[test]
    fn h700_a_floor_in_another_note_moves_into_the_one_of_the_game_that_starts() {
        const FLOOR: &str = "sys/class/devfreq/gpu/min_freq";
        let ours = |wrote: &str, original: &str| format!(r#"{{"cpu": {{}}, "fan_zone": "", "fan": {{}}, "ours": {{"{FLOOR}": ["{wrote}", "{original}"]}}}}"#);
        // (this game's note, the other's, what is in there now, what has to be)
        for (i, (own, other, now, want)) in [
            (None, ours("648000000", "456000000"), "648000000", "456000000"),
            // Killed in the middle of the move: in both notes.
            (Some(ours("648000000", "456000000")), ours("648000000", "456000000"), "648000000", "456000000"),
            // This one was noted while the other's floor was in there.
            (Some(ours("648000000", "600000000")), ours("600000000", "456000000"), "648000000", "456000000"),
            // Damaged: only the other note knows the floor.
            (Some(r#"{"cpu": {"policy0": ["ondem"#.into()), ours("648000000", "456000000"), "648000000", "456000000"),
            (None, ours("648000000", "456000000"), "504000000", "504000000"),
        ]
        .into_iter()
        .enumerate()
        {
            for later in [false, true] {
                let (root, gpu) = h700(&format!("move-{i}-{later}"));
                let (note, theirs) = (root.join("restore.json"), root.join("other.restore"));
                std::fs::write(gpu.join("min_freq"), now).unwrap();
                if let Some(own) = &own {
                    std::fs::write(&note, own).unwrap();
                }
                std::fs::write(&theirs, &other).unwrap();
                let lease = Lease::take(&root.join("lock"), Duration::ZERO, || false);
                if later {
                    unreadable(&gpu);
                    assert!(h700_power(&root, "gba").start_after(lease.as_ref(), &[&theirs]));
                    assert!(note.exists() && !theirs.exists(), "{i}: one record, in the note of the game that runs");
                    readable(&gpu);
                }
                assert!(h700_power(&root, "gba").start_after(lease.as_ref(), &[&theirs]));
                assert_eq!(floor(&gpu), want, "{i}, later {later}");
                assert!(!note.exists() && !theirs.exists(), "{i}: nothing is open");
            }
        }
    }

    #[test]
    fn h700_only_the_floor_leaves_the_other_note_and_only_with_the_lease() {
        let (root, gpu) = h700("move-part");
        let theirs = root.join("other.restore");
        std::fs::write(gpu.join("min_freq"), "456000000").unwrap();
        let mut p = Power::with_root(&root, &theirs);
        assert!(p.set_port_for_host(Performance::Auto, true));
        let before = std::fs::read(&theirs).unwrap();
        // It may still run: nothing of it is touched.
        assert!(!h700_power(&root, "gba").start_after(None, &[&theirs]));
        assert_eq!((std::fs::read(&theirs).unwrap(), floor(&gpu).as_str()), (before, H700_TOP));
        drop(p); // killed
        let lease = Lease::take(&root.join("lock"), Duration::ZERO, || false);
        assert!(h700_power(&root, "gba").start_after(lease.as_ref(), &[&theirs]));
        assert_eq!(floor(&gpu), "456000000");
        let left: Saved = serde_json::from_slice(&std::fs::read(&theirs).unwrap()).unwrap();
        assert!(left.ours.is_empty() && left.cpu["policy0"].0 == "ondemand", "the CPU's part is still the other's: {left:?}");
    }

    /// Whatever a game does whose start didn't get the lease, on any system: no clock, no fan trip and no note changes, and the
    /// same handle works once it has it.
    #[test]
    fn without_the_lease_nothing_is_written_until_it_comes() {
        type Step = fn(&mut Power) -> bool;
        let steps: [(&str, Step); 9] = [
            ("BaseOS", |p| p.set_performance_baseos(Performance::Auto)),
            ("BaseOS fast-forward", |p| p.set_fast_forward_for_host(true, true)),
            ("H700", |p| p.set_performance_on(Performance::Auto, true)),
            ("Battery", |p| p.set_performance_on(Performance::Battery, false)),
            ("TrimUI Brick", |p| p.set_performance_brick(Performance::Auto, true)),
            ("big emulator", |p| p.set_guest_on(Performance::Performance, false, false)),
            ("fan", |p| p.set_fan(Fan::Cool)),
            ("clean-up", |p| p.recover_for_host(true)),
            ("end", |p| p.restore()),
        ];
        let f = Fake::new("no-lease");
        let gpu = f.0.join("sys/class/devfreq/gpu");
        std::fs::create_dir_all(&gpu).unwrap();
        for (file, value) in [("available_frequencies", "648000000 600000000 456000000"), ("min_freq", "456000000"), ("max_freq", "600000000")] {
            std::fs::write(gpu.join(file), value).unwrap();
        }
        let (own, theirs) = (f.0.join("restore.json"), f.0.join("other.restore"));
        let all = || {
            let mut v = Vec::new();
            let mut dirs = vec![f.0.to_path_buf()];
            while let Some(d) = dirs.pop() {
                for e in std::fs::read_dir(&d).unwrap().flatten() {
                    match e.file_type().unwrap().is_dir() {
                        true => dirs.push(e.path()),
                        false => v.push((e.path(), std::fs::read(e.path()).unwrap())),
                    }
                }
            }
            v.sort();
            v
        };
        let mut wrong = Vec::new();
        // The game before is a port, or one of the same start path: then even the note's file is the same.
        for note in [&theirs, &own] {
            let mut before = Power::with_root(&f.0, note).with_system("n64");
            assert!(before.set_performance_baseos(Performance::Auto));
            std::fs::write(gpu.join("max_freq"), "0").unwrap();
            let there = all();
            for (what, step) in steps {
                let mut p = f.power().with_system("n64");
                for (when, did) in [("start", p.start_after(None, &[&theirs])), (what, step(&mut p)), ("end", p.restore())] {
                    if did || all() != there {
                        wrong.push(format!("{what}, over {}: {when}", note.display()));
                    }
                }
            }
            assert!(wrong.is_empty(), "written without the lease:\n{}", wrong.join("\n"));
            before.restore();
            assert_eq!(floor(&gpu), "456000000");
            std::fs::write(gpu.join("max_freq"), "600000000").unwrap();
        }
        let mut p = f.power().with_system("n64");
        p.start_after(None, &[&theirs]);
        assert!(!p.set_performance_baseos(Performance::Auto));
        let lease = Lease::take(&f.0.join("lock"), Duration::ZERO, || false);
        assert!(!p.start_after(lease.as_ref(), &[&theirs]), "nothing was left behind");
        assert!(p.set_performance_baseos(Performance::Auto));
        assert_eq!(floor(&gpu), "600000000");
        assert!(p.restore());
        assert_eq!(floor(&gpu), "456000000");
    }

    #[test]
    fn h700_somebody_elses_floor_stays() {
        let (root, gpu) = h700("foreign");
        let mut p = h700_power(&root, "n64");
        assert!(p.set_performance_baseos(Performance::Auto));
        unreadable(&gpu);
        p.restore();
        readable(&gpu);
        std::fs::write(gpu.join("min_freq"), "504000000\n").unwrap();
        assert!(h700_power(&root, "gba").recover());
        assert_eq!(floor(&gpu), "504000000");
        assert!(!root.join("restore.json").exists(), "nothing of ours is open");
    }

    /// `min_freq` reads as `value` and takes no write, for root neither: a sealed memory file.
    fn sealed(gpu: &Path, value: &str) -> std::fs::File {
        use std::io::Write as _;
        use std::os::fd::{AsRawFd, FromRawFd};
        // SAFETY: memfd_create returns a new descriptor or -1; the File takes ownership of it.
        let mut f = unsafe {
            let fd = libc::memfd_create(c"min_freq".as_ptr(), libc::MFD_CLOEXEC | libc::MFD_ALLOW_SEALING);
            assert!(fd >= 0);
            std::fs::File::from_raw_fd(fd)
        };
        f.write_all(value.as_bytes()).unwrap();
        // SAFETY: fcntl(2) on our own descriptor.
        assert_eq!(unsafe { libc::fcntl(f.as_raw_fd(), libc::F_ADD_SEALS, libc::F_SEAL_WRITE | libc::F_SEAL_GROW | libc::F_SEAL_SHRINK) }, 0);
        let node = gpu.join("min_freq");
        let _ = std::fs::remove_file(&node);
        std::os::unix::fs::symlink(format!("/proc/self/fd/{}", f.as_raw_fd()), &node).unwrap();
        assert_eq!((read(&node).as_deref(), write(&node, "1")), (Some(value), false));
        f
    }

    #[test]
    fn h700_a_floor_refused_after_it_was_read_changes_nothing() {
        let (root, gpu) = h700("refused");
        let _node = sealed(&gpu, "456000000");
        let mut p = h700_power(&root, "n64");
        assert!(p.set_performance_baseos(Performance::Auto), "the CPU's profile still applies");
        assert_eq!(floor(&gpu), "456000000");
        assert!(p.restore(), "the original is in there");
        assert!(!root.join("restore.json").exists());
    }

    #[test]
    fn h700_a_new_limit_during_the_game_leaves_no_floor_behind() {
        // 600 MHz is ours, then the system allows 648: that write is refused after the note names it, as a crash between the two.
        let start = |name: &str| {
            let (root, gpu) = h700(name);
            std::fs::write(gpu.join("min_freq"), "456000000\n").unwrap();
            std::fs::write(gpu.join("max_freq"), "600000000\n").unwrap();
            let mut p = h700_power(&root, "n64");
            assert!(p.set_performance_baseos(Performance::Auto));
            assert_eq!(floor(&gpu), "600000000");
            std::fs::write(gpu.join("max_freq"), "648000000\n").unwrap();
            (root, gpu, p)
        };
        let writable = |gpu: &Path, value: &str| {
            std::fs::remove_file(gpu.join("min_freq")).unwrap();
            std::fs::write(gpu.join("min_freq"), value).unwrap();
        };
        let (root, gpu, mut p) = start("new-limit-crash");
        let node = sealed(&gpu, "600000000");
        assert!(p.set_performance_baseos(Performance::Auto));
        drop((p, node));
        writable(&gpu, "600000000");
        assert!(h700_power(&root, "gba").recover());
        assert_eq!(floor(&gpu), "456000000", "after a crash");
        // The game goes on and ends: the floor can't be put back while it takes no write, and is later.
        let (root, gpu, mut p) = start("new-limit-end");
        let node = sealed(&gpu, "600000000");
        assert!(p.set_performance_baseos(Performance::Auto));
        assert!(!p.restore());
        drop(node);
        writable(&gpu, "600000000");
        assert!(h700_power(&root, "gba").recover());
        assert_eq!(floor(&gpu), "456000000", "after the game's end");
        // Once 648 is in, 600 is no longer ours.
        let (root, gpu, mut p) = start("new-limit-done");
        assert!(p.set_performance_baseos(Performance::Auto));
        assert_eq!(floor(&gpu), H700_TOP);
        drop(p);
        std::fs::write(gpu.join("min_freq"), "600000000\n").unwrap();
        assert!(h700_power(&root, "gba").recover());
        assert_eq!(floor(&gpu), "600000000", "somebody else's by now");
    }

    #[test]
    fn a_damaged_note_lifts_the_gpu_floor_only_after_a_baseos_game() {
        let cut = r#"{"cpu": {"policy0": ["ondem"#;
        let fan = "{\n  \"cpu\": {},\n  \"fan_zone\": \"thermal_zone6\",\n  \"fan\": {\"trip";
        let outside = Path::new(OUTSIDE_RESTORE_FILE).file_name().unwrap().to_str().unwrap();
        for (i, (file, note, baseos, want)) in [
            ("pocket-core.restore", cut, true, "0"),
            ("pocket-core.restore", cut, false, H700_TOP),
            ("pocket-core.restore", fan, true, H700_TOP),
            (outside, cut, true, H700_TOP),
        ]
        .into_iter()
        .enumerate()
        {
            let (root, gpu) = h700(&format!("damaged-{i}"));
            std::fs::write(gpu.join("min_freq"), H700_TOP).unwrap();
            std::fs::write(root.join(file), note).unwrap();
            assert!(Power::with_root(&root, root.join(file)).recover_for_host(baseos));
            assert_eq!(floor(&gpu), want, "{file}, BaseOS {baseos}: {note}");
            assert!(root.join(format!("{file}.bad")).exists());
        }
    }

    #[test]
    fn h700_light_systems_raise_the_gpu_only_for_performance_and_fast_forward() {
        let (root, gpu) = h700("light");
        let mut p = h700_power(&root, "gba");
        assert!(p.set_performance_baseos(Performance::Auto));
        assert_eq!(floor(&gpu), "0", "Auto");
        assert!(p.set_extra_load_for_host(true, true));
        assert_eq!(floor(&gpu), "0", "Rewind and Run-Ahead need the CPU, not the GPU");
        assert!(p.set_fast_forward_for_host(true, true));
        assert_eq!(floor(&gpu), H700_TOP, "Fast-Forward");
        assert!(p.set_fast_forward_for_host(false, true));
        assert_eq!(floor(&gpu), "0", "after Fast-Forward");
        assert!(p.set_performance_baseos(Performance::Performance));
        assert_eq!(floor(&gpu), H700_TOP, "Performance");
        assert!(p.set_performance_baseos(Performance::Auto));
        assert_eq!(floor(&gpu), "0", "back to Auto");
        assert!(p.restore());
        assert_eq!(floor(&gpu), "0");
    }

    #[test]
    fn h700_battery_never_raises_the_gpu() {
        let (root, gpu) = h700("battery");
        let mut p = h700_power(&root, "psp");
        assert!(p.set_performance_baseos(Performance::Battery));
        assert_eq!(floor(&gpu), "0");
        assert!(p.set_fast_forward_for_host(true, true));
        assert_eq!(floor(&gpu), "0", "Fast-Forward lifts the CPU only");
        assert!(p.set_fast_forward_for_host(false, true));
        // Auto raised it, then Battery in the pause menu: down at once, not at the end of the game.
        assert!(p.set_performance_baseos(Performance::Auto));
        assert_eq!(floor(&gpu), H700_TOP);
        assert!(p.set_performance_baseos(Performance::Battery));
        assert_eq!(floor(&gpu), "0");
        assert!(p.restore());
        assert_eq!(floor(&gpu), "0");
    }

    #[test]
    fn h700_native_games_raise_the_gpu_unless_on_battery() {
        for (mode, want) in [(Performance::Auto, H700_TOP), (Performance::Performance, H700_TOP), (Performance::Battery, "0")] {
            let (root, gpu) = h700(&format!("port-{}", mode.value()));
            let mut p = Power::with_root(&root, root.join("port.restore"));
            assert!(p.set_port_for_host(mode, true));
            assert_eq!(floor(&gpu), want, "{}", mode.value());
            assert!(p.restore());
            assert_eq!(floor(&gpu), "0", "{}", mode.value());
        }
    }

    #[test]
    fn h700_gpu_clock_comes_from_the_kernels_list_within_its_limit() {
        let (root, gpu) = h700("limit");
        std::fs::write(gpu.join("max_freq"), "600000000\n").unwrap();
        let mut p = h700_power(&root, "n64");
        assert!(p.set_performance_baseos(Performance::Auto));
        assert_eq!(floor(&gpu), "600000000", "never above the system's own limit");
        assert!(p.restore());
        // Without the list nothing is guessed.
        std::fs::remove_file(gpu.join("available_frequencies")).unwrap();
        assert!(p.set_performance_baseos(Performance::Auto));
        assert_eq!(floor(&gpu), "0");
        assert!(p.restore());
    }

    #[test]
    fn h700_without_a_usable_gpu_node_the_cpu_profile_still_applies() {
        let cpu = |root: &Path| read(&root.join("sys/devices/system/cpu/cpufreq/policy0/scaling_governor")).unwrap();
        let (root, gpu) = h700("missing");
        std::fs::remove_dir_all(&gpu).unwrap();
        let mut p = h700_power(&root, "n64");
        assert!(p.set_performance_baseos(Performance::Auto));
        assert_eq!(cpu(&root), "performance");
        assert!(p.restore());
        assert!(!gpu.exists());
        // A floor that doesn't read either (a folder in its place fails for root too).
        let (root, gpu) = h700("unreadable-node");
        std::fs::remove_file(gpu.join("min_freq")).unwrap();
        std::fs::create_dir(gpu.join("min_freq")).unwrap();
        let mut p = h700_power(&root, "n64");
        assert!(p.set_performance_baseos(Performance::Auto));
        assert_eq!(cpu(&root), "performance");
        assert!(p.restore());
        assert_eq!(cpu(&root), "ondemand");
    }

    #[test]
    fn other_systems_gpu_nodes_are_left_alone_by_the_h700_floor() {
        // ROCKNIX and PaperPlaneOS name the same GPU `1800000.gpu`; the SM8250's is `3d00000.gpu`.
        let (root, gpu) = h700("other-names");
        let other = root.join("sys/class/devfreq/1800000.gpu");
        std::fs::rename(&gpu, &other).unwrap();
        let mut p = h700_power(&root, "n64");
        assert!(p.set_performance_baseos(Performance::Performance));
        assert_eq!(floor(&other), "0");
        assert!(p.restore());
        // The CPU profile of the other H700 systems leaves the GPU alone as well, under either name.
        let (root, gpu) = h700("not-baseos");
        let mut p = h700_power(&root, "n64");
        assert!(p.set_performance_on(Performance::Performance, true));
        assert_eq!(floor(&gpu), "0");
        assert!(p.restore());
    }
}
