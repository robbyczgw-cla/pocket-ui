//! How many core frames a display refresh runs, Linux's rule for a player that is woken by the screen.
//!
//! pocket-core (Linux) runs a core once per display refresh when the core's rate is within 5 % of the screen's (a SNES at
//! 60.10 fps on a 60 Hz screen), and feeds its sound at the display rate so the pitch stays right (`audio_skew`); further
//! off (50 Hz games, 75 Hz arcade boards) frames are scheduled by time. Android's player is called once per refresh by
//! `GLSurfaceView`, but until 17.11.2026 it ran the core by the wall clock against the core's own rate: the deadline
//! drifted through the refresh (one frame in ten seconds for a SNES), and while it stood near the moment the call came,
//! the call's jitter of a millisecond decided between no core frame and two. Seconds of repeated and skipped pictures
//! every ten seconds, and the "two" refreshes ran bsnes twice in one refresh (Retroid Pocket Mini V2, 0.5.0-android.5:
//! "SNES lags"). [`Pacer`] counts refreshes instead, on a grid that follows the calls, so a late or early call by less
//! than half a refresh is still one refresh.
//!
//! [`Placement`] keeps the player's thread off a big.LITTLE chip's little cores while a game plays: a light frame placed
//! there by the scheduler missed the refresh (SNES Original Mode 7 on the Mini V2, 17.11.2026).
//!
//! Since 18.11.2026 pocket-core on Linux runs on this module too (its own clock was a second one): the pacing exists once.
//! Its loop waits for [`Pacer::next_refresh`] after the swap, and a light core catches up a missed refresh (it fits in
//! the next one), a heavy one doesn't ([`Pacer::took`]).
//!
//! [`Stats`] is the player's `player pacing:` log line: repeated and doubled pictures, the core's time per frame and the
//! gaps between calls, for a measurement on the device without a debug build.

use std::time::{Duration, Instant};

/// The band in which the core runs once per refresh (Linux's `sync_audio_rate`).
pub const LOCK_BAND: std::ops::Range<f64> = 0.95..1.05;
/// At most this many core frames in one refresh (a compositor far below the core's rate).
pub const MAX_PER_REFRESH: u32 = 4;
/// Panels at least this fast lock a core to every second, third or fourth refresh ([`refreshes_per_frame`]): a 60 fps
/// game on the 120 Hz panels of the Retroid Pocket 6, the Odin 2 Portal, the Odin 3 and the Thor. Below it (every 60 Hz
/// handheld) the rule is the one-per-refresh band alone, as before 01.12.2026: a 30 fps core on 60 Hz still goes by time.
pub const HIGH_REFRESH_HZ: f64 = 80.0;
/// The band for a core run every second to fourth refresh: tighter than [`LOCK_BAND`], because a locked game runs at the
/// panel's pace and its sound is pitched by the same factor. Every console near 60 Hz fits (PlayStation's interlaced
/// 59.29 on 120 Hz is 1.2 % off); a PAL game on 144 Hz (50 against 48, 4 %) goes by time instead of a pitch a hi-fi ear
/// hears, and on a panel this fast a picture held one refresh longer is half a 60 Hz refresh.
pub const DIVISOR_BAND: std::ops::Range<f64> = 0.98..1.02;
/// The most refreshes one core frame is shown for (a 30 fps core on 120 Hz).
pub const MAX_DIVISOR: u32 = 4;

/// How many display refreshes show each core frame when the core is locked to the panel: 1 within 5 % of the display's
/// rate; on a panel of [`HIGH_REFRESH_HZ`] or more also 2, 3 or 4 where the display's rate is that multiple of the core's
/// within [`DIVISOR_BAND`] (60 on 120, 30 on 90, 48 on 144, 50 on 100). None: frames go by time.
pub fn refreshes_per_frame(core_fps: f64, display_hz: f64) -> Option<u32> {
    if !(core_fps > 0.0 && display_hz > 0.0) {
        return None;
    }
    if LOCK_BAND.contains(&(display_hz / core_fps)) {
        return Some(1);
    }
    if display_hz < HIGH_REFRESH_HZ {
        return None;
    }
    (2..=MAX_DIVISOR).find(|&k| DIVISOR_BAND.contains(&(display_hz / (core_fps * k as f64))))
}

/// Whether the core is locked to the display's refreshes ([`refreshes_per_frame`]): once per refresh within 5 % of the
/// display's rate, or every second to fourth refresh on a fast panel.
pub fn locked(core_fps: f64, display_hz: f64) -> bool {
    refreshes_per_frame(core_fps, display_hz).is_some()
}

/// The factor the core's sample rate is multiplied by: a locked core plays its samples at the display's pace (Linux's
/// `skew`; a core every second refresh at half of it); 1.0 when frames go by time.
pub fn audio_skew(core_fps: f64, display_hz: f64) -> f64 {
    match refreshes_per_frame(core_fps, display_hz) {
        Some(k) => display_hz / (core_fps * k as f64),
        None => 1.0,
    }
}

/// The CPU the calling thread runs on (the player's line: a big or a little core), -1 where unknown.
pub fn current_cpu() -> i32 {
    #[cfg(any(target_os = "linux", target_os = "android"))]
    {
        // SAFETY: sched_getcpu takes no arguments and only reads the calling thread's CPU.
        unsafe { libc::sched_getcpu() }
    }
    #[cfg(not(any(target_os = "linux", target_os = "android")))]
    {
        -1
    }
}

/// The CPUs a core's thread keeps to: every CPU above the slowest cluster, None where all CPUs are alike (or unknown).
///
/// Android's scheduler places a thread by its recent load. A SNES in Original Mode 7 (bsnes, about 7 ms of a 16.7 ms
/// refresh on a mid core, then asleep until the next buffer) looked light enough for the little cores now and then, where
/// the same frame took 19-22 ms and missed the refresh: 1-4 repeated pictures every ten seconds on the Retroid Pocket
/// Mini V2 (SM8250, 17.11.2026), while the heavier HD 2x stayed on the mid cores and had none. Kept off the little cores
/// the frame stays at 7-8 ms, at the mid cores' lowest clock (no extra heat).
pub fn fast_cpus(capacities: &[(usize, u32)]) -> Option<Vec<usize>> {
    let slowest = capacities.iter().map(|&(_, c)| c).min()?;
    let fastest = capacities.iter().map(|&(_, c)| c).max()?;
    // Clusters within a tenth of each other are one kind of core (a kernel may round a cluster's capacity per CPU).
    if slowest == 0 || fastest as f64 <= slowest as f64 * 1.1 {
        return None;
    }
    let fast: Vec<usize> = capacities.iter().filter(|&&(_, c)| c as f64 > slowest as f64 * 1.1).map(|&(cpu, _)| cpu).collect();
    (!fast.is_empty()).then_some(fast)
}

/// Each CPU's capacity under `root` (`/` on the device): `cpu_capacity` (1024 for the fastest), else the highest clock
/// it may run at (kHz). Empty without either (a container, a phone that hides them).
pub fn cpu_capacities(root: &std::path::Path) -> Vec<(usize, u32)> {
    let read = |cpu: usize, file: &str| -> Option<u32> {
        std::fs::read_to_string(root.join(format!("sys/devices/system/cpu/cpu{cpu}/{file}"))).ok()?.trim().parse().ok()
    };
    let mut by_capacity = Vec::new();
    let mut by_clock = Vec::new();
    for cpu in 0..64 {
        if !root.join(format!("sys/devices/system/cpu/cpu{cpu}")).is_dir() {
            break;
        }
        if let Some(c) = read(cpu, "cpu_capacity") {
            by_capacity.push((cpu, c));
        }
        if let Some(khz) = read(cpu, "cpufreq/cpuinfo_max_freq") {
            by_clock.push((cpu, khz));
        }
    }
    let sysfs = if !by_capacity.is_empty() && by_capacity.len() >= by_clock.len() { by_capacity } else { by_clock };
    // A sandbox may show some CPUs' files and hide the others': sysfs only where it covers every CPU the kernel lists.
    let kinds = cpuinfo_kinds(&std::fs::read_to_string(root.join("proc/cpuinfo")).unwrap_or_default());
    // …and only where the kinds tell the cores apart (two clusters of one part keep the clocks sysfs gave).
    if sysfs.len() >= kinds.len() || fast_cpus(&kinds).is_none() { sysfs } else { kinds }
}

/// The little cores' part numbers in `/proc/cpuinfo` (implementer, part): Arm's Cortex-A32/A34/A53/A35/A55/A510/A520 and
/// Qualcomm's Kryo "Silver" cores built on them.
const LITTLE_PARTS: &[(u32, u32)] =
    &[(0x41, 0xd01), (0x41, 0xd02), (0x41, 0xd03), (0x41, 0xd04), (0x41, 0xd05), (0x41, 0xd46), (0x41, 0xd80), (0x51, 0x801), (0x51, 0x803), (0x51, 0x805)];

/// Each CPU's kind from `/proc/cpuinfo` where a phone's sandbox hides the sysfs files (some Android phones refuse an app
/// `cpu_capacity` and `cpuinfo_max_freq`; without a fallback the player kept to all CPUs and Android's scheduler placed a
/// SNES frame on a little core now and then, where it missed the refresh): 100 for a little core, 200 for any other, so
/// [`fast_cpus`] keeps to the big ones. Empty when the file names no parts (all CPUs then count as alike).
pub fn cpuinfo_kinds(cpuinfo: &str) -> Vec<(usize, u32)> {
    let hex = |v: &str| u32::from_str_radix(v.trim().trim_start_matches("0x"), 16).ok();
    let mut out = Vec::new();
    let (mut cpu, mut implementer) = (None, None);
    for line in cpuinfo.lines() {
        let Some((key, value)) = line.split_once(':') else { continue };
        match key.trim() {
            "processor" => (cpu, implementer) = (value.trim().parse::<usize>().ok(), None),
            "CPU implementer" => implementer = hex(value),
            "CPU part" => {
                if let (Some(n), Some(part)) = (cpu.take(), hex(value)) {
                    let little = LITTLE_PARTS.contains(&(implementer.unwrap_or(0x41), part));
                    out.push((n, if little { 100 } else { 200 }));
                }
            }
            _ => {}
        }
    }
    out
}

/// A CPU's clock now in MHz (`scaling_cur_freq`), 0 where unknown.
pub fn cpu_mhz(root: &std::path::Path, cpu: i32) -> u32 {
    if cpu < 0 {
        return 0;
    }
    std::fs::read_to_string(root.join(format!("sys/devices/system/cpu/cpu{cpu}/cpufreq/scaling_cur_freq")))
        .ok()
        .and_then(|s| s.trim().parse::<u32>().ok())
        .map_or(0, |khz| khz / 1000)
}

/// "4-7", "0,2,4-5": the CPUs for the log line.
pub fn cpu_list(cpus: &[usize]) -> String {
    let mut out: Vec<String> = Vec::new();
    let mut i = 0;
    while i < cpus.len() {
        let mut j = i;
        while j + 1 < cpus.len() && cpus[j + 1] == cpus[j] + 1 {
            j += 1;
        }
        out.push(if j > i { format!("{}-{}", cpus[i], cpus[j]) } else { cpus[i].to_string() });
        i = j + 1;
    }
    out.join(",")
}

/// Keeps the calling thread (the player's, which runs the core) on [`fast_cpus`] while a game plays. Asked again every
/// ten seconds: Android moves an app between CPU sets when it leaves and comes back, which can reset the thread's CPUs.
#[derive(Debug, Clone)]
pub struct Placement {
    fast: Option<Vec<usize>>,
    slow: Vec<usize>,
    asked: Option<Instant>,
    /// The last request was refused (a kernel or a sandbox that does not allow it): the line says so.
    refused: bool,
}

/// How often [`Placement::keep`] asks again.
pub const PLACEMENT_EVERY: Duration = Duration::from_secs(10);

impl Placement {
    /// From the CPUs' capacities (see [`cpu_capacities`]).
    pub fn new(capacities: &[(usize, u32)]) -> Self {
        let fast = fast_cpus(capacities);
        let slow = match &fast {
            Some(fast) => capacities.iter().map(|&(cpu, _)| cpu).filter(|cpu| !fast.contains(cpu)).collect(),
            None => Vec::new(),
        };
        Placement { fast, slow, asked: None, refused: false }
    }

    /// The device's CPUs.
    pub fn of_this_device() -> Self {
        Self::new(&cpu_capacities(std::path::Path::new("/")))
    }

    /// The CPUs kept to, None for all.
    pub fn fast(&self) -> Option<&[usize]> {
        self.fast.as_deref()
    }

    /// Whether `cpu` is one of the slowest cluster's (a frame there is the risk this placement is for).
    pub fn is_slow(&self, cpu: i32) -> bool {
        cpu >= 0 && self.slow.contains(&(cpu as usize))
    }

    /// Whether a request is due at `now` (the first call, then every [`PLACEMENT_EVERY`]).
    pub fn due(&self, now: Instant) -> bool {
        self.fast.is_some() && self.asked.is_none_or(|at| now.saturating_duration_since(at) >= PLACEMENT_EVERY)
    }

    /// The first call and every [`PLACEMENT_EVERY`]: asks the kernel to run the calling thread on the fast CPUs only.
    pub fn keep(&mut self, now: Instant) {
        if !self.due(now) {
            return;
        }
        self.asked = Some(now);
        self.refused = !self.fast.as_deref().is_some_and(set_thread_cpus);
    }

    /// A pause or a menu: the next [`Placement::keep`] asks again at once.
    pub fn again(&mut self) {
        self.asked = None;
    }

    /// The line's `fast_cpus=`: "4-7", "all" (all alike), "4-7!" (refused).
    pub fn label(&self) -> String {
        match &self.fast {
            Some(fast) => format!("{}{}", cpu_list(fast), if self.refused { "!" } else { "" }),
            None => "all".into(),
        }
    }
}

/// The calling thread on `cpus` only. False when the kernel refuses (none of them allowed in its CPU set, a sandbox).
fn set_thread_cpus(cpus: &[usize]) -> bool {
    #[cfg(any(target_os = "linux", target_os = "android"))]
    {
        // SAFETY: a zeroed cpu_set_t is the empty set; CPU_SET only writes bits inside it for CPUs below its size;
        // sched_setaffinity(0, …) reads the set for the calling thread.
        unsafe {
            let mut set: libc::cpu_set_t = std::mem::zeroed();
            libc::CPU_ZERO(&mut set);
            for &cpu in cpus.iter().filter(|&&c| c < 8 * std::mem::size_of::<libc::cpu_set_t>()) {
                libc::CPU_SET(cpu, &mut set);
            }
            libc::sched_setaffinity(0, std::mem::size_of::<libc::cpu_set_t>(), &set) == 0
        }
    }
    #[cfg(not(any(target_os = "linux", target_os = "android")))]
    {
        let _ = cpus;
        false
    }
}

/// The share of a refresh that catching up may take: after a missed refresh the core runs the refreshes it owes only
/// when their frames fit in this much of the next one (see [`Pacer::took`]).
pub const CATCH_UP_SHARE: f64 = 0.75;

/// The refresh grid and, for cores off the display's rate, the core time owed.
///
/// Both players use it: Android's is called once per refresh by `GLSurfaceView`; pocket-core on Linux calls it once per
/// turn of its own loop and waits for [`Pacer::next_refresh`] after the swap (vsync alone lets a frame through early on
/// some compositors, and with the screen off nothing is swapped at all).
#[derive(Debug, Clone)]
pub struct Pacer {
    core: f64,
    refresh: f64,
    /// Where the last counted refresh was, in the call's time; follows the calls slowly.
    grid: Option<Instant>,
    owed: f64,
    /// The core's time per frame (seconds, smoothed; 0 until [`Pacer::took`] is told). A core that can't run the
    /// refreshes it owes inside one refresh doesn't try: it would miss the next refresh too, and the next call would
    /// owe even more (a light core catches up, a heavy one slows down for a moment, as before 18.11.2026 on Linux).
    per_frame: f64,
    /// Refreshes the last call came late by: the screen showed the previous picture again that often.
    missed: u32,
    /// Locked every second to fourth refresh: the refreshes counted since the last core frame's (0 on its refresh).
    phase: u32,
    /// The last call was one of those refreshes between two core frames: no frame was due, by plan.
    resting: bool,
    /// The last call intentionally ran zero frames (either `resting` in `every-k-refreshes` mode,
    /// or a planned idle refresh in `by-time` mode such as PAL 50 Hz on a 60 Hz panel).
    planned_idle: bool,
}

impl Pacer {
    pub fn new(core_fps: f64, display_hz: f64) -> Self {
        let mut p = Pacer { core: 60.0, refresh: 60.0, grid: None, owed: 0.0, per_frame: 0.0, missed: 0, phase: 0, resting: false, planned_idle: false };
        p.set_rates(core_fps, display_hz);
        p
    }

    /// What one frame costs the player, measured by it (plain play only: no fast-forward, rewind or run-ahead): the whole
    /// turn with the picture and the swap, not the core's run alone. A 3D core runs in under a millisecond and draws for
    /// 30 (Mario Kart 64 on an H700): judged by its run it would catch up and lose a picture each time.
    pub fn took(&mut self, per_frame: Duration) {
        let t = per_frame.as_secs_f64();
        // One slow frame (a stall, the very frame that missed the refresh) counts as twice the usual at most: it is no
        // reason to stop catching up. A core that really got slower gets there within a few dozen frames.
        self.per_frame = if self.per_frame == 0.0 { t } else { self.per_frame * 0.8 + t.min(self.per_frame * 2.0) * 0.2 };
    }

    /// Refreshes the last [`Pacer::due`] came late by (0: on time). A player's `player pacing:` line counts them
    /// (`Stats::missed`): each one is a picture the screen showed twice, whether the core then caught up or not.
    pub fn missed(&self) -> u32 {
        self.missed
    }

    /// When the next refresh is due on the grid: a player that drives its own loop waits until then after the swap.
    /// None before the first call (and after [`Pacer::restart`]): the next call runs at once.
    pub fn next_refresh(&self) -> Option<Instant> {
        self.grid.map(|g| g + Duration::from_secs_f64(1.0 / self.refresh))
    }

    /// Of `refreshes` passed, the ones whose frames the core can afford to run (at least one).
    ///
    /// Near the display's rate every refresh shows a new picture, so the frames owed must fit in [`CATCH_UP_SHARE`] of
    /// the next refresh. Off it (a 60 fps game on a 90, 120 or 144 Hz phone) a refresh without a new picture is the
    /// normal pattern, and a core frame may be longer than a refresh: there the frames owed run when they fit in that
    /// share of the time they stand for, so a core that keeps up with the game's own speed keeps it. Judged against one
    /// refresh instead, every refresh a frame ran over counted as time the game lost (0.8.1: a SNES at 10 ms a frame ran
    /// at 36 frames a second on a 90 Hz phone, its sound starved and crackled; Galaxy A06, Discord 02.12.2026).
    ///
    /// None off the display's rate on a fast panel (80 Hz or more) when the core can't keep up in this window: the call
    /// runs one core frame and the rest is time the game loses ([`Pacer::due`]).
    fn affordable(&self, refreshes: u32) -> Option<u32> {
        if refreshes <= 1 || self.per_frame <= 0.0 {
            return Some(refreshes);
        }
        if self.locked() {
            let fit = (CATCH_UP_SHARE / self.refresh / self.per_frame).floor();
            return Some(refreshes.min(fit.max(1.0) as u32));
        }
        let owed = (refreshes as f64 * self.core / self.refresh + 1e-9).floor();
        let fit = (CATCH_UP_SHARE * refreshes as f64 / self.refresh / self.per_frame).floor();
        if fit >= owed {
            return Some(refreshes);
        }
        if self.refresh >= HIGH_REFRESH_HZ {
            return None;
        }
        // Below 80 Hz, as before: one refresh's worth (after a stall a slow core must not run a burst of frames that keeps
        // the loop from the next refreshes too). 60 Hz handhelds pace exactly as they did (`panels_below_80_hz_...`).
        let fit = (CATCH_UP_SHARE / self.refresh / (self.per_frame * self.core / self.refresh)).floor();
        Some(refreshes.min(fit.max(1.0) as u32))
    }

    /// A core that changes its rate, or a display that does.
    pub fn set_rates(&mut self, core_fps: f64, display_hz: f64) {
        let before = self.refreshes_per_frame();
        // A rate that is no number (a core's broken timing) keeps the one before: clamp keeps NaN, and NaN frames are none.
        if core_fps.is_finite() {
            self.core = core_fps.clamp(10.0, 240.0);
        }
        if display_hz.is_finite() {
            self.refresh = display_hz.clamp(10.0, 480.0);
        }
        // Into or out of a lock every second to fourth refresh (a core that changes its rate, a panel that switches
        // between 120 and 60 Hz): the frame that just ran is the new rhythm's start, and no time owed by the old one is
        // carried over. Changes on a 60 Hz panel never get here and keep what they had.
        let after = self.refreshes_per_frame();
        if before != after && (before.unwrap_or(1) > 1 || after.unwrap_or(1) > 1) {
            self.phase = 0;
            self.owed = 0.0;
        }
    }

    pub fn locked(&self) -> bool {
        locked(self.core, self.refresh)
    }

    /// Refreshes per core frame when locked ([`refreshes_per_frame`]); None when frames go by time.
    pub fn refreshes_per_frame(&self) -> Option<u32> {
        refreshes_per_frame(self.core, self.refresh)
    }

    /// The last [`Pacer::due`] ran nothing because the core is locked every second to fourth refresh and this was one in
    /// between: the picture stays as planned, nothing repeated ([`Stats::rest`]).
    pub fn resting(&self) -> bool {
        self.resting
    }

    /// After a pause, a menu or a reminder: the next call runs one frame and starts the grid again.
    pub fn restart(&mut self) {
        self.grid = None;
        self.owed = 0.0;
        self.missed = 0;
        self.phase = 0;
        self.resting = false;
        self.planned_idle = false;
    }

    /// The core frames due at this call. One per refresh that passed since the last counted one (normally one; two after
    /// a missed refresh; none for a call that comes before half a refresh passed, as when the buffer queue fills at the
    /// start). Off the display's rate: the core's frames that fit in the refreshes that passed.
    pub fn due(&mut self, now: Instant) -> u32 {
        let period = 1.0 / self.refresh;
        self.resting = false;
        self.planned_idle = false;
        let Some(grid) = self.grid else {
            self.grid = Some(now);
            self.owed = 0.0;
            self.missed = 0;
            self.phase = 0;
            return 1;
        };
        let since = now.saturating_duration_since(grid).as_secs_f64();
        let refreshes = (since / period + 0.5).floor();
        if refreshes < 1.0 {
            self.missed = 0;
            return 0;
        }
        // After a long stall (a second without calls) start again instead of running a burst.
        if refreshes > 60.0 {
            self.grid = Some(now);
            self.owed = 0.0;
            self.missed = 0;
            self.phase = 0;
            return 1;
        }
        let counted = grid + Duration::from_secs_f64(refreshes * period);
        // Follow the calls a little each time: the display's real rate is a little off the reported one. Not within an
        // eighth of a refresh: that is a call's own jitter (Android's ±1 ms, pocket-core waking after its wait), and a
        // loop that waits for `next_refresh` and followed its own wake-up would slow down by a tenth of it every refresh.
        let drift = now.saturating_duration_since(counted).as_secs_f64() - counted.saturating_duration_since(now).as_secs_f64();
        let band = period / 8.0;
        let follow = if drift.abs() > band { (drift - band.copysign(drift)) * 0.1 } else { 0.0 };
        self.grid = Some(if follow >= 0.0 { counted + Duration::from_secs_f64(follow) } else { counted - Duration::from_secs_f64(-follow) });
        if let Some(k) = self.refreshes_per_frame().filter(|&k| k > 1) {
            return self.due_every(k, refreshes as u32, now);
        }
        self.missed = refreshes as u32 - 1;
        // The refreshes it owes beyond this one run only when they fit; the others are time the game loses.
        let Some(affordable) = self.affordable(refreshes as u32) else {
            // Off the display's rate on a fast panel, a core that can't keep up in this window (a 60 fps game at 20 ms a
            // frame on a 90 Hz panel, its calls every second refresh): one core frame for this call, never a burst after a
            // stall. One refresh's worth, as on 60 Hz, was two thirds of a frame there and 0.42 of one for PAL on 120 Hz:
            // the game ran at 30 and 12 frames a second where every call could have run one.
            self.owed = 0.0;
            if self.grid.is_some_and(|g| g > now) {
                self.grid = Some(now);
            }
            return 1;
        };
        // Rounding a late call up can put the counted refresh in its future. If the core cannot
        // catch up, that future grid would then idle beyond one full period after this call.
        // Discarding the debt must not also invent a wait. Light cores retain their catch-up grid.
        if affordable < refreshes as u32 && self.grid.is_some_and(|g| g > now) {
            self.grid = Some(now);
        }
        let refreshes = affordable;
        if self.locked() {
            return refreshes.min(MAX_PER_REFRESH);
        }
        self.owed += refreshes as f64 * period;
        let frame = 1.0 / self.core;
        // A frame that is due exactly now is due (no rounding below it: that made a doubled picture next time).
        let mut n = (self.owed / frame + 1e-6).floor();
        self.owed -= n * frame;
        // On a fast panel, a core slower than the game itself (a frame takes longer than the game's frame time) may be asked
        // by the time carried over from earlier calls for more frames than this call's refreshes hold (PAL at 24 ms a frame
        // on 120 Hz: a call every fourth refresh, every third of them asked for two, 48 ms in 33): no more than fit in them,
        // the rest is time the game loses. A core that keeps up on average keeps its catch-up frames
        // (60 fps at 12 ms on 90 Hz needs one now and then). Below 80 Hz as before.
        if self.refresh >= HIGH_REFRESH_HZ && self.per_frame * self.core > 1.0 {
            let fit = (refreshes as f64 * period / self.per_frame + 1e-9).floor().max(1.0);
            if n > fit {
                n = fit;
                self.owed = 0.0;
            }
        }
        // Do not keep a debt beyond what one call can pay back.
        self.owed = self.owed.min(frame * MAX_PER_REFRESH as f64);
        let out = (n as u32).min(MAX_PER_REFRESH);
        self.planned_idle = out == 0 && self.missed == 0;
        out
    }

    /// [`Pacer::due`] for a core locked every `k`-th refresh (a 60 fps game on 120 Hz: k = 2), `refreshes` counted since
    /// the last call. A core frame on each `k`-th refresh of the grid, none in between ([`Pacer::resting`]). A late call
    /// that passed a frame's refresh runs it (the picture came late: [`Pacer::missed`]); one that only passed a refresh in
    /// between runs nothing extra and misses nothing. Frames owed beyond one run only when they fit, as at 1:1.
    fn due_every(&mut self, k: u32, refreshes: u32, now: Instant) -> u32 {
        let total = self.phase % k + refreshes;
        let frames = total / k;
        // The frame refreshes passed before the call's own: their pictures came late.
        self.missed = (total - 1) / k;
        self.phase = total % k;
        if frames == 0 {
            self.resting = true;
            self.planned_idle = true;
            return 0;
        }
        // The frames must fit in the share of the time until the next frame's refresh (k refreshes after one on time,
        // fewer after a late one): a compositor calling every third refresh still gets the game's 60 frames a second.
        let until_next = (k - self.phase) as f64 / self.refresh;
        let fit = if self.per_frame > 0.0 { ((CATCH_UP_SHARE * until_next / self.per_frame).floor() as u32).max(1) } else { frames };
        let run = frames.min(fit).min(MAX_PER_REFRESH);
        // As at 1:1: dropping a debt must not leave the grid in this call's future (a wait of more than a refresh).
        if run < frames && self.grid.is_some_and(|g| g > now) {
            self.grid = Some(now);
        }
        run
    }

    /// Real-time budget for one steady core frame: `k / refresh` when locked every `k`-th refresh,
    /// or `1 / core` in `by-time` mode.
    pub fn frame_budget(&self) -> Duration {
        let secs = match self.refreshes_per_frame() {
            Some(k) => k as f64 / self.refresh,
            None => 1.0 / self.core,
        };
        Duration::from_secs_f64(secs)
    }

    /// Whether the current plain-play frame kept steady pacing: one due frame, one frame run, no missed
    /// refreshes, not resting, and both core run time and turn elapsed time stayed within one frame budget.
    pub fn steady_frame(&self, due: u32, ran: u32, core_time: Duration, elapsed: Duration) -> bool {
        let budget = self.frame_budget();
        due == 1 && ran == 1 && self.missed == 0 && !self.resting && core_time < budget && elapsed < budget
    }

    /// Whether the current plain-play refresh kept steady pacing for audio drift control: either a single
    /// steady core frame ([`Self::steady_frame`]) or a planned idle tick (`due == 0`, `ran == 0`, no missed
    /// refreshes, within one frame budget), such as PAL 50 Hz on a 60 Hz panel or a resting refresh on a
    /// 120 Hz panel. Real drops, catch-up bursts, early wakeups, and slow turns return `false`.
    pub fn steady_pacing(&self, due: u32, ran: u32, core_time: Duration, elapsed: Duration) -> bool {
        let budget = self.frame_budget();
        let active = due == 1 && ran == 1 && !self.resting;
        let idle = due == 0 && ran == 0 && self.planned_idle;
        (active || idle) && self.missed == 0 && core_time < budget && elapsed < budget
    }
}

/// How far a measured per-refresh panel rate may deviate from the reported display rate (±3 %).
pub const PANEL_RATE_TOLERANCE: f64 = 0.03;
/// Per-frame interval acceptance window around the nominal refresh period (±15 %): admits normal VSync
/// and scheduler jitter without asymmetric clipping while rejecting missed refreshes (200 %) and early swaps.
const PANEL_GAP_ACCEPT: f64 = 0.15;
/// Minimum relative deviation required before shifting the effective panel rate (0.25 % deadband keeps
/// accurate panels and borderline measurements from chattering or resetting audio drift trim).
const PANEL_RATE_ENTER_DELTA: f64 = 0.0025;
/// Tighter threshold to snap back to the reported rate once off-rate (Schmitt hysteresis prevents oscillation).
const PANEL_RATE_EXIT_DELTA: f64 = 0.0012;
/// Unbroken clean single-refresh intervals per measurement span (~2.5 s at 60 Hz; interior jitter telescopes out).
const PANEL_RATE_WINDOW: u32 = 150;

/// Outlier-filtered real panel refresh-rate estimator for `per-refresh` playback.
///
/// Some handheld DSI panels report 60.00 Hz while swapping at a measurably different cadence (for example
/// 16.80 ms / 59.52 Hz). Measuring the exact elapsed span `(t_end - t_start) / n` across unbroken clean
/// single-refresh runs telescopes out interior VSync jitter; any outlier, pause, or non-clean tick discards
/// the active run and its immediately following rebound interval so paired delay/catch-up gaps cannot bias
/// the estimate upward.
#[derive(Debug, Clone)]
pub struct RefreshTracker {
    reported_hz: f64,
    effective_hz: f64,
    last: Option<Instant>,
    run_start: Option<Instant>,
    count: u32,
    /// True once at least one in-range interval passed after startup or a break, anchoring `run_start`.
    settled: bool,
}

impl RefreshTracker {
    pub fn new(reported_hz: f64) -> Self {
        let hz = if reported_hz.is_finite() { reported_hz.clamp(10.0, 480.0) } else { 60.0 };
        Self { reported_hz: hz, effective_hz: hz, last: None, run_start: None, count: 0, settled: false }
    }

    /// Resets the tracker for a new reported display rate (for example after an HDMI plug/unplug mode change).
    pub fn set_reported(&mut self, reported_hz: f64) {
        if !reported_hz.is_finite() {
            return;
        }
        let hz = reported_hz.clamp(10.0, 480.0);
        self.reported_hz = hz;
        self.effective_hz = hz;
        self.reset_run();
    }

    /// Breaks interval continuity across a pause, wake, or non-steady frame without forgetting the learned rate.
    pub fn break_gap(&mut self) {
        self.reset_run();
    }

    fn reset_run(&mut self) {
        self.last = None;
        self.run_start = None;
        self.count = 0;
        self.settled = false;
    }

    /// Reported display refresh rate in Hz.
    pub fn reported_hz(&self) -> f64 {
        self.reported_hz
    }

    /// Current effective refresh rate to use for audio sync in `per-refresh` mode.
    pub fn effective_hz(&self) -> f64 {
        self.effective_hz
    }

    /// Observes one display tick at `now`. When `clean` is false (pause, stall, missed refresh, fast-forward,
    /// rewind, or CPU-bound frame), discards the active run and returns `None`. Any out-of-range interval also
    /// discards the active run and skips the immediately following rebound interval. Returns `Some(hz)` only
    /// when an unbroken clean run shifts the effective rate beyond the hysteresis deadband.
    pub fn observe(&mut self, now: Instant, clean: bool) -> Option<f64> {
        if !clean {
            self.reset_run();
            return None;
        }
        let Some(prev) = self.last.replace(now) else {
            return None;
        };
        let gap_us = now.saturating_duration_since(prev).as_micros();
        let nominal_us = 1_000_000.0 / self.reported_hz;
        let lo = (nominal_us * (1.0 - PANEL_GAP_ACCEPT)) as u128;
        let hi = (nominal_us * (1.0 + PANEL_GAP_ACCEPT)) as u128;
        if !(lo..=hi).contains(&gap_us) {
            // Discard the broken run and clear `last` so the immediately following rebound interval is skipped.
            self.reset_run();
            return None;
        }
        if !self.settled {
            // Require one clean interval after startup or a break before anchoring the span start.
            self.settled = true;
            self.run_start = Some(now);
            self.count = 0;
            return None;
        }
        let Some(start) = self.run_start else {
            self.run_start = Some(now);
            self.count = 0;
            return None;
        };
        self.count += 1;
        if self.count < PANEL_RATE_WINDOW {
            return None;
        }
        let span_s = now.saturating_duration_since(start).as_secs_f64();
        let n = self.count as f64;
        self.run_start = Some(now);
        self.count = 0;
        if span_s <= 0.0 {
            return None;
        }
        let lo_hz = self.reported_hz * (1.0 - PANEL_RATE_TOLERANCE);
        let hi_hz = self.reported_hz * (1.0 + PANEL_RATE_TOLERANCE);
        let measured = (n / span_s).clamp(lo_hz, hi_hz);
        let at_reported = (self.effective_hz - self.reported_hz).abs() < f64::EPSILON;
        let delta_reported = (measured - self.reported_hz).abs();
        let candidate = if at_reported {
            if delta_reported < self.reported_hz * PANEL_RATE_ENTER_DELTA {
                self.reported_hz
            } else {
                measured
            }
        } else if delta_reported < self.reported_hz * PANEL_RATE_EXIT_DELTA {
            self.reported_hz
        } else {
            measured
        };
        let returning_to_reported = !at_reported && (candidate - self.reported_hz).abs() < f64::EPSILON;
        if returning_to_reported || (candidate - self.effective_hz).abs() >= self.reported_hz * PANEL_RATE_ENTER_DELTA {
            self.effective_hz = candidate;
            Some(candidate)
        } else {
            None
        }
    }
}

/// What the player measured since the last line: per call the core frames it ran, the core's time and the gap since the
/// previous call.
#[derive(Debug, Default, Clone)]
pub struct Stats {
    calls: u32,
    none: u32,
    doubled: u32,
    /// Refreshes the calls came late by ([`Pacer::missed`]): pictures the screen showed twice.
    missed: u32,
    core_us: Vec<u32>,
    gap_us: Vec<u32>,
    /// Per call: reading a hardware core's picture back to memory, and painting (Android: the first draw also waits for a free
    /// screen buffer, so a paint near a refresh is the queue's back-pressure, not work).
    readback_us: Vec<u32>,
    paint_us: Vec<u32>,
    /// Calls whose core frames ran on one of the slowest cluster's CPUs (see [`Placement`]).
    slow_cpu: u32,
    /// Calls between two core frames of a core locked every second to fourth refresh ([`Pacer::resting`]): planned,
    /// not repeated pictures.
    rests: u32,
    last: Option<Instant>,
}

impl Stats {
    /// One call: `frames` core frames ran, taking `core` together.
    pub fn call(&mut self, now: Instant, frames: u32, core: Duration) {
        if let Some(last) = self.last {
            self.gap_us.push(now.saturating_duration_since(last).as_micros().min(u32::MAX as u128) as u32);
        }
        self.last = Some(now);
        self.calls += 1;
        if frames == 0 {
            self.none += 1;
        } else {
            if frames >= 2 {
                self.doubled += 1;
            }
            self.core_us.push((core.as_micros() / frames as u128).min(u32::MAX as u128) as u32);
        }
    }

    /// One call's other phases: the read-back of a hardware core's pictures and the paint.
    pub fn phases(&mut self, readback: Duration, paint: Duration) {
        let us = |d: Duration| d.as_micros().min(u32::MAX as u128) as u32;
        self.readback_us.push(us(readback));
        self.paint_us.push(us(paint));
    }

    /// The call came `refreshes` late ([`Pacer::missed`]).
    pub fn missed(&mut self, refreshes: u32) {
        self.missed += refreshes;
    }

    /// The last [`Stats::call`] ran nothing by plan ([`Pacer::resting`]: a refresh between two core frames on a fast
    /// panel): a rest, not a repeated picture.
    pub fn rest(&mut self) {
        if self.none > 0 {
            self.none -= 1;
            self.rests += 1;
        }
    }

    /// The call's core frames ran on a CPU of the slowest cluster.
    pub fn on_slow_cpu(&mut self) {
        self.slow_cpu += 1;
    }

    /// The pause: the gap over it is no gap between pictures.
    pub fn pause(&mut self) {
        self.last = None;
    }

    /// Calls since the last [`Stats::line`].
    pub fn calls(&self) -> u32 {
        self.calls
    }

    /// Repeated (no core frame) and doubled (two or more) pictures since the last line.
    pub fn repeated_and_doubled(&self) -> (u32, u32) {
        (self.none, self.doubled)
    }

    /// Refreshes missed since the last line.
    pub fn missed_refreshes(&self) -> u32 {
        self.missed
    }

    /// The log line's numbers, and a fresh count after it. `per_frame` is [`Pacer::refreshes_per_frame`] (the line's
    /// `mode=`: `per-refresh`, `every-2-refreshes` with the `rests=` at the end, `by-time`), `cpu` the CPU the thread is
    /// on now and `mhz` its clock, `fast_cpus` the CPUs it is kept to ([`Placement::label`]).
    pub fn line(&mut self, per_frame: Option<u32>, core_fps: f64, display_hz: f64, cpu: i32, mhz: u32, fast_cpus: &str) -> String {
        let core = percentiles(&mut self.core_us);
        let gap = percentiles(&mut self.gap_us);
        let readback = percentiles(&mut self.readback_us);
        let paint = percentiles(&mut self.paint_us);
        let line = format!(
            "calls={} repeated={} doubled={} missed={} core_ms_p50={:.2} core_ms_p99={:.2} core_ms_max={:.2} gap_ms_p50={:.2} gap_ms_p99={:.2} gap_ms_max={:.2} readback_ms_p50={:.2} readback_ms_p99={:.2} paint_ms_p50={:.2} paint_ms_p99={:.2} mode={} core_fps={core_fps:.4} display_hz={display_hz:.2} cpu={cpu} mhz={mhz} slow_cpu_calls={} fast_cpus={fast_cpus}",
            self.calls,
            self.none,
            self.doubled,
            self.missed,
            core.0,
            core.1,
            core.2,
            gap.0,
            gap.1,
            gap.2,
            readback.0,
            readback.1,
            paint.0,
            paint.1,
            match per_frame {
                Some(1) => "per-refresh".to_string(),
                Some(k) => format!("every-{k}-refreshes"),
                None => "by-time".to_string(),
            },
            self.slow_cpu,
        );
        // A 60 Hz panel's line stays as it was; a fast panel's names the planned rests beside the repeats.
        let line = if per_frame.is_some_and(|k| k > 1) || self.rests > 0 { format!("{line} rests={}", self.rests) } else { line };
        let last = self.last;
        *self = Stats { last, ..Stats::default() };
        line
    }
}

/// p50, p99 and the largest, in ms.
fn percentiles(us: &mut [u32]) -> (f64, f64, f64) {
    if us.is_empty() {
        return (0.0, 0.0, 0.0);
    }
    us.sort_unstable();
    let at = |q: f64| us[((us.len() - 1) as f64 * q).round() as usize] as f64 / 1000.0;
    (at(0.5), at(0.99), *us.last().unwrap() as f64 / 1000.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A small deterministic jitter (no random crate): a call `jitter_us` early or late, in a pattern without a period
    /// near the drift's.
    fn jitter(i: u64, jitter_us: i64) -> i64 {
        let x = i.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        ((x >> 33) % (2 * jitter_us as u64 + 1)) as i64 - jitter_us
    }

    /// A minute of calls at `display_hz` with up to `jitter_us` of jitter each: (repeated, doubled, core frames run).
    fn minute(pacer: &mut dyn FnMut(Instant) -> u32, display_hz: f64, jitter_us: i64) -> (u32, u32, u64) {
        let start = Instant::now();
        let period_us = 1e6 / display_hz;
        let (mut none, mut two, mut frames) = (0, 0, 0u64);
        for i in 0..(display_hz * 60.0) as u64 {
            let at = (i as f64 * period_us) as i64 + 2_000 + jitter(i, jitter_us);
            let n = pacer(start + Duration::from_micros(at as u64));
            if n == 0 {
                none += 1;
            }
            if n >= 2 {
                two += 1;
            }
            frames += n as u64;
        }
        (none, two, frames)
    }

    /// The player's loop until 17.11.2026: run the core while the wall clock is past its deadline, at most four times.
    fn old_wall_clock(core_fps: f64) -> impl FnMut(Instant) -> u32 {
        let period = Duration::from_secs_f64(1.0 / core_fps);
        let mut next: Option<Instant> = None;
        move |now| {
            let next = next.get_or_insert(now);
            let mut ticks = 0;
            while now >= *next && ticks < 4 {
                ticks += 1;
                *next += period;
            }
            ticks
        }
    }

    /// Every console's NTSC/Japan rate our cores report (or near it): SNES and NES 60.10, Game Boy and GBA 59.73, Mega Drive
    /// 59.92, PlayStation 59.83 / 59.94 / 59.29 (interlaced), PC Engine 59.83, N64 and PSP 60.00 / 59.94, WonderSwan 75.47
    /// is off-rate (below), Neo Geo Pocket 60.25, Lynx 59.7 at its usual mode.
    const NEAR_60: &[f64] = &[60.0988, 59.7275, 59.9227, 59.826, 59.94, 59.29, 59.82, 60.0, 60.2534, 59.7];
    /// PAL games (SNES 50.007, Mega Drive 49.70, PlayStation 49.76, N64 50.0) and the cores far from 60 (WonderSwan 75.47,
    /// a 30 fps core).
    const OFF_60: &[f64] = &[50.007, 49.7015, 49.761, 50.0, 75.47, 30.0];

    /// The consoles near 60 Hz on the screens a handheld reports (60, 59.94, 60.10 Hz), with a millisecond of jitter in
    /// the calls: one core frame for every call, no repeated or doubled picture in a minute. The old loop repeated and
    /// doubled pictures in every case whose rates differ.
    #[test]
    fn near_the_display_rate_every_refresh_runs_one_core_frame() {
        let mut old_bad = 0;
        for &core_fps in NEAR_60 {
            for display_hz in [60.0, 59.94, 60.1] {
                let mut pacer = Pacer::new(core_fps, display_hz);
                let (none, two, frames) = minute(&mut |now| pacer.due(now), display_hz, 1_000);
                assert_eq!((none, two), (0, 0), "core {core_fps} on {display_hz} Hz: repeated {none}, doubled {two}");
                assert_eq!(frames, (display_hz * 60.0) as u64);
                let (none, two, _) = minute(&mut old_wall_clock(core_fps), display_hz, 1_000);
                if (core_fps - display_hz).abs() > 0.05 {
                    assert!(none + two > 10, "the old loop was smooth for core {core_fps} on {display_hz} Hz?");
                    old_bad += 1;
                }
            }
        }
        assert!(old_bad >= 10);
    }

    /// The SNES on the Mini V2's 60 Hz: the old loop's minute had dozens of repeated and doubled pictures.
    #[test]
    fn the_old_wall_clock_loop_judders_a_snes_on_a_60_hz_screen() {
        let (none, two, _) = minute(&mut old_wall_clock(60.0988), 60.0, 1_000);
        assert!(none >= 20 && two >= 20, "repeated {none}, doubled {two}");
        let mut pacer = Pacer::new(60.0988, 60.0);
        assert_eq!(minute(&mut |now| pacer.due(now), 60.0, 1_000).0, 0);
    }

    /// A missed refresh (a call two refreshes after the last) runs two core frames, so the game keeps its speed; a call
    /// right after another (the buffer queue filling) runs none.
    #[test]
    fn a_missed_refresh_runs_two_frames_and_an_early_call_none() {
        let start = Instant::now();
        let mut pacer = Pacer::new(60.0988, 60.0);
        let ms = |m: f64| start + Duration::from_secs_f64(m / 1000.0);
        assert_eq!(pacer.due(ms(0.0)), 1);
        assert_eq!(pacer.due(ms(1.0)), 0);
        assert_eq!(pacer.due(ms(16.7)), 1);
        assert_eq!(pacer.due(ms(50.0)), 2);
        assert_eq!(pacer.due(ms(66.7)), 1);
        // A long stall starts again with one frame, no burst.
        assert_eq!(pacer.due(ms(3000.0)), 1);
        assert_eq!(pacer.due(ms(3016.7)), 1);
    }

    /// PAL and other off-rate games on 60 Hz screens go by time, and their minute holds the core's own frames.
    #[test]
    fn off_the_display_rate_frames_go_by_time() {
        for &core_fps in OFF_60 {
            for display_hz in [60.0, 59.94, 60.1] {
                let mut pacer = Pacer::new(core_fps, display_hz);
                assert!(!pacer.locked());
                let (_, _, frames) = minute(&mut |now| pacer.due(now), display_hz, 1_000);
                let want = core_fps * 60.0;
                assert!((frames as f64 - want).abs() <= 2.0, "core {core_fps} on {display_hz}: {frames} frames, want {want}");
            }
        }
        assert!(locked(60.0988, 60.0) && locked(59.7275, 60.0) && !locked(50.007, 60.0) && !locked(75.47, 60.0));
        assert!((audio_skew(60.0988, 60.0) - 60.0 / 60.0988).abs() < 1e-12 && audio_skew(50.0, 60.0) == 1.0);
    }

    /// A PAL game on a 60 Hz screen keeps an even 5:6 pattern with the calls' jitter: five pictures, one repeated, never
    /// two core frames in one refresh and never two repeats closer than five refreshes (Linux: a repeated picture every
    /// sixth refresh).
    #[test]
    fn a_pal_game_on_a_60_hz_screen_repeats_every_sixth_picture_evenly() {
        for core_fps in [50.0, 50.007, 49.7015, 49.761] {
            let mut pacer = Pacer::new(core_fps, 60.0);
            let start = Instant::now();
            let mut last_repeat: Option<u64> = None;
            for i in 0..3600u64 {
                let at = (i as f64 * 1e6 / 60.0) as i64 + 2_000 + jitter(i, 1_500);
                let n = pacer.due(start + Duration::from_micros(at as u64));
                assert!(n <= 1, "core {core_fps}: {n} frames at refresh {i}");
                if n == 0 && i > 0 {
                    if let Some(before) = last_repeat {
                        let gap = i - before;
                        assert!((5..=7).contains(&gap), "core {core_fps}: repeats {gap} refreshes apart at {i}");
                        if core_fps == 50.0 {
                            assert_eq!(gap, 6, "exact 50 Hz: every sixth at {i}");
                        }
                    }
                    last_repeat = Some(i);
                }
            }
        }
    }

    /// The Retroid Pocket Mini V2 (SM8250: four A55 at capacity 351, three A77 at 871, one A77 prime at 1024): the core's
    /// thread keeps to CPUs 4-7, so a light SNES frame is never placed on a little core, where it took 19-22 ms (Original
    /// Mode 7, 17.11.2026: 1-4 repeated pictures every ten seconds; kept to 4-7: none, core p99 8 ms).
    #[test]
    fn the_core_s_thread_keeps_off_the_little_cores_of_a_big_little_chip() {
        let sm8250: Vec<(usize, u32)> = (0..8).map(|c| (c, [351, 351, 351, 351, 871, 871, 871, 1024][c])).collect();
        assert_eq!(fast_cpus(&sm8250), Some(vec![4, 5, 6, 7]));
        let p = Placement::new(&sm8250);
        assert_eq!(p.label(), "4-7");
        assert!((0..4).all(|c| p.is_slow(c)) && (4..8).all(|c| !p.is_slow(c)) && !p.is_slow(-1));
        // SM8550 (Odin 2 Mini class): three A510, then A715/A710 and the X3.
        let sm8550: Vec<(usize, u32)> = (0..8).map(|c| (c, [411, 411, 411, 869, 869, 869, 869, 1024][c])).collect();
        assert_eq!(fast_cpus(&sm8550), Some(vec![3, 4, 5, 6, 7]));
        // Two clusters (4 + 4), by their clocks when there is no cpu_capacity.
        let by_clock: Vec<(usize, u32)> = (0..8).map(|c| (c, if c < 4 { 1_800_000 } else { 2_400_000 })).collect();
        assert_eq!(fast_cpus(&by_clock), Some(vec![4, 5, 6, 7]));
    }

    /// A chip whose CPUs are all alike (RK3566: four A55), one that rounds a cluster's capacity per CPU, or none read:
    /// nothing is pinned and the line says "all".
    #[test]
    fn chips_with_one_kind_of_core_are_left_alone() {
        for caps in [vec![(0, 1024), (1, 1024), (2, 1024), (3, 1024)], vec![(0, 1018), (1, 1024), (2, 1020), (3, 1024)], vec![], vec![(0, 0), (1, 1024)]] {
            assert_eq!(fast_cpus(&caps), None, "{caps:?}");
            let p = Placement::new(&caps);
            assert_eq!(p.label(), "all");
            assert!(!p.due(Instant::now()) && !p.is_slow(0) && p.fast().is_none());
        }
    }

    /// The capacities from sysfs: `cpu_capacity`, else each CPU's highest clock; an empty tree (a container) gives none.
    #[test]
    fn capacities_are_read_from_sysfs_with_the_clock_as_fallback() {
        let root = tempfile::Builder::new().prefix("pocketui-cpus-").tempdir().unwrap();
        let cpu = |n: usize| root.path().join(format!("sys/devices/system/cpu/cpu{n}"));
        assert!(cpu_capacities(root.path()).is_empty());
        for (n, cap, khz) in [(0, 351, 1_804_800), (1, 351, 1_804_800), (2, 871, 2_419_200), (3, 1024, 2_841_600)] {
            std::fs::create_dir_all(cpu(n).join("cpufreq")).unwrap();
            std::fs::write(cpu(n).join("cpu_capacity"), format!("{cap}\n")).unwrap();
            std::fs::write(cpu(n).join("cpufreq/cpuinfo_max_freq"), format!("{khz}\n")).unwrap();
            std::fs::write(cpu(n).join("cpufreq/scaling_cur_freq"), "1286400\n").unwrap();
        }
        assert_eq!(cpu_capacities(root.path()), vec![(0, 351), (1, 351), (2, 871), (3, 1024)]);
        assert_eq!(cpu_mhz(root.path(), 2), 1286);
        assert_eq!(cpu_mhz(root.path(), 7), 0);
        assert_eq!(cpu_mhz(root.path(), -1), 0);
        for n in 0..4 {
            std::fs::remove_file(cpu(n).join("cpu_capacity")).unwrap();
        }
        assert_eq!(cpu_capacities(root.path()), vec![(0, 1_804_800), (1, 1_804_800), (2, 2_419_200), (3, 2_841_600)]);
        assert_eq!(Placement::new(&cpu_capacities(root.path())).label(), "2-3");
    }

    /// A phone whose sandbox hides the sysfs files still keeps the player off its little cores: the kinds come from
    /// `/proc/cpuinfo` (Helio G85 / Unisoc T618: six A55 and two A75; Galaxy A06 report, 02.12.2026). A Snapdragon's Kryo
    /// Silver cores count as little; a chip of one kind is left alone.
    #[test]
    fn a_phone_that_hides_sysfs_keeps_off_the_little_cores_by_proc_cpuinfo() {
        let root = tempfile::Builder::new().prefix("pocketui-cpuinfo-").tempdir().unwrap();
        let block = |n: usize, imp: &str, part: &str| format!("processor\t: {n}\nBogoMIPS\t: 26.00\nCPU implementer\t: {imp}\nCPU architecture: 8\nCPU part\t: {part}\nCPU revision\t: 0\n\n");
        let g85: String = (0..8).map(|n| block(n, "0x41", if n < 6 { "0xd05" } else { "0xd0a" })).collect();
        std::fs::create_dir_all(root.path().join("proc")).unwrap();
        std::fs::create_dir_all(root.path().join("sys/devices/system/cpu/cpu0")).unwrap();
        std::fs::write(root.path().join("proc/cpuinfo"), &g85).unwrap();
        assert_eq!(Placement::new(&cpu_capacities(root.path())).label(), "6-7");
        let kryo: String = (0..8).map(|n| block(n, "0x51", if n < 4 { "0x805" } else { "0x804" })).collect();
        assert_eq!(Placement::new(&cpuinfo_kinds(&kryo)).label(), "4-7");
        let rk3566: String = (0..4).map(|n| block(n, "0x41", "0xd05")).collect();
        assert_eq!(Placement::new(&cpuinfo_kinds(&rk3566)).label(), "all");
        assert_eq!(Placement::new(&cpuinfo_kinds("")).label(), "all");
        // One CPU's file readable, the others' hidden: /proc/cpuinfo still decides.
        std::fs::create_dir_all(root.path().join("sys/devices/system/cpu/cpu0/cpufreq")).unwrap();
        std::fs::write(root.path().join("sys/devices/system/cpu/cpu0/cpu_capacity"), "1024\n").unwrap();
        assert_eq!(Placement::new(&cpu_capacities(root.path())).label(), "6-7");
        // Sysfs that covers every CPU still decides.
        for n in 0..8 {
            std::fs::create_dir_all(root.path().join(format!("sys/devices/system/cpu/cpu{n}"))).unwrap();
            std::fs::write(root.path().join(format!("sys/devices/system/cpu/cpu{n}/cpu_capacity")), if n < 4 { "300\n" } else { "1024\n" }).unwrap();
        }
        assert_eq!(Placement::new(&cpu_capacities(root.path())).label(), "4-7");
    }

    /// The request is made on the first frame of a game, again every ten seconds (Android resets a thread's CPUs when the
    /// app changes CPU sets) and at once after a pause.
    #[test]
    fn the_placement_is_asked_for_at_the_start_every_ten_seconds_and_after_a_pause() {
        let mut p = Placement::new(&[(0, 351), (1, 871)]);
        let start = Instant::now();
        assert!(p.due(start));
        p.keep(start);
        assert!(!p.due(start + Duration::from_secs(9)));
        assert!(p.due(start + PLACEMENT_EVERY));
        p.again();
        assert!(p.due(start + Duration::from_secs(1)));
        assert_eq!(cpu_list(&[4, 5, 6, 7]), "4-7");
        assert_eq!(cpu_list(&[0, 2, 4, 5]), "0,2,4-5");
        assert_eq!(cpu_list(&[]), "");
    }

    /// The real request on this machine: a thread kept to CPU 0 runs on CPU 0 (where the CPU set allows it; a refused
    /// request shows as "0!" in the line instead).
    #[cfg(any(target_os = "linux", target_os = "android"))]
    #[test]
    fn a_kept_thread_runs_on_its_cpus() {
        std::thread::spawn(|| {
            let mut p = Placement::new(&[(0, 1024), (1, 351)]);
            p.keep(Instant::now());
            if p.label() == "0" {
                std::thread::yield_now();
                assert_eq!(current_cpu(), 0);
            } else {
                assert_eq!(p.label(), "0!");
            }
        })
        .join()
        .unwrap();
    }

    #[test]
    fn stats_count_repeated_and_doubled_pictures_and_the_core_time() {
        let start = Instant::now();
        let mut stats = Stats::default();
        let at = |ms: u64| start + Duration::from_millis(ms);
        stats.call(at(0), 1, Duration::from_millis(5));
        stats.call(at(17), 0, Duration::ZERO);
        stats.call(at(33), 2, Duration::from_millis(12));
        stats.on_slow_cpu();
        assert_eq!(stats.repeated_and_doubled(), (1, 1));
        let line = stats.line(Some(1), 60.0988, 60.0, 4, 1286, "4-7");
        assert!(line.starts_with("calls=3 repeated=1 doubled=1 missed=0 core_ms_p50=6.00"), "{line}");
        assert!(line.contains("gap_ms_max=17.00") && line.contains("mode=per-refresh") && line.contains("cpu=4"), "{line}");
        // Where the core ran: the CPU's clock, the calls on a little core, the CPUs it is kept to.
        assert!(line.ends_with("cpu=4 mhz=1286 slow_cpu_calls=1 fast_cpus=4-7"), "{line}");
        assert!(stats.line(Some(1), 60.0988, 60.0, 4, 1286, "4-7").contains("slow_cpu_calls=0"), "a fresh count after each line");
        assert_eq!(stats.calls(), 0);
    }

    #[test]
    fn stats_split_a_hardware_core_s_call_into_read_back_and_paint() {
        // The N64 judder (17.11.2026) hid in the call's other phases: the line names them, so a device run shows where a
        // refresh's time goes without a profiler.
        let mut stats = Stats::default();
        let now = Instant::now();
        for (readback, paint) in [(2, 6), (3, 7), (40, 9)] {
            stats.call(now, 1, Duration::from_millis(1));
            stats.phases(Duration::from_millis(readback), Duration::from_millis(paint));
        }
        let line = stats.line(Some(1), 60.0, 60.0, 5, 0, "all");
        assert!(line.contains("readback_ms_p50=3.00 readback_ms_p99=40.00 paint_ms_p50=7.00 paint_ms_p99=9.00"), "{line}");
        let empty = stats.line(Some(1), 60.0, 60.0, 5, 0, "all");
        assert!(empty.contains("readback_ms_p50=0.00") && empty.contains("paint_ms_p99=0.00"), "a fresh count after each line: {empty}");
    }


    /// pocket-core's loop on Linux, on a simulated clock: each turn asks the pacer, runs its frames (`core_ms` each,
    /// plus `hiccup_ms` on the turns `hiccup` picks), draws for 1 ms, swaps, then waits for `Pacer::next_refresh` as
    /// `limit` does, and wakes up to 0.4 ms late. `vsync`: the swap blocks until the panel's next refresh (sway with
    /// a GPU); false: nothing blocks and the panel shows the newest picture at its refresh (the Brick's software copy,
    /// or the screen off).
    struct Loop {
        core_fps: f64,
        /// The panel's real rate and the one it reports (the pacer's).
        panel_hz: f64,
        reported_hz: f64,
        core_ms: f64,
        vsync: bool,
        hiccup: fn(u64) -> bool,
        hiccup_ms: f64,
    }

    /// What a minute of that loop showed: refreshes that repeated the picture, pictures that jumped two or more game
    /// frames, the game frames run, and the pacer's own line (`Stats`) over the same minute.
    #[derive(Debug, Default)]
    struct Shown {
        repeated: u32,
        jumped: u32,
        frames: u64,
        repeat_gaps: Vec<u64>,
        stats_repeated: u32,
        stats_doubled: u32,
        stats_missed: u32,
    }

    impl Loop {
        fn at(core_fps: f64, panel_hz: f64) -> Self {
            Loop { core_fps, panel_hz, reported_hz: panel_hz, core_ms: 3.0, vsync: true, hiccup: |_| false, hiccup_ms: 0.0 }
        }

        fn minute(&self) -> Shown {
            let start = Instant::now();
            let at = |t: f64| start + Duration::from_secs_f64(t);
            let refresh = 1.0 / self.panel_hz;
            // The panel's refreshes start a little after the loop.
            let vsync_after = |t: f64| ((t - 0.0003) / refresh).floor() * refresh + refresh + 0.0003;
            let mut pacer = Pacer::new(self.core_fps, self.reported_hz);
            let mut stats = Stats::default();
            let mut out = Shown::default();
            // Per panel refresh: the game frames shown new on it (vsync: the swap's refresh; else the newest ready).
            let mut on_refresh: std::collections::BTreeMap<u64, u32> = Default::default();
            let mut t = 0.0f64;
            let mut turn = 0u64;
            while t < 61.0 {
                let wake = (jitter(turn, 200) + 200) as f64 / 1e6;
                let call = t + wake;
                let n = pacer.due(at(call));
                let core = n as f64 * self.core_ms / 1000.0 + if (self.hiccup)(turn) { self.hiccup_ms / 1000.0 } else { 0.0 };
                if n > 0 {
                    pacer.took(Duration::from_secs_f64(core / n as f64));
                }
                stats.call(at(call), n, Duration::from_secs_f64(core));
                stats.missed(pacer.missed());
                out.frames += n as u64;
                let ready = call + core + 0.001;
                let shown_at = if self.vsync { vsync_after(ready) } else { vsync_after(ready) };
                if n > 0 {
                    *on_refresh.entry((shown_at / refresh).round() as u64).or_default() += n;
                }
                t = if self.vsync { shown_at } else { ready };
                if let Some(next) = pacer.next_refresh() {
                    t = t.max(next.saturating_duration_since(start).as_secs_f64());
                }
                turn += 1;
            }
            // Judge the minute after the first second (the start), from the panel's view.
            let first = (1.0 / refresh) as u64;
            let last = (60.0 / refresh) as u64;
            let mut last_repeat = None;
            for r in first..last {
                match on_refresh.get(&r).copied().unwrap_or(0) {
                    0 => {
                        out.repeated += 1;
                        if let Some(before) = last_repeat {
                            out.repeat_gaps.push(r - before);
                        }
                        last_repeat = Some(r);
                    }
                    1 => {}
                    _ => out.jumped += 1,
                }
            }
            out.stats_repeated = stats.none;
            out.stats_doubled = stats.doubled;
            out.stats_missed = stats.missed;
            out
        }
    }

    /// The rates that match the panel: a 60 Hz core, a Game Boy (59.73) and a SNES (60.10) on 60 Hz, each picture
    /// exactly once in a minute, with the swap blocking (sway) and without (the Brick's copy, the screen off) and on a
    /// panel a little slower than it says (59.94 for 60). The pacer's line agrees: nothing repeated, doubled or missed.
    #[test]
    fn pocket_core_s_loop_shows_every_picture_once_at_matching_rates() {
        for core_fps in [60.0, 59.7275, 60.0988] {
            for (panel, reported, vsync) in [(60.0, 60.0, true), (60.0, 60.0, false), (59.94, 60.0, true), (120.0, 120.0, true)] {
                let core = if panel > 100.0 { core_fps * 2.0 } else { core_fps };
                let run = Loop { vsync, reported_hz: reported, ..Loop::at(core, panel) }.minute();
                let case = format!("core {core} on a {panel} Hz panel (says {reported}, vsync {vsync})");
                assert_eq!((run.repeated, run.jumped), (0, 0), "{case}: {run:?}");
                assert_eq!((run.stats_repeated, run.stats_doubled, run.stats_missed), (0, 0, 0), "{case}: {run:?}");
                let want = panel * 61.0;
                assert!((run.frames as f64 - want).abs() <= 2.0, "{case}: {} frames, want {want}", run.frames);
            }
        }
    }

    /// A PAL game (50 Hz) on a 60 Hz panel repeats every sixth picture, evenly, and never jumps; a 60 Hz game on a
    /// 120 Hz panel shows every picture for exactly two refreshes. The game keeps its own speed in both.
    #[test]
    fn pocket_core_s_loop_keeps_even_patterns_off_the_display_rate() {
        for vsync in [true, false] {
            let pal = Loop { vsync, ..Loop::at(50.0, 60.0) }.minute();
            assert_eq!(pal.jumped, 0, "PAL on 60 Hz, vsync {vsync}: {pal:?}");
            assert!(pal.repeat_gaps.iter().all(|&g| g == 6), "PAL on 60 Hz, vsync {vsync}: repeats {:?}", pal.repeat_gaps);
            assert!((pal.repeated as i64 - 590).abs() <= 1, "PAL: {} repeats in 59 s", pal.repeated);
            assert!((pal.frames as f64 - 50.0 * 61.0).abs() <= 2.0, "PAL frames {}", pal.frames);
            let doubled = Loop { vsync, ..Loop::at(60.0, 120.0) }.minute();
            assert_eq!(doubled.jumped, 0, "60 on 120 Hz, vsync {vsync}: {doubled:?}");
            assert!(doubled.repeat_gaps.iter().all(|&g| g == 2), "60 on 120 Hz, vsync {vsync}: repeats {:?}", doubled.repeat_gaps);
            assert!((doubled.frames as f64 - 60.0 * 61.0).abs() <= 2.0, "60 on 120 Hz frames {}", doubled.frames);
        }
    }

    /// A light core that stalls now and then (a 25 ms battery save every ten seconds): the refresh it missed is counted,
    /// and the next refresh runs the frame it owes, so the game keeps its speed (pocket-core lost it until 18.11.2026).
    #[test]
    fn a_light_core_catches_up_after_a_stall_and_the_line_counts_it() {
        let run = Loop { hiccup: |turn| turn % 600 == 300, hiccup_ms: 25.0, ..Loop::at(60.0988, 60.0) }.minute();
        assert_eq!(run.stats_missed, 6, "{run:?}");
        assert_eq!(run.stats_doubled, 6, "{run:?}");
        assert!((run.frames as f64 - 60.0 * 61.0).abs() <= 2.0, "game speed kept: {} frames", run.frames);
    }

    /// A 60 fps game on a 90, 120 or 144 Hz phone runs by time, and a frame (core and picture) may take longer than one
    /// refresh while the core still keeps up with the game's speed. 0.8.1 judged catching up against one refresh: every
    /// refresh a frame ran over was time the game lost, so a SNES at 10 ms a frame ran at 36 frames a second on 90 Hz
    /// (Galaxy A06, Discord 02.12.2026: crackling sound and slowdowns), 8 ms at 40 on 120 Hz, 6 ms at 42 on 144 Hz. Now
    /// the game keeps its speed; a core too slow for the game's speed still never runs two frames in one turn.
    #[test]
    fn off_the_display_rate_a_core_that_keeps_up_keeps_the_game_s_speed() {
        for (core_fps, panel, core_ms) in
            [(60.0988, 90.0, 10.0), (60.0988, 90.0, 12.0), (59.7275, 90.0, 11.0), (60.0988, 120.0, 8.0), (60.0988, 144.0, 6.0), (50.007, 60.0, 14.0)]
        {
            let run = Loop { core_ms, ..Loop::at(core_fps, panel) }.minute();
            let want = core_fps * 61.0;
            assert!(run.frames as f64 >= want * 0.99, "{core_fps} fps at {core_ms} ms a frame on {panel} Hz: {} frames, want {want:.0}", run.frames);
        }
        for panel in [90.0, 120.0] {
            let run = Loop { core_ms: 20.0, ..Loop::at(60.0988, panel) }.minute();
            assert_eq!(run.stats_doubled, 0, "a core slower than the game never catches up on {panel} Hz: {run:?}");
        }
        // A PAL game too slow for its own speed on 120 Hz (24 ms a frame: a call every fourth refresh, 30 a second) runs a
        // frame on every call; one refresh's worth was 0.42 of a frame there, 12 frames a second.
        // Likewise a 60 fps game at 20 ms on 90 Hz: a call every second refresh, 45 frames a second, not 30.
        for (core_fps, panel, core_ms, calls_per_s) in [(50.007, 120.0, 24.0, 30.0), (60.0988, 90.0, 20.0, 45.0)] {
            let run = Loop { core_ms, ..Loop::at(core_fps, panel) }.minute();
            assert!(run.frames as f64 >= calls_per_s * 61.0 * 0.95, "{core_fps} fps at {core_ms} ms on {panel} Hz: {} frames", run.frames);
            assert_eq!(run.stats_doubled, 0, "{run:?}");
        }
        // A core whose timing says NaN keeps the rate before: the game goes on (clamp keeps NaN, which ran no frames).
        let mut p = Pacer::new(60.0, 60.0);
        p.set_rates(f64::NAN, 60.0);
        p.set_rates(60.0, f64::NAN);
        let start = Instant::now();
        assert_eq!(p.due(start), 1);
        assert_eq!(p.due(start + Duration::from_secs_f64(1.0 / 60.0)), 1, "a broken rate keeps the game going");
        // A PAL core too slow for its game (24 ms a frame) after a stall of eight refreshes: no burst.
        let mut pacer = Pacer::new(50.007, 60.0);
        let start = Instant::now();
        pacer.took(Duration::from_millis(24));
        assert_eq!(pacer.due(start), 1);
        assert!(pacer.due(start + Duration::from_millis(133)) <= 1, "a slow core runs no burst after a stall");
    }

    #[test]
    fn a_heavy_late_call_drops_debt_without_waiting_on_a_future_grid() {
        let start = Instant::now();
        let mut p = Pacer::new(60.0, 60.0);
        p.took(Duration::from_millis(15));
        assert_eq!(p.due(start), 1);
        let late = start + Duration::from_millis(25);
        assert_eq!(p.due(late), 1, "never demand an unaffordable double frame");
        assert_eq!(p.missed(), 1);
        let next = p.next_refresh().unwrap();
        assert!(next <= late + Duration::from_secs_f64(1.0 / 60.0));
        assert!(next > late + Duration::from_millis(16), "one full period still paces the next call");
        let mut light = Pacer::new(60.0, 60.0);
        light.took(Duration::from_millis(3));
        light.due(start);
        assert_eq!(light.due(late), 2, "light cores still catch up");
    }

    /// A core too heavy for the refresh (20 ms a frame on 60 Hz) never runs two frames in one: that would miss the next
    /// refresh as well and snowball into a slide show. It runs one per swap as pocket-core always did, the misses are
    /// counted, and the game is as fast as before (30 frames a second).
    #[test]
    fn a_heavy_core_never_snowballs_into_catching_up() {
        let run = Loop { core_ms: 20.0, ..Loop::at(60.0, 60.0) }.minute();
        assert_eq!(run.stats_doubled, 0, "{run:?}");
        assert!(run.stats_missed > 1700, "every other refresh missed and counted: {run:?}");
        assert!(run.frames as f64 >= 30.0 * 60.0, "{} frames", run.frames);
        // 9 ms: two frames don't fit in three quarters of a refresh, one does.
        let mut pacer = Pacer::new(60.0, 60.0);
        let start = Instant::now();
        let ms = |m: f64| start + Duration::from_secs_f64(m / 1000.0);
        pacer.took(Duration::from_millis(9));
        assert_eq!(pacer.due(ms(0.0)), 1);
        assert_eq!(pacer.due(ms(33.3)), 1);
        assert_eq!(pacer.missed(), 1);
        // 5 ms: two fit.
        pacer.took(Duration::from_millis(5));
        for _ in 0..20 {
            pacer.took(Duration::from_millis(5));
        }
        assert_eq!(pacer.due(ms(66.7)), 2);
        assert_eq!(pacer.due(ms(83.3)), 1);
        assert_eq!(pacer.missed(), 0);
    }

    /// A 3D core that runs in half a millisecond and draws for 28 (Mario Kart 64 through pocket-core on the RG35XX Plus,
    /// 18.11.2026): fed the whole turn, as pocket-core does, the pacer never runs two frames in one refresh; fed the core's
    /// run alone it did, and showed fewer pictures (30.6 a second against 32.4).
    #[test]
    fn a_core_whose_picture_is_the_heavy_part_never_catches_up() {
        let start = Instant::now();
        let at = |t: f64| start + Duration::from_secs_f64(t);
        for whole_turn in [true, false] {
            let mut pacer = Pacer::new(60.0, 60.0);
            let (mut t, mut doubled, mut pictures) = (0.0f64, 0, 0);
            while t < 10.0 {
                let n = pacer.due(at(t));
                let turn = n as f64 * 0.0005 + 0.028;
                if n > 0 {
                    pacer.took(Duration::from_secs_f64(if whole_turn { turn / n as f64 } else { 0.0005 }));
                    pictures += 1;
                }
                if n >= 2 {
                    doubled += 1;
                }
                // The swap waits for the panel's next refresh after the picture.
                t = ((t + turn) * 60.0).ceil() / 60.0;
            }
            if whole_turn {
                assert_eq!(doubled, 0, "fed the whole turn");
                assert!(pictures >= 290, "{pictures} pictures in 10 s");
            } else {
                assert!(doubled > 100, "the core's run alone hides the cost: {doubled}");
            }
        }
    }

    #[test]
    fn android_counts_missed_refreshes_without_doubling_expensive_turns() {
        let start = Instant::now();
        for (cost_ms, expected) in [(30, [1, 1, 1, 1]), (3, [1, 2, 2, 2])] {
            let mut pacer = Pacer::new(60.0, 60.0);
            let mut frames = Vec::new();
            let mut misses = Vec::new();
            for delay in [0, 34, 68, 102] {
                let ticks = pacer.due(start + Duration::from_millis(delay));
                frames.push(ticks);
                misses.push(pacer.missed());
                pacer.took(Duration::from_millis(cost_ms) / ticks);
            }
            assert_eq!(frames, expected);
            assert_eq!(misses, [0, 1, 1, 1]);
        }
    }

    /// Back from a pause the first picture may be swapped at once; the next frame still waits a whole refresh, so no
    /// resume adds a frame of sound (pocket-core's `FrameClock` until 18.11.2026: the queue overflowed after a few).
    #[test]
    fn after_a_pause_the_next_frame_waits_a_whole_refresh() {
        let mut pacer = Pacer::new(60.0, 60.0);
        let period = Duration::from_secs_f64(1.0 / 60.0);
        let mut now = Instant::now();
        let mut buffered = 800usize;
        for _ in 0..5 {
            pacer.restart();
            assert_eq!(pacer.next_refresh(), None, "a restarted grid doesn't make the first frame wait");
            assert_eq!(pacer.due(now), 1);
            buffered += 800;
            let next = pacer.next_refresh().unwrap();
            assert_eq!(next, now + period);
            let played = (next.saturating_duration_since(now).as_secs_f64() * 48_000.0).round() as usize;
            buffered = buffered.saturating_sub(played);
            assert_eq!(buffered, 800, "a resume added a burst");
            now = next + Duration::from_secs(1);
        }
    }

    /// The pacer as it was until 01.12.2026 (one per refresh within 5 %, else by time), word for word: the reference the
    /// 60 Hz panels are held to.
    struct Before {
        core: f64,
        refresh: f64,
        grid: Option<Instant>,
        owed: f64,
        per_frame: f64,
        missed: u32,
    }

    impl Before {
        fn new(core_fps: f64, display_hz: f64) -> Self {
            let mut p = Before { core: 60.0, refresh: 60.0, grid: None, owed: 0.0, per_frame: 0.0, missed: 0 };
            p.set_rates(core_fps, display_hz);
            p
        }
        fn took(&mut self, per_frame: Duration) {
            let t = per_frame.as_secs_f64();
            self.per_frame = if self.per_frame == 0.0 { t } else { self.per_frame * 0.8 + t.min(self.per_frame * 2.0) * 0.2 };
        }
        fn missed(&self) -> u32 {
            self.missed
        }
        fn next_refresh(&self) -> Option<Instant> {
            self.grid.map(|g| g + Duration::from_secs_f64(1.0 / self.refresh))
        }
        /// As main's before the 120 Hz work (with the Galaxy A06 rule of 02.12.2026: a window the core keeps up with runs
        /// in full, one it can't gets one refresh's worth).
        fn affordable(&self, refreshes: u32) -> u32 {
            if refreshes <= 1 || self.per_frame <= 0.0 {
                return refreshes;
            }
            if self.locked() {
                let fit = (CATCH_UP_SHARE / self.refresh / self.per_frame).floor();
                return refreshes.min(fit.max(1.0) as u32);
            }
            let owed = (refreshes as f64 * self.core / self.refresh + 1e-9).floor();
            let fit = (CATCH_UP_SHARE * refreshes as f64 / self.refresh / self.per_frame).floor();
            if fit >= owed {
                return refreshes;
            }
            let fit = (CATCH_UP_SHARE / self.refresh / (self.per_frame * self.core / self.refresh)).floor();
            refreshes.min(fit.max(1.0) as u32)
        }
        fn set_rates(&mut self, core_fps: f64, display_hz: f64) {
            self.core = core_fps.clamp(10.0, 240.0);
            self.refresh = display_hz.clamp(10.0, 480.0);
        }

        fn locked(&self) -> bool {
            LOCK_BAND.contains(&(self.refresh / self.core))
        }
        fn restart(&mut self) {
            self.grid = None;
            self.owed = 0.0;
            self.missed = 0;
        }
        fn due(&mut self, now: Instant) -> u32 {
            let period = 1.0 / self.refresh;
            let Some(grid) = self.grid else {
                self.grid = Some(now);
                self.owed = 0.0;
                self.missed = 0;
                return 1;
            };
            let since = now.saturating_duration_since(grid).as_secs_f64();
            let refreshes = (since / period + 0.5).floor();
            if refreshes < 1.0 {
                self.missed = 0;
                return 0;
            }
            if refreshes > 60.0 {
                self.grid = Some(now);
                self.owed = 0.0;
                self.missed = 0;
                return 1;
            }
            let counted = grid + Duration::from_secs_f64(refreshes * period);
            let drift = now.saturating_duration_since(counted).as_secs_f64() - counted.saturating_duration_since(now).as_secs_f64();
            let band = period / 8.0;
            let follow = if drift.abs() > band { (drift - band.copysign(drift)) * 0.1 } else { 0.0 };
            self.grid = Some(if follow >= 0.0 { counted + Duration::from_secs_f64(follow) } else { counted - Duration::from_secs_f64(-follow) });
            self.missed = refreshes as u32 - 1;
            let affordable = self.affordable(refreshes as u32);
            if affordable < refreshes as u32 && self.grid.is_some_and(|g| g > now) {
                self.grid = Some(now);
            }
            let refreshes = affordable;
            if self.locked() {
                return refreshes.min(MAX_PER_REFRESH);
            }
            self.owed += refreshes as f64 * period;
            let frame = 1.0 / self.core;
            let n = (self.owed / frame + 1e-6).floor();
            self.owed -= n * frame;
            self.owed = self.owed.min(frame * MAX_PER_REFRESH as f64);
            (n as u32).min(MAX_PER_REFRESH)
        }
    }


    /// Every rate a 60 Hz handheld meets (60, 59.94, 60.10 Hz panels, a 50 Hz and a 75 Hz mode): the lock, the sound's
    /// skew and every call's frames and misses are exactly the pacer's before 01.12.2026, through a minute with jitter,
    /// stalls, a heavy core that can't catch up, a pause and a core that changes its rate.
    #[test]
    fn panels_below_80_hz_pace_exactly_as_before() {
        let cores: Vec<f64> = NEAR_60.iter().chain(OFF_60).copied().chain([15.0, 20.0, 24.0, 25.0, 36.0, 40.0, 120.0, 0.0]).collect();
        for display_hz in [60.0, 59.94, 60.1, 50.0, 75.0, 72.0, 30.0] {
            for &core_fps in &cores {
                let old = core_fps > 0.0 && LOCK_BAND.contains(&(display_hz / core_fps));
                assert_eq!(locked(core_fps, display_hz), old, "core {core_fps} on {display_hz} Hz");
                assert_eq!(refreshes_per_frame(core_fps, display_hz), old.then_some(1));
                let skew = if old { display_hz / core_fps } else { 1.0 };
                assert_eq!(audio_skew(core_fps, display_hz).to_bits(), skew.to_bits(), "skew of {core_fps} on {display_hz} Hz");
                if core_fps <= 0.0 {
                    continue;
                }
                for per_frame_ms in [0.0, 3.0, 9.0, 20.0] {
                    let mut now = Pacer::new(core_fps, display_hz);
                    let mut then = Before::new(core_fps, display_hz);
                    let start = Instant::now();
                    let period_us = 1e6 / display_hz;
                    for i in 0..(display_hz * 60.0) as u64 {
                        // Jitter, a late call every 97th, a stall of two seconds at 1500, a pause at 2500, a rate change.
                        let mut at = (i as f64 * period_us) as i64 + 2_000 + jitter(i, 1_500);
                        if i % 97 == 0 {
                            at += (period_us * 1.6) as i64;
                        }
                        if i >= 1500 {
                            at += 2_000_000;
                        }
                        if i == 2500 {
                            now.restart();
                            then.restart();
                        }
                        if i == 3000 {
                            now.set_rates(core_fps * 0.999, display_hz);
                            then.set_rates(core_fps * 0.999, display_hz);
                        }
                        let t = start + Duration::from_micros(at as u64);
                        let (a, b) = (now.due(t), then.due(t));
                        assert_eq!((a, now.missed(), now.next_refresh()), (b, then.missed(), then.next_refresh()), "core {core_fps} on {display_hz} Hz, {per_frame_ms} ms, call {i}");
                        assert!(!now.resting(), "no planned rests below 80 Hz");
                        if a > 0 && per_frame_ms > 0.0 {
                            now.took(Duration::from_secs_f64(per_frame_ms / 1000.0));
                            then.took(Duration::from_secs_f64(per_frame_ms / 1000.0));
                        }
                    }
                }
            }
        }
    }

    /// What a minute on a panel showed, counted as the `player pacing:` line counts it, and from the panel's side: how
    /// many refreshes each core frame stayed on the screen.
    #[derive(Debug, Default)]
    struct Panel {
        frames: u64,
        /// Calls that ran nothing although no rest was planned (the line's `repeated=`).
        repeated: u32,
        /// Calls that ran two or more frames (`doubled=`).
        doubled: u32,
        /// Refreshes the calls came late by on a frame's refresh (`missed=`).
        missed: u32,
        /// Calls between two frames by plan (`rests=`).
        rests: u32,
        /// How many refreshes each picture stayed, by count: {2: 3598} for 60 fps on 120 Hz.
        holds: std::collections::BTreeMap<u32, u32>,
    }

    /// A minute of a vsync-driven player (Android's `GLSurfaceView`: one call per refresh, `jitter_us` early or late)
    /// at `display_hz` with a core at `core_fps`, judged after its first second. `before`: the pacer until 01.12.2026.
    fn on_panel(core_fps: f64, display_hz: f64, jitter_us: i64, before: bool) -> Panel {
        let mut new = Pacer::new(core_fps, display_hz);
        let mut old = Before::new(core_fps, display_hz);
        let mut stats = Stats::default();
        let start = Instant::now();
        let period_us = 1e6 / display_hz;
        let mut out = Panel::default();
        let mut since_picture = 0u32;
        let skip = display_hz as u64;
        for i in 0..(display_hz * 61.0) as u64 {
            let t = start + Duration::from_micros(((i as f64 * period_us) as i64 + 2_000 + jitter(i, jitter_us)) as u64);
            let (n, missed, resting) = if before { (old.due(t), old.missed(), false) } else { (new.due(t), new.missed(), new.resting()) };
            if i < skip {
                continue;
            }
            stats.call(t, n, Duration::from_millis(1));
            if resting {
                stats.rest();
            }
            stats.missed(missed);
            since_picture += 1;
            if n > 0 {
                if out.frames > 0 {
                    *out.holds.entry(since_picture).or_default() += 1;
                }
                since_picture = 0;
                out.frames += n as u64;
            }
        }
        (out.repeated, out.doubled) = stats.repeated_and_doubled();
        out.missed = stats.missed_refreshes();
        out.rests = stats.rests;
        out
    }

    /// The cores a handheld meets (NTSC 60, 59.94, SNES 60.10, Game Boy 59.73, PAL 50) on 60, 90, 120 and 144 Hz panels
    /// with a millisecond of jitter. Locked (60 Hz family on 120 Hz: every second refresh; 30 on 90 and 48 on 144: every
    /// third) each picture stays the same number of refreshes all minute, nothing repeated, doubled or missed, and the
    /// game keeps the panel's pace. Off any multiple (60 on 90 and 144, PAL on 120 and 144) frames go by time and keep
    /// the core's own speed with an even mix of two neighbouring holds, never a 1-refresh flash beside a 3.
    #[test]
    fn fast_panels_show_every_picture_for_the_same_number_of_refreshes() {
        // (core, panel, refreshes per frame when locked)
        let cases: &[(f64, f64, Option<u32>)] = &[
            (60.0, 60.0, Some(1)),
            (59.94, 60.0, Some(1)),
            (50.0, 60.0, None),
            (60.0, 120.0, Some(2)),
            (59.94, 120.0, Some(2)),
            (60.0988, 120.0, Some(2)),
            (59.7275, 120.0, Some(2)),
            (59.29, 120.0, Some(2)),
            (50.0, 120.0, None),
            (50.007, 120.0, None),
            (60.0, 90.0, None),
            (59.94, 90.0, None),
            (30.0, 90.0, Some(3)),
            (50.0, 90.0, None),
            (60.0, 144.0, None),
            (59.94, 144.0, None),
            (48.0, 144.0, Some(3)),
            (50.0, 144.0, None),
            (50.0, 100.0, Some(2)),
            (30.0, 120.0, Some(4)),
        ];
        for &(core_fps, display_hz, want) in cases {
            let case = format!("core {core_fps} on {display_hz} Hz");
            assert_eq!(refreshes_per_frame(core_fps, display_hz), want, "{case}");
            let run = on_panel(core_fps, display_hz, 1_000, false);
            assert_eq!((run.doubled, run.missed), (0, 0), "{case}: {run:?}");
            match want {
                Some(k) => {
                    assert_eq!(run.repeated, 0, "{case}: {run:?}");
                    assert_eq!(run.holds.keys().copied().collect::<Vec<_>>(), vec![k], "{case}: {run:?}");
                    let frames = display_hz * 60.0 / k as f64;
                    assert!((run.frames as f64 - frames).abs() <= 1.0, "{case}: {} frames, want {frames}", run.frames);
                    assert_eq!(run.rests as f64, frames * (k - 1) as f64, "{case}: every refresh between two frames a rest");
                    let skew = display_hz / (core_fps * k as f64);
                    assert!((audio_skew(core_fps, display_hz) - skew).abs() < 1e-12 && (skew - 1.0).abs() < 0.02, "{case}");
                }
                None => {
                    assert_eq!(audio_skew(core_fps, display_hz), 1.0, "{case}");
                    let frames = core_fps * 60.0;
                    assert!((run.frames as f64 - frames).abs() <= 2.0, "{case}: {} frames, want {frames}", run.frames);
                    let ratio = display_hz / core_fps;
                    let (lo, hi) = (ratio.floor() as u32, ratio.ceil() as u32);
                    assert!(run.holds.keys().all(|&h| h == lo || h == hi), "{case}: holds {:?}", run.holds);
                    assert_eq!(run.rests, 0, "{case}");
                }
            }
        }
    }

    /// The bug this is for: a SNES (60.10), a Game Boy (59.73) or a 59.94 game on a 120 Hz panel went by time until
    /// 01.12.2026, and as the core's clock drifted through the refreshes a picture now and then stayed one refresh or
    /// three instead of two: several stutters a minute. Locked, none, and the sound follows the panel's pace.
    #[test]
    fn a_60_hz_family_game_on_120_hz_no_longer_drifts_into_stutters() {
        for core_fps in [60.0988, 59.7275, 59.94, 59.826] {
            let old = on_panel(core_fps, 120.0, 1_000, true);
            let odd: u32 = old.holds.iter().filter(|(&h, _)| h != 2).map(|(_, &n)| n).sum();
            assert!(odd >= 4, "core {core_fps}: the old pacer was even on 120 Hz? {old:?}");
            let new = on_panel(core_fps, 120.0, 1_000, false);
            assert_eq!(new.holds.keys().copied().collect::<Vec<_>>(), vec![2], "core {core_fps}: {new:?}");
        }
    }

    /// Late calls at 120 Hz with a core every second refresh: one that only skipped a refresh in between runs the frame
    /// on time and misses nothing; one that skipped a frame's refresh runs it late (missed 1) or, landing on the next
    /// frame's refresh, runs both when they fit; a heavy core runs one and drops the other. The grid stays.
    #[test]
    fn late_calls_on_a_fast_panel_miss_only_the_frames_they_passed() {
        let start = Instant::now();
        let p = 1e6 / 120.0;
        let at = |r: f64| start + Duration::from_micros((r * p) as u64 + 300);
        let mut pacer = Pacer::new(60.0, 120.0);
        assert_eq!((pacer.due(at(0.0)), pacer.resting()), (1, false));
        assert_eq!((pacer.due(at(1.0)), pacer.resting()), (0, true));
        // Refresh 2 (a frame's) came on time, 3 (a rest) was skipped: the call at 4 runs the frame of 4, nothing missed.
        assert_eq!(pacer.due(at(2.0)), 1);
        assert_eq!((pacer.due(at(4.0)), pacer.missed()), (1, 0));
        // Refresh 6 (a frame's) skipped: the call at 7 runs it late.
        assert_eq!(pacer.due(at(5.0)), 0);
        assert_eq!((pacer.due(at(7.0)), pacer.missed(), pacer.resting()), (1, 1, false));
        // The grid stays: 8 is a frame's refresh again.
        assert_eq!((pacer.due(at(8.0)), pacer.missed()), (1, 0));
        // 10 skipped, the call lands on 12: two frames (10 and 12), the light core catches up.
        pacer.took(Duration::from_millis(2));
        assert_eq!(pacer.due(at(9.0)), 0);
        assert_eq!((pacer.due(at(12.0)), pacer.missed()), (2, 1));
        // A heavy core (7 ms a frame: two don't fit in three quarters of the two refreshes until the next frame's) runs one.
        for _ in 0..30 {
            pacer.took(Duration::from_millis(7));
        }
        assert_eq!(pacer.due(at(13.0)), 0);
        assert_eq!((pacer.due(at(16.0)), pacer.missed()), (1, 1));
        assert_eq!((pacer.due(at(17.0)), pacer.resting()), (0, true));
        assert_eq!(pacer.due(at(18.0)), 1);
        // A pause starts the grid again with a frame at once.
        pacer.restart();
        assert_eq!((pacer.due(at(18.6)), pacer.resting()), (1, false));
        assert_eq!((pacer.due(at(19.6)), pacer.resting()), (0, true));
        assert_eq!(pacer.due(at(20.6)), 1);
    }

    /// A compositor that calls only every third refresh of a 120 Hz panel (25 ms) with a light core (4 ms a frame): the
    /// calls alternate one and two frames and the game keeps its 60 frames a second, as the pacer before 01.12.2026 did
    /// by time (capping catch-up at one refresh's share ran it at 40).
    #[test]
    fn a_compositor_calling_every_third_refresh_keeps_the_game_at_60() {
        let start = Instant::now();
        let (mut new, mut old) = (Pacer::new(60.0, 120.0), Before::new(60.0, 120.0));
        let (mut frames_new, mut frames_old) = (0u32, 0u32);
        for i in 0..400u64 {
            let t = start + Duration::from_micros(i * 25_000 + 300);
            let (a, b) = (new.due(t), old.due(t));
            if a > 0 {
                new.took(Duration::from_millis(4));
            }
            if b > 0 {
                old.took(Duration::from_millis(4));
            }
            frames_new += a;
            frames_old += b;
        }
        assert!((frames_old as i64 - 600).abs() <= 2, "the old pacer: {frames_old}");
        assert!((frames_new as i64 - 600).abs() <= 2, "ten seconds at 60 fps: {frames_new}");
    }

    /// A core that changes its rate right after a late frame (60 to 40 fps on 120 Hz): the frame that just ran starts the
    /// new rhythm, so the next one comes three refreshes later, not two.
    #[test]
    fn a_new_divisor_starts_at_the_frame_that_just_ran() {
        let start = Instant::now();
        let at = |r: f64| start + Duration::from_micros((r * 1e6 / 120.0) as u64 + 300);
        let mut pacer = Pacer::new(60.0, 120.0);
        assert_eq!(pacer.due(at(0.0)), 1);
        assert_eq!(pacer.due(at(1.0)), 0);
        assert_eq!((pacer.due(at(3.0)), pacer.missed()), (1, 1));
        pacer.set_rates(40.0, 120.0);
        assert_eq!(pacer.refreshes_per_frame(), Some(3));
        assert_eq!(pacer.due(at(4.0)), 0);
        assert_eq!(pacer.due(at(5.0)), 0);
        assert_eq!(pacer.due(at(6.0)), 1);
    }

    /// The panel switching under the game (Android may take 120 Hz down to 60 for the game's vote, `FrameRate.java`):
    /// the player tells the pacer the new rate and the next refreshes run one frame each; back to 120, every second.
    #[test]
    fn a_panel_that_switches_between_120_and_60_hz_keeps_the_game_s_pace() {
        let start = Instant::now();
        let mut pacer = Pacer::new(60.0, 120.0);
        let mut t = 0.0f64;
        let mut frames = 0u32;
        for _ in 0..240 {
            frames += pacer.due(start + Duration::from_secs_f64(t));
            t += 1.0 / 120.0;
        }
        pacer.set_rates(60.0, 60.0);
        assert_eq!(pacer.refreshes_per_frame(), Some(1));
        for _ in 0..120 {
            frames += pacer.due(start + Duration::from_secs_f64(t));
            t += 1.0 / 60.0;
        }
        pacer.set_rates(60.0, 120.0);
        for _ in 0..240 {
            frames += pacer.due(start + Duration::from_secs_f64(t));
            t += 1.0 / 120.0;
        }
        assert!((frames as i64 - 360).abs() <= 1, "six seconds at 60 fps: {frames}");
    }

    /// The line on a fast panel: the mode names the refreshes per frame and the planned rests stand apart from the
    /// repeats; a 60 Hz panel's line is unchanged (no `rests=`).
    #[test]
    fn the_pacing_line_names_planned_rests_on_a_fast_panel() {
        let start = Instant::now();
        let mut stats = Stats::default();
        stats.call(start, 1, Duration::from_millis(3));
        stats.call(start + Duration::from_millis(8), 0, Duration::ZERO);
        stats.rest();
        stats.call(start + Duration::from_millis(17), 0, Duration::ZERO);
        let line = stats.line(Some(2), 60.0, 120.0, 4, 1286, "4-7");
        assert!(line.starts_with("calls=3 repeated=1 doubled=0 missed=0"), "{line}");
        assert!(line.contains("mode=every-2-refreshes") && line.ends_with("fast_cpus=4-7 rests=1"), "{line}");
        assert!(stats.line(Some(1), 60.0, 60.0, 4, 0, "all").ends_with("fast_cpus=all"));
        assert!(stats.line(None, 50.0, 60.0, 4, 0, "all").contains("mode=by-time"));
    }

    #[test]
    fn refresh_tracker_measures_off_rate_panel_and_ignores_outliers_and_exact_panels() {
        let start = Instant::now();
        // A 59.52 Hz panel (16.80 ms swap interval) reported as 60.00 Hz with jitter and occasional stall spikes.
        let mut tracker = RefreshTracker::new(60.0);
        let mut t_us = 0u64;
        let mut updated = None;
        for i in 0..260u64 {
            let spike = i == 30 || i == 90;
            let step_us = if spike { 33_600 } else { (16_800i64 + jitter(i, 350)) as u64 };
            t_us += step_us;
            if let Some(hz) = tracker.observe(start + Duration::from_micros(t_us), !spike) {
                updated = Some(hz);
            }
        }
        let hz = updated.expect("59.52 Hz panel must be detected after a clean window");
        assert!((hz - (1000.0 / 16.80)).abs() < 0.08, "expected ~59.52 Hz, got {hz:.3}");
        assert_eq!(tracker.effective_hz(), hz);

        // Pause break preserves the learned effective rate and ignores the gap across the pause.
        tracker.break_gap();
        t_us += 5_000_000;
        assert_eq!(tracker.observe(start + Duration::from_micros(t_us), true), None);
        assert_eq!(tracker.effective_hz(), hz);

        // An accurate 60.00 Hz panel with normal ±0.4 ms jitter stays snapped at reported 60.00 Hz.
        let mut exact = RefreshTracker::new(60.0);
        for i in 0..600u64 {
            let et_us = ((i + 1) as f64 * (1_000_000.0 / 60.0)) as u64;
            let at = (et_us as i64 + jitter(i, 400)).max(0) as u64;
            assert_eq!(exact.observe(start + Duration::from_micros(at), true), None, "accurate 60 Hz panel must not twitch");
        }
        assert_eq!(exact.effective_hz(), 60.0);

        // A slow CPU-bound stream (25 ms gaps) is outside the ±15 % acceptance window and never shifts the rate.
        let mut slow = RefreshTracker::new(60.0);
        for i in 0..300u64 {
            assert_eq!(slow.observe(start + Duration::from_millis(i * 25), true), None);
        }
        assert_eq!(slow.effective_hz(), 60.0);
    }

    /// Periodic +2.7 ms wakeup delays on an exact 60.00 Hz panel (one frame per refresh, with single-frame
    /// or two-frame catch-up back onto the VSync grid) must never bias `RefreshTracker` upward toward 61 Hz
    /// or emit spurious rate changes that would reset audio drift trim.
    #[test]
    fn refresh_tracker_ignores_periodic_paired_2_7_ms_jitter_on_exact_60_hz_panel() {
        let start = Instant::now();
        let period_us = 1_000_000.0 / 60.0;

        // Pattern A: periodic +2.7 ms delay followed by +0.4 ms partial catch-up then back on grid
        // (produces a rejected +2.7 ms gap followed by an accepted -2.3 ms rebound and -0.4 ms tail).
        let mut partial_rebound = RefreshTracker::new(60.0);
        for i in 0..1200u64 {
            let offset_us: i64 = match i % 9 {
                4 => 2_700,
                5 => 400,
                _ => 0,
            };
            let at_us = ((i as f64 * period_us).round() as i64 + offset_us).max(0) as u64;
            let update = partial_rebound.observe(start + Duration::from_micros(at_us), true);
            assert_eq!(update, None, "periodic +2.7 ms jitter must not shift 60 Hz panel at frame {i}: got {update:?}");
        }
        assert_eq!(partial_rebound.effective_hz(), 60.0);

        // Pattern B: previous frame slightly early (-0.3 ms), delayed frame +2.4 ms (+2.7 ms gap), next frame on grid (-2.4 ms rebound).
        let mut asymmetric_rebound = RefreshTracker::new(60.0);
        for i in 0..1200u64 {
            let offset_us: i64 = match i % 10 {
                4 => -300,
                5 => 2_400,
                _ => 0,
            };
            let at_us = ((i as f64 * period_us).round() as i64 + offset_us).max(0) as u64;
            let update = asymmetric_rebound.observe(start + Duration::from_micros(at_us), true);
            assert_eq!(update, None, "asymmetric +2.7 ms/-2.4 ms jitter must not shift 60 Hz panel at frame {i}: got {update:?}");
        }
        assert_eq!(asymmetric_rebound.effective_hz(), 60.0);

        // Pattern C: clean 60 Hz after a noisy burst of +2.7 ms delays stays at 60.00 Hz without oscillating.
        let mut burst_then_clean = RefreshTracker::new(60.0);
        for i in 0..1000u64 {
            let offset_us: i64 = if i < 400 {
                match i % 9 {
                    4 => 2_700,
                    5 => 400,
                    _ => 0,
                }
            } else {
                jitter(i, 350)
            };
            let at_us = ((i as f64 * period_us).round() as i64 + offset_us).max(0) as u64;
            assert_eq!(burst_then_clean.observe(start + Duration::from_micros(at_us), true), None,
                "burst-then-clean 60 Hz panel must never trigger a trim reset at frame {i}");
        }
        assert_eq!(burst_then_clean.effective_hz(), 60.0);

        // Pattern D: paired +2.4 ms/-2.4 ms jitter inside the ±15 % window telescopes out across the unbroken span.
        let mut interior_jitter = RefreshTracker::new(60.0);
        for i in 0..1200u64 {
            let offset_us: i64 = if i % 10 == 5 { 2_400 } else { 0 };
            let at_us = ((i as f64 * period_us).round() as i64 + offset_us).max(0) as u64;
            assert_eq!(interior_jitter.observe(start + Duration::from_micros(at_us), true), None,
                "paired interior jitter must telescope out on 60 Hz panel at frame {i}");
        }
        assert_eq!(interior_jitter.effective_hz(), 60.0);
    }

    #[test]
    fn pacer_steady_frame_rejects_overrun_core_or_turn_time() {
        let mut pacer = Pacer::new(60.0, 60.0);
        let t0 = Instant::now();
        let due = pacer.due(t0);
        assert_eq!(due, 1);
        assert!(pacer.steady_frame(due, 1, Duration::from_millis(4), Duration::from_millis(6)));
        // Slow core run or slow upload/turn exceeding one refresh budget must mark the frame non-steady
        // even though `due` was 1 and `missed` was 0 at call start.
        assert!(!pacer.steady_frame(due, 1, Duration::from_millis(48), Duration::from_millis(49)));
        assert!(!pacer.steady_frame(due, 1, Duration::from_millis(4), Duration::from_millis(20)));
        assert!(!pacer.steady_frame(2, 2, Duration::from_millis(4), Duration::from_millis(6)));

        // On a 120 Hz panel locked every 2 refreshes, one frame budget is 2 / 120 = 16.67 ms (not 8.33 ms).
        let mut fast = Pacer::new(60.0, 120.0);
        let fast_due = fast.due(t0);
        assert!(fast.steady_frame(fast_due, 1, Duration::from_millis(10), Duration::from_millis(12)));
        assert!(!fast.steady_frame(fast_due, 1, Duration::from_millis(20), Duration::from_millis(20)));
    }

    #[test]
    fn pacer_steady_pacing_accepts_planned_idle_ticks_and_rejects_drops_and_overruns() {
        let t0 = Instant::now();

        // PAL 50 Hz on a 60 Hz panel: 10 planned `due == 0` ticks per second stay steady for audio drift.
        let mut pal = Pacer::new(50.0, 60.0);
        let period = Duration::from_secs_f64(1.0 / 60.0);
        let mut planned_idles = 0u32;
        for i in 0..60u32 {
            let due = pal.due(t0 + period * i);
            if due == 0 {
                planned_idles += 1;
                assert!(!pal.steady_frame(0, 0, Duration::ZERO, Duration::from_millis(1)));
                assert!(pal.steady_pacing(0, 0, Duration::ZERO, Duration::from_millis(1)),
                    "planned PAL idle tick at refresh {i} must stay steady");
                assert!(!pal.steady_pacing(0, 0, Duration::ZERO, Duration::from_millis(25)),
                    "overrun turn on an idle tick must still trip holdoff");
            } else {
                assert_eq!(due, 1);
                assert!(pal.steady_pacing(1, 1, Duration::from_millis(5), Duration::from_millis(7)));
            }
        }
        assert_eq!(planned_idles, 10, "expected 10 planned idle ticks per second for 50 Hz on 60 Hz");

        // A real missed refresh on PAL still trips holdoff (`steady_pacing == false`).
        let late_due = pal.due(t0 + period * 62);
        assert!(pal.missed() >= 1);
        assert!(!pal.steady_pacing(late_due, late_due, Duration::from_millis(4), Duration::from_millis(6)));

        // An early wakeup (`refreshes < 1.0`) is not a planned idle tick.
        let mut locked60 = Pacer::new(60.0, 60.0);
        assert_eq!(locked60.due(t0), 1);
        assert_eq!(locked60.due(t0 + Duration::from_millis(2)), 0);
        assert!(!locked60.steady_pacing(0, 0, Duration::ZERO, Duration::from_millis(1)));

        // 60 fps on a 120 Hz panel: resting refreshes between active frames stay steady.
        let mut fast = Pacer::new(60.0, 120.0);
        let fast_period = Duration::from_secs_f64(1.0 / 120.0);
        assert_eq!(fast.due(t0), 1);
        assert_eq!(fast.due(t0 + fast_period), 0);
        assert!(fast.resting());
        assert!(fast.steady_pacing(0, 0, Duration::ZERO, Duration::from_millis(2)));
        assert!(!fast.steady_pacing(0, 0, Duration::ZERO, Duration::from_millis(20)));
    }
}
