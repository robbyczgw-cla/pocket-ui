//! Pocket TV: a muted gameplay screensaver for the free shelf (`0.13`, `B-020`).
//!
//! Pure, platform-independent state machine, fair deterministic game picker, TV zoom transition math,
//! capped wake-budget contract, and backward-compatible settings model.
//!
//! Safety contract (never broken):
//! - Default is `Mode::Off` (strictly opt-in; existing `settings.json` files are unchanged).
//! - Battery wake budget is hard-capped (`DEFAULT_BATTERY_CAP_MINS = 10` min on battery, `CHARGING_CAP = 30` min
//!   while plugged in) and immediately aborts below `MIN_BATTERY_PERCENT` (20 %).
//! - Holds off only the idle screen-off transition via `sleep::Ctx::screensaver_hold`, never via `ctx.busy`, so the
//!   power button, clamshell lid, swivel, and low/critical battery alerts always take immediate precedence.
//! - Once the budget expires, `budget_exhausted_until_input` prevents immediate re-entry so auto-sleep turns the
//!   screen off and proceeds to deep sleep without delay.
//! - In Kids Mode, the playlist strictly includes only games approved for the child's shelf.

use std::collections::{BTreeMap, VecDeque};
use std::path::PathBuf;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use crate::pad::Button;

#[path = "pocket_tv_stage.rs"]
mod stage;
pub use stage::*;

/// Minimum battery percentage required to enter or stay in Pocket TV.
/// Strictly below this threshold (`< 20 %`), Pocket TV refuses to start and immediately aborts if running.
pub const MIN_BATTERY_PERCENT: u8 = 20;

/// Minimum battery percentage required on battery power for live `pocket-core --showcase` demos.
/// Below this level (or on Android / heavy systems), Pocket TV stays on the low-power slideshow path.
pub const LIVE_MIN_BATTERY_PERCENT: u8 = 25;

/// Default idle delay before Pocket TV starts (2 minutes).
pub const DEFAULT_DELAY_SECS: u32 = 120;
/// Idle trigger choices in seconds: 1 min, 2 min, 5 min.
pub const DELAY_CHOICES: [u32; 3] = [60, 120, 300];

/// Default rotation interval per game channel (20 seconds).
pub const DEFAULT_INTERVAL_SECS: u32 = 20;
/// Supported channel rotation intervals in seconds.
pub const INTERVAL_CHOICES: [u32; 3] = [15, 20, 30];

/// Default maximum runtime on battery power before releasing `screensaver_hold` (10 minutes).
pub const DEFAULT_BATTERY_CAP_MINS: u32 = 10;
/// Supported battery budget caps in minutes.
pub const BATTERY_CAP_CHOICES: [u32; 3] = [5, 10, 15];

/// Hard runtime cap while plugged into USB-C / AC power (30 minutes, prevents OLED burn-in).
pub const CHARGING_CAP: Duration = Duration::from_secs(30 * 60);

/// Duration of the smoothstep camera zoom from the TV glass to full screen.
pub const ZOOM_IN_DURATION: Duration = Duration::from_millis(360);
/// Duration of the smoothstep camera zoom returning to the shelf.
pub const ZOOM_OUT_DURATION: Duration = Duration::from_millis(240);
/// Duration of the CRT static crossfade between channels.
pub const STATIC_CROSSFADE_DURATION: Duration = Duration::from_millis(220);
/// Duration of the calm favourite star OSD feedback after pressing X.
pub const FAV_OSD_DURATION: Duration = Duration::from_millis(1500);
/// The same banner saying that the card refused the favourite: a sentence to read.
pub const FAV_REFUSED_DURATION: Duration = Duration::from_millis(3500);
/// How long the corner OSD stays fully visible after a channel opens before gently fading out.
pub const OSD_HOLD: Duration = Duration::from_millis(4500);
/// Duration of the gentle OSD fade-out so gameplay and artwork shine unobstructed.
pub const OSD_FADE: Duration = Duration::from_millis(1000);
/// Seconds into a slideshow slot when Title fades into Snap (when both exist).
pub const SLIDESHOW_SWAP_AT: Duration = Duration::from_secs(8);
/// Duration of the smooth Title-to-Snap slideshow crossfade.
pub const SLIDESHOW_FADE_DURATION: Duration = Duration::from_millis(360);
/// Animation frame cadence while zooming or crossfading (~60 fps).
pub const ANIM_FRAME: Duration = Duration::from_millis(16);

/// Maximum channel history entries kept for Left / L1 back-navigation.
pub const HISTORY_CAP: usize = 16;

/// Amplitude of the per-channel OLED burn-in drift for the OSD overlay in logical pixels.
pub const OSD_DRIFT_PX: i32 = 4;

const OSD_DRIFT_RING: [(i32, i32); 8] = [
    (0, 0),
    (OSD_DRIFT_PX, 0),
    (OSD_DRIFT_PX, OSD_DRIFT_PX),
    (0, OSD_DRIFT_PX),
    (-OSD_DRIFT_PX, OSD_DRIFT_PX),
    (-OSD_DRIFT_PX, 0),
    (-OSD_DRIFT_PX, -OSD_DRIFT_PX),
    (0, -OSD_DRIFT_PX),
];

/// Non-game systems excluded from the Pocket TV demo pool (ports, tools, Android apps, PC streaming).
const EXCLUDED_SYSTEMS: [&str; 5] = ["ports", "tools", "android", "streaming", "moonlight"];

/// Returns `true` when `system` is a non-game category that should not appear in Pocket TV.
pub fn is_excluded_system(system: &str) -> bool {
    EXCLUDED_SYSTEMS.iter().any(|s| s.eq_ignore_ascii_case(system))
}

/// Deterministic +/-4 px OLED burn-in drift offset for the Pocket TV channel OSD.
pub fn osd_drift_offset(channel_step: u64) -> (i32, i32) {
    OSD_DRIFT_RING[(channel_step as usize) % OSD_DRIFT_RING.len()]
}

/// Smoothstep easing `3t^2 - 2t^3`, clamped to `[0.0, 1.0]`.
pub fn smoothstep(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// Fallback shelf anchor rectangle when the Cabinet TV glass rect is not on screen.
pub fn fallback_anchor(screen_w: i32, screen_h: i32) -> (i32, i32, i32, i32) {
    let w = (screen_w * 28 / 100).max(1);
    let h = (screen_h * 28 / 100).max(1);
    ((screen_w - w) / 2, (screen_h - h) / 2, w, h)
}

/// Interpolates the TV stage rectangle from `from` (Cabinet TV glass or shelf anchor) to full screen
/// `(0, 0, screen_w, screen_h)` for a smoothstepped `progress` in `[0.0, 1.0]`.
pub fn zoom_rect(from: (i32, i32, i32, i32), screen: (i32, i32), progress: f32) -> (i32, i32, i32, i32) {
    let p = progress.clamp(0.0, 1.0);
    let lerp = |a: i32, b: i32| -> i32 { (a as f32 + (b - a) as f32 * p).round() as i32 };
    let x = lerp(from.0, 0);
    let y = lerp(from.1, 0);
    let w = lerp(from.2, screen.0).max(1);
    let h = lerp(from.3, screen.1).max(1);
    (x, y, w, h)
}

/// When Pocket TV is allowed to start on the free shelf.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Mode {
    #[default]
    Off,
    Charging,
    Always,
}

impl Mode {
    pub const ALL: [Mode; 3] = [Mode::Off, Mode::Charging, Mode::Always];

    pub const fn label(self) -> &'static str {
        match self {
            Mode::Off => "Off",
            Mode::Charging => "While charging",
            Mode::Always => "Always",
        }
    }

    pub const fn allows_power(self, charging: bool) -> bool {
        match self {
            Mode::Off => false,
            Mode::Charging => charging,
            Mode::Always => true,
        }
    }

    pub const fn next(self) -> Mode {
        match self {
            Mode::Off => Mode::Charging,
            Mode::Charging => Mode::Always,
            Mode::Always => Mode::Off,
        }
    }

    pub const fn prev(self) -> Mode {
        match self {
            Mode::Off => Mode::Always,
            Mode::Charging => Mode::Off,
            Mode::Always => Mode::Charging,
        }
    }
}

/// Which library games Pocket TV draws its random rotation from.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Pool {
    #[default]
    All,
    Unplayed,
}

impl Pool {
    pub const ALL: [Pool; 2] = [Pool::All, Pool::Unplayed];

    pub const fn label(self) -> &'static str {
        match self {
            Pool::All => "All games",
            Pool::Unplayed => "Only unplayed",
        }
    }

    pub const fn toggled(self) -> Pool {
        match self {
            Pool::All => Pool::Unplayed,
            Pool::Unplayed => Pool::All,
        }
    }
}

fn default_delay_secs() -> u32 {
    DEFAULT_DELAY_SECS
}

fn default_interval_secs() -> u32 {
    DEFAULT_INTERVAL_SECS
}

fn default_battery_cap_mins() -> u32 {
    DEFAULT_BATTERY_CAP_MINS
}

fn default_true() -> bool {
    true
}

fn is_true(v: &bool) -> bool {
    *v
}

fn is_default_delay(v: &u32) -> bool {
    *v == DEFAULT_DELAY_SECS
}

fn is_default_interval(v: &u32) -> bool {
    *v == DEFAULT_INTERVAL_SECS
}

fn is_default_battery_cap(v: &u32) -> bool {
    *v == DEFAULT_BATTERY_CAP_MINS
}

fn lenient_mode<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Mode, D::Error> {
    let v = <serde_json::Value as Deserialize>::deserialize(d)?;
    Ok(serde_json::from_value(v).unwrap_or_default())
}

fn lenient_pool<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Pool, D::Error> {
    let v = <serde_json::Value as Deserialize>::deserialize(d)?;
    Ok(serde_json::from_value(v).unwrap_or_default())
}

fn lenient_delay<'de, D: serde::Deserializer<'de>>(d: D) -> Result<u32, D::Error> {
    let v = <serde_json::Value as Deserialize>::deserialize(d)?;
    let n = v.as_u64().and_then(|x| u32::try_from(x).ok());
    Ok(match n {
        Some(secs) if (30..=1800).contains(&secs) => secs,
        _ => DEFAULT_DELAY_SECS,
    })
}

fn lenient_interval<'de, D: serde::Deserializer<'de>>(d: D) -> Result<u32, D::Error> {
    let v = <serde_json::Value as Deserialize>::deserialize(d)?;
    let n = v.as_u64().and_then(|x| u32::try_from(x).ok());
    Ok(match n {
        Some(secs) if (5..=120).contains(&secs) => secs,
        _ => DEFAULT_INTERVAL_SECS,
    })
}

fn lenient_battery_cap<'de, D: serde::Deserializer<'de>>(d: D) -> Result<u32, D::Error> {
    let v = <serde_json::Value as Deserialize>::deserialize(d)?;
    let n = v.as_u64().and_then(|x| u32::try_from(x).ok());
    Ok(match n {
        Some(mins) if (1..=30).contains(&mins) => mins,
        _ => DEFAULT_BATTERY_CAP_MINS,
    })
}

fn lenient_bool_true<'de, D: serde::Deserializer<'de>>(d: D) -> Result<bool, D::Error> {
    let v = <serde_json::Value as Deserialize>::deserialize(d)?;
    Ok(v.as_bool().unwrap_or(true))
}

/// Persisted Pocket TV settings in `settings.json` under `"pocket_tv"`.
///
/// Omitted completely from `settings.json` when at its default (`Mode::Off`, 120 s, `Pool::All`,
/// 20 s interval, 10 min battery cap, `live_demos: true`), keeping full backward compatibility.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct PocketTvConfig {
    #[serde(default, deserialize_with = "lenient_mode")]
    pub mode: Mode,
    #[serde(default = "default_delay_secs", deserialize_with = "lenient_delay", skip_serializing_if = "is_default_delay")]
    pub delay_secs: u32,
    #[serde(default, deserialize_with = "lenient_pool", skip_serializing_if = "is_pool_all")]
    pub pool: Pool,
    #[serde(default = "default_interval_secs", deserialize_with = "lenient_interval", skip_serializing_if = "is_default_interval")]
    pub interval_secs: u32,
    #[serde(default = "default_battery_cap_mins", deserialize_with = "lenient_battery_cap", skip_serializing_if = "is_default_battery_cap")]
    pub battery_cap_mins: u32,
    #[serde(default = "default_true", deserialize_with = "lenient_bool_true", skip_serializing_if = "is_true")]
    pub live_demos: bool,
}

fn is_pool_all(p: &Pool) -> bool {
    *p == Pool::All
}

impl Default for PocketTvConfig {
    fn default() -> Self {
        Self {
            mode: Mode::Off,
            delay_secs: DEFAULT_DELAY_SECS,
            pool: Pool::All,
            interval_secs: DEFAULT_INTERVAL_SECS,
            battery_cap_mins: DEFAULT_BATTERY_CAP_MINS,
            live_demos: true,
        }
    }
}

impl PocketTvConfig {
    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }

    pub const fn is_enabled(&self) -> bool {
        !matches!(self.mode, Mode::Off)
    }

    pub const fn unplayed_only(&self) -> bool {
        matches!(self.pool, Pool::Unplayed)
    }

    pub fn delay(&self) -> Duration {
        Duration::from_secs(u64::from(self.delay_secs.clamp(30, 1800)))
    }

    pub fn interval(&self) -> Duration {
        Duration::from_secs(u64::from(self.interval_secs.clamp(5, 120)))
    }

    /// Hard wake-budget cap for one Pocket TV session.
    /// On battery: strictly capped to `battery_cap_mins` (default 10 min, bounded to 1..=30 min).
    /// On charger: capped to `CHARGING_CAP` (30 min) to protect OLED panels.
    pub fn max_run(&self, charging: bool) -> Duration {
        if charging {
            CHARGING_CAP
        } else {
            Duration::from_secs(u64::from(self.battery_cap_mins.clamp(1, 30)) * 60)
        }
    }

    /// Whether live `pocket-core --showcase` playback is permitted on this platform and battery level.
    /// Android runs its player in a separate Activity, so Android always uses the slideshow path.
    pub fn allows_live_demo(&self, android: bool, charging: bool, battery_percent: Option<u8>) -> bool {
        if android || !self.live_demos {
            return false;
        }
        charging || battery_percent.is_none_or(|p| p >= LIVE_MIN_BATTERY_PERCENT)
    }

    /// Returns `true` when `screen_off` is shorter than `delay_secs`, meaning screen-off will fire first.
    pub fn screen_off_wins(&self, screen_off_secs: Option<u32>) -> bool {
        self.is_enabled() && screen_off_secs.is_some_and(|s| s < self.delay_secs)
    }

    /// Step `delay_secs` to the next or previous preset in `DELAY_CHOICES`.
    pub fn step_delay(&mut self, delta: i32, round: bool) {
        self.delay_secs = step_u32(&DELAY_CHOICES, self.delay_secs, delta, round);
    }

    /// Step `battery_cap_mins` to the next or previous preset in `BATTERY_CAP_CHOICES`.
    pub fn step_battery_cap(&mut self, delta: i32, round: bool) {
        self.battery_cap_mins = step_u32(&BATTERY_CAP_CHOICES, self.battery_cap_mins, delta, round);
    }
}

fn step_u32(choices: &[u32], now: u32, delta: i32, round: bool) -> u32 {
    let next = if delta < 0 {
        choices.iter().rev().find(|c| **c < now).copied()
    } else {
        choices.iter().find(|c| **c > now).copied()
    };
    match next {
        Some(v) => v,
        None if round && delta > 0 => choices[0],
        None if round && delta < 0 => choices[choices.len() - 1],
        None => now,
    }
}

/// User-facing strings for Settings and the Pocket TV overlay (all translated in `assets/i18n/*.tsv`).
pub const TITLE: &str = "Pocket TV";
pub const BLURB: &str = "Shows games from your shelf while idle, muted and capped on battery.";
pub const ROW_START_AFTER: &str = "Start after";
pub const ROW_GAME_POOL: &str = "Game pool";
pub const ROW_BATTERY_LIMIT: &str = "Battery limit";
pub const ROW_LIVE_DEMOS: &str = "Live gameplay demos";
pub const ROW_START_NOW: &str = "Start Pocket TV now";
pub const HELP_DELAY: &str = "How long the shelf stays still before Pocket TV begins.";
pub const HELP_POOL: &str = "Choose all visible games or only games you have not played yet.";
pub const HELP_BATTERY_LIMIT: &str = "Stops Pocket TV on battery after this time so auto-sleep works as usual. Plugged in caps at 30 min.";
pub const HELP_LIVE_DEMOS: &str = "Runs supported classic games live without sound. Heavy consoles and low battery use the CRT slideshow.";
pub const HELP_START_NOW: &str = "Preview Pocket TV right now on your shelf.";
pub const BLOCKED_NO_GAMES: &str = "Add a game to your shelf first to preview Pocket TV.";
pub const BLOCKED_LOW_BATTERY: &str = "Pocket TV pauses below 20% battery. Plug in to preview.";
pub const OSD_FAV_ADDED: &str = "Added to favourites";
pub const OSD_FAV_REMOVED: &str = "Removed from favourites";
pub const OSD_UNPLAYED_FALLBACK: &str = "All games played, showing full library";
pub const HINT_PLAY: &str = "Play";
pub const HINT_FAV: &str = "Fav";
pub const HINT_FAVOURITE: &str = "Favourite";
pub const HINT_NEXT: &str = "Next";
pub const HINT_CHANNEL: &str = "Channel";
pub const HINT_BACK: &str = "Back";
pub const HINT_START: &str = "Start";
pub const BADGE_LIVE: &str = "LIVE";
pub const SCREEN_OFF_SHORTER_NOTE: &str = "Screen off is shorter than Pocket TV, so the screen turns off first.";

/// Human-readable label for a Pocket TV idle delay in seconds.
pub fn delay_label(secs: u32) -> String {
    match secs {
        60 => "1 min".into(),
        120 => "2 min".into(),
        300 => "5 min".into(),
        s if s % 60 == 0 => format!("{} min", s / 60),
        s => format!("{s} s"),
    }
}

/// Human-readable label for the battery runtime cap in minutes.
pub fn battery_cap_label(mins: u32) -> String {
    match mins {
        5 => "5 min".into(),
        10 => "10 min".into(),
        15 => "15 min".into(),
        m => format!("{m} min"),
    }
}

/// One library game candidate supplied to the Pocket TV playlist builder.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Candidate {
    pub system: String,
    pub name: String,
    pub path: PathBuf,
    pub played: bool,
    pub kid_allowed: bool,
    pub hidden: bool,
}

/// One active game entry selected by Pocket TV.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    pub system: String,
    pub name: String,
    pub path: PathBuf,
}

impl From<&Candidate> for Entry {
    fn from(c: &Candidate) -> Self {
        Self {
            system: c.system.clone(),
            name: c.name.clone(),
            path: c.path.clone(),
        }
    }
}

/// Small deterministic SplitMix64 PRNG so shuffle order is reproducible in tests with zero external crates.
#[derive(Clone, Copy, Debug)]
struct Rng(u64);

impl Rng {
    fn new(seed: u64) -> Self {
        Self(seed ^ 0x9e37_79b9_7f4a_7c15)
    }

    fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }

    fn gen_range(&mut self, upper: usize) -> usize {
        if upper <= 1 {
            return 0;
        }
        (self.next_u64() as usize) % upper
    }

    fn shuffle<T>(&mut self, slice: &mut [T]) {
        for i in (1..slice.len()).rev() {
            let j = self.gen_range(i + 1);
            slice.swap(i, j);
        }
    }
}

/// Deterministic, console-diverse playlist with no immediate back-to-back repeats and a 16-entry history.
#[derive(Clone, Debug)]
pub struct Playlist {
    /// Eligible entries kept for reshuffling when a cycle completes.
    source: Vec<Entry>,
    /// Current shuffled cycle order.
    order: Vec<Entry>,
    /// Next index to draw from `order`.
    cursor: usize,
    /// Base seed and cycle counter for deterministic reshuffles.
    seed: u64,
    cycle: u64,
    /// True when `Pool::Unplayed` found zero unplayed games and fell back to all visible games.
    used_unplayed_fallback: bool,
    /// Bounded history of shown entries (`<= HISTORY_CAP`) for Left/L1 navigation.
    history: VecDeque<Entry>,
    /// Index of the currently shown entry inside `history`.
    history_pos: Option<usize>,
    /// Total channel advances (drives the +/-4 px OLED drift ring).
    channel_step: u64,
}

impl Playlist {
    /// Builds a filtered, console-interleaved playlist from `candidates`.
    ///
    /// Filtering rules:
    /// - Hidden games and non-game categories (`ports`, `tools`, `android`, `streaming`, `moonlight`) are excluded.
    /// - When `kids_mode` is `true`, only entries with `kid_allowed == true` are ever included (no fallback!).
    /// - When `pool == Pool::Unplayed`, prefers `!played`; if none exist, falls back to all eligible entries
    ///   (still respecting `kids_mode`) and marks `used_unplayed_fallback() == true`.
    pub fn build(candidates: &[Candidate], kids_mode: bool, pool: Pool, seed: u64) -> Self {
        let eligible: Vec<Candidate> = candidates
            .iter()
            .filter(|c| !c.hidden && !is_excluded_system(&c.system) && (!kids_mode || c.kid_allowed))
            .cloned()
            .collect();

        let (selected, used_unplayed_fallback) = match pool {
            Pool::All => (eligible, false),
            Pool::Unplayed => {
                let unplayed: Vec<Candidate> = eligible.iter().filter(|c| !c.played).cloned().collect();
                if unplayed.is_empty() && !eligible.is_empty() {
                    (eligible, true)
                } else {
                    (unplayed, false)
                }
            }
        };

        let source: Vec<Entry> = selected.iter().map(Entry::from).collect();
        let order = build_spread_cycle(&source, seed, None);
        Self {
            source,
            order,
            cursor: 0,
            seed,
            cycle: 0,
            used_unplayed_fallback,
            history: VecDeque::with_capacity(HISTORY_CAP),
            history_pos: None,
            channel_step: 0,
        }
    }

    pub fn is_empty(&self) -> bool {
        self.source.is_empty()
    }

    pub fn len(&self) -> usize {
        self.source.len()
    }

    pub fn used_unplayed_fallback(&self) -> bool {
        self.used_unplayed_fallback
    }

    pub fn channel_step(&self) -> u64 {
        self.channel_step
    }

    pub fn current(&self) -> Option<&Entry> {
        self.history_pos.and_then(|idx| self.history.get(idx))
    }

    /// Returns the next game, either moving forward through history or drawing from the shuffled cycle.
    /// Guarantees no immediate back-to-back repeat whenever `self.len() >= 2`.
    pub fn next_game(&mut self) -> Option<Entry> {
        if self.source.is_empty() {
            return None;
        }
        // If the user stepped back with Left/L1, Right/auto-advance walks forward through history first.
        if let Some(pos) = self.history_pos {
            if pos + 1 < self.history.len() {
                self.history_pos = Some(pos + 1);
                self.channel_step = self.channel_step.saturating_add(1);
                return self.history.get(pos + 1).cloned();
            }
        }
        if self.cursor >= self.order.len() {
            let last_path = self.current().map(|e| e.path.clone());
            self.cycle = self.cycle.saturating_add(1);
            let next_seed = self.seed.wrapping_add(self.cycle.wrapping_mul(0x517c_c1b7_2722_0a95));
            self.order = build_spread_cycle(&self.source, next_seed, last_path.as_deref());
            self.cursor = 0;
        }
        let picked = self.order[self.cursor].clone();
        self.cursor += 1;
        if self.history.len() >= HISTORY_CAP {
            self.history.pop_front();
        }
        self.history.push_back(picked.clone());
        self.history_pos = Some(self.history.len() - 1);
        self.channel_step = self.channel_step.saturating_add(1);
        Some(picked)
    }

    /// Moves one step back in the channel history (Left / L1). Returns `None` if already at the oldest entry.
    pub fn prev_game(&mut self) -> Option<Entry> {
        let pos = self.history_pos?;
        if pos == 0 {
            return None;
        }
        self.history_pos = Some(pos - 1);
        self.channel_step = self.channel_step.saturating_add(1);
        self.history.get(pos - 1).cloned()
    }
}

/// Builds a shuffled cycle that spreads consoles apart (avoiding long runs of the same system)
/// and guarantees that `order[0].path != avoid_first` whenever `source.len() >= 2`.
fn build_spread_cycle(source: &[Entry], seed: u64, avoid_first: Option<&std::path::Path>) -> Vec<Entry> {
    if source.is_empty() {
        return Vec::new();
    }
    let mut rng = Rng::new(seed);
    let mut groups: BTreeMap<String, Vec<Entry>> = BTreeMap::new();
    for entry in source {
        groups.entry(entry.system.clone()).or_default().push(entry.clone());
    }
    let mut buckets: Vec<(String, Vec<Entry>)> = groups.into_iter().collect();
    for (_, list) in &mut buckets {
        rng.shuffle(list);
    }
    rng.shuffle(&mut buckets);

    let mut out = Vec::with_capacity(source.len());
    let mut last_sys: Option<String> = None;
    while out.len() < source.len() {
        // Prefer the fullest non-empty bucket whose system differs from `last_sys`.
        let mut best: Option<usize> = None;
        for (i, (sys, list)) in buckets.iter().enumerate() {
            if list.is_empty() {
                continue;
            }
            if last_sys.as_deref() == Some(sys.as_str()) {
                continue;
            }
            if best.is_none_or(|b| list.len() > buckets[b].1.len()) {
                best = Some(i);
            }
        }
        // If only the same system remains, pick it.
        let idx = best.or_else(|| buckets.iter().position(|(_, l)| !l.is_empty())).unwrap();
        let entry = buckets[idx].1.pop().unwrap();
        last_sys = Some(entry.system.clone());
        out.push(entry);
    }

    if out.len() >= 2 {
        if let Some(avoid) = avoid_first {
            if out[0].path == avoid {
                let swap_idx = (1..out.len())
                    .find(|&i| out[i].path != avoid)
                    .unwrap_or(1);
                out.swap(0, swap_idx);
            }
        }
    }
    out
}

/// Runtime eligibility context passed into [`PocketTv::tick`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Place {
    /// USB-C / AC charger connected.
    pub charging: bool,
    /// Battery percentage `0..=100`, or `None` when no battery sensor exists.
    pub battery_percent: Option<u8>,
    /// True on the free shelf (Home or system shelf, awake, no game running/starting, no menus/overlays/setup/power menu).
    pub free_shelf: bool,
    /// True when at least one eligible game is available for the playlist.
    pub has_games: bool,
    /// True when Motion is Off or Reduced (skips zoom animation for an instant cut).
    pub reduced_motion: bool,
}

impl Place {
    /// Battery guard: strictly requires `>= 20 %` whenever a battery reading is present.
    pub const fn battery_ok(&self) -> bool {
        match self.battery_percent {
            Some(p) => p >= MIN_BATTERY_PERCENT,
            None => true,
        }
    }

    pub const fn eligible(&self, config: &PocketTvConfig) -> bool {
        config.mode.allows_power(self.charging) && self.battery_ok() && self.free_shelf && self.has_games
    }
}

/// Why an active Pocket TV session ended automatically.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StopReason {
    /// Battery dropped below `MIN_BATTERY_PERCENT` (20 %).
    LowBattery,
    /// Capped session wake budget (`max_run`) expired; `screensaver_hold` is released for auto-sleep.
    BudgetExpired,
    /// Power button, lid close, swivel close, or system sleep interrupted Pocket TV.
    PowerOrLid,
    /// Shelf is no longer free, mode was disabled, charger unplugged in Charging mode, or no games exist.
    Ineligible,
}

/// Visual and lifecycle phase of the Pocket TV screensaver.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    Idle,
    ZoomIn {
        started: Instant,
        instant_motion: bool,
    },
    Playing {
        channel_started: Instant,
        switch_static_since: Option<Instant>,
    },
    ZoomOut {
        started: Instant,
        instant_motion: bool,
    },
}

/// Calm 1.5 s OSD banner shown when toggling a favourite with X inside Pocket TV.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FavOsd {
    pub starred: bool,
    /// The card refused it: nothing has changed.
    pub refused: bool,
    pub until: Instant,
}

impl FavOsd {
    pub fn label(self) -> &'static str {
        if self.refused {
            crate::storage_page::save_failed(crate::device::android_profile())
        } else if self.starred {
            OSD_FAV_ADDED
        } else {
            OSD_FAV_REMOVED
        }
    }
}

/// Input event forwarded to [`PocketTv::on_input`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Input {
    Press(Button),
    Release(Button),
    Touch(crate::touch::Phase),
}

/// What the App should do in response to [`PocketTv::on_input`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// Pocket TV is idle; input passes straight through to the shelf.
    PassThrough,
    /// Power button pressed while Pocket TV was active: Pocket TV aborted immediately; pass to `Sleep`.
    PassToSleep,
    /// Release or repeat of an input Pocket TV already handled: swallow so nothing underneath fires.
    Swallowed,
    /// `A` (confirm) pressed: immediately launch this game.
    Launch(Entry),
    /// `X` (`Button::North`) pressed: toggle favourite for this game (Pocket TV stays active).
    ToggleFavourite(Entry),
    /// `Right`/`R1` or `Left`/`L1` pressed: switched channel immediately (Pocket TV stays active).
    ChannelChanged(Entry),
    /// `B` or any other button/touch pressed: returning cleanly to the shelf.
    Dismissed,
}

/// What the event loop should do after [`PocketTv::tick`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tick {
    /// Idle and not waiting on an idle deadline.
    Idle,
    /// Entered Pocket TV (`ZoomIn`); repaint and wake at `next`.
    Entered { next: Instant },
    /// Active animation or channel transition needs a repaint; wake at `next`.
    Redraw { next: Instant },
    /// Auto-rotated to the next game channel; repaint and wake at `next`.
    ChannelChanged { next: Instant },
    /// Active and steady; wake at `next` for the next channel rotation, OSD expiry, or budget cap.
    WaitUntil(Instant),
    /// ZoomOut finished; repaint the clean shelf.
    Exited,
    /// Stopped automatically (budget expired, battery < 20 %, or left free shelf); repaint shelf.
    Stopped(StopReason),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Swallow {
    Button(Button),
    Touch,
}

/// Why an explicit `Start Pocket TV now` preview could not begin.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StartBlocked {
    /// Battery is strictly below `MIN_BATTERY_PERCENT` (20 %).
    LowBattery,
    /// No eligible games exist on the active shelf (or Kids Mode shelf).
    NoGames,
}

/// Pocket TV screensaver state machine.
pub struct PocketTv {
    config: PocketTvConfig,
    phase: Phase,
    swallow: Option<Swallow>,
    last_activity: Instant,
    session_started: Option<Instant>,
    /// True when started manually via "Start Pocket TV now" (bypasses `mode == Off` for this one preview,
    /// while still enforcing battery >= 20 %, wake budget cap, Kids Mode filter, power key and lid).
    preview: bool,
    /// When the corner OSD was last woken (entry, channel change, or favourite toggle).
    osd_since: Option<Instant>,
    /// Set when a session ends due to `StopReason::BudgetExpired`; prevents immediate re-entry
    /// until real user activity occurs, ensuring `Sleep` turns the screen off reliably.
    budget_exhausted_until_input: bool,
    playlist: Option<Playlist>,
    fav_osd: Option<FavOsd>,
    last_stop: Option<StopReason>,
}

impl PocketTv {
    pub fn new(config: PocketTvConfig, now: Instant) -> Self {
        Self {
            config,
            phase: Phase::Idle,
            swallow: None,
            last_activity: now,
            session_started: None,
            preview: false,
            osd_since: None,
            budget_exhausted_until_input: false,
            playlist: None,
            fav_osd: None,
            last_stop: None,
        }
    }

    pub fn config(&self) -> PocketTvConfig {
        self.config
    }

    /// Applies updated settings. If the mode is turned off while active (and not a manual preview), aborts immediately.
    pub fn set_config(&mut self, config: PocketTvConfig, now: Instant) {
        let pool_changed = self.config.pool != config.pool;
        self.config = config;
        if pool_changed {
            self.playlist = None;
        }
        if !self.preview && !config.is_enabled() && self.is_active() {
            self.abort(now, StopReason::Ineligible);
        }
    }

    pub fn phase(&self) -> Phase {
        self.phase
    }

    /// True when the active session was triggered manually via "Start Pocket TV now".
    pub fn is_preview(&self) -> bool {
        self.preview && self.is_active()
    }

    /// Starts Pocket TV immediately as a quick preview (from Settings › Look › Cozy extras › Pocket TV › Start Pocket TV now).
    ///
    /// Enforces every safety invariant: battery >= 20 %, Kids Mode / unplayed pool filtering, capped wake budget,
    /// and immediate abort on power key, lid, swivel, or critical battery. Clears `preview` as soon as the session ends.
    pub fn start_now<F>(&mut self, now: Instant, place: Place, build_playlist: F) -> Result<Instant, StartBlocked>
    where
        F: FnOnce() -> Playlist,
    {
        if !place.battery_ok() {
            return Err(StartBlocked::LowBattery);
        }
        if !place.has_games {
            return Err(StartBlocked::NoGames);
        }
        let mut pl = build_playlist();
        if pl.is_empty() {
            return Err(StartBlocked::NoGames);
        }
        pl.next_game();
        self.playlist = Some(pl);
        self.preview = true;
        self.budget_exhausted_until_input = false;
        self.session_started = Some(now);
        self.osd_since = Some(now);
        self.fav_osd = None;
        self.last_stop = None;
        self.swallow = None;
        let budget_at = now + self.config.max_run(place.charging);
        if place.reduced_motion {
            self.phase = Phase::Playing {
                channel_started: now,
                switch_static_since: None,
            };
            Ok(self.next_playing_deadline(now, budget_at))
        } else {
            self.phase = Phase::ZoomIn {
                started: now,
                instant_motion: false,
            };
            Ok((now + ANIM_FRAME).min(budget_at))
        }
    }

    /// True while Pocket TV is visible (`ZoomIn`, `Playing`, or `ZoomOut`).
    pub fn is_visible(&self) -> bool {
        !matches!(self.phase, Phase::Idle)
    }

    /// True while Pocket TV is actively running (`ZoomIn` or `Playing`).
    pub fn is_active(&self) -> bool {
        matches!(self.phase, Phase::ZoomIn { .. } | Phase::Playing { .. })
    }

    pub fn last_stop(&self) -> Option<StopReason> {
        self.last_stop
    }

    pub fn current_game(&self) -> Option<&Entry> {
        self.playlist.as_ref().and_then(Playlist::current)
    }

    pub fn used_unplayed_fallback(&self) -> bool {
        self.playlist.as_ref().is_some_and(Playlist::used_unplayed_fallback)
    }

    pub fn osd_drift(&self) -> (i32, i32) {
        let step = self.playlist.as_ref().map_or(0, Playlist::channel_step);
        osd_drift_offset(step)
    }

    /// 1-based channel number for the subtle CRT channel indicator (`CH 01`, `CH 02`, ...).
    pub fn channel_number(&self) -> u64 {
        self.playlist.as_ref().map_or(1, |p| p.channel_step().max(1))
    }

    /// Opacity (`0..=255`) for the subtle bottom corner OSD, gently fading out after `OSD_HOLD` so gameplay shines.
    pub fn osd_alpha(&self, now: Instant) -> u32 {
        match self.phase {
            Phase::Idle | Phase::ZoomOut { .. } => 0,
            Phase::ZoomIn { .. } => {
                let p = self.zoom_progress(now);
                if p < 0.55 {
                    0
                } else {
                    (((p - 0.55) / 0.45).clamp(0.0, 1.0) * 255.0).round() as u32
                }
            }
            Phase::Playing { .. } => {
                if self.fav_osd(now).is_some() {
                    return 255;
                }
                let Some(since) = self.osd_since else {
                    return 0;
                };
                let elapsed = now.saturating_duration_since(since);
                if elapsed < OSD_HOLD {
                    255
                } else if elapsed < OSD_HOLD + OSD_FADE {
                    let t = (elapsed - OSD_HOLD).as_secs_f32() / OSD_FADE.as_secs_f32();
                    ((1.0 - smoothstep(t)) * 255.0).round() as u32
                } else {
                    0
                }
            }
        }
    }

    pub fn fav_osd(&self, now: Instant) -> Option<FavOsd> {
        self.fav_osd.filter(|o| now < o.until)
    }

    /// Records the result of toggling a favourite with X so the calm 1.5 s OSD can display.
    pub fn note_favourite_toggled(&mut self, now: Instant, starred: bool) {
        self.osd_since = Some(now);
        self.fav_osd = Some(FavOsd {
            starred,
            refused: false,
            until: now + FAV_OSD_DURATION,
        });
    }

    /// The favourite asked for with X could not be saved: the banner says so in place of "Added to favourites".
    pub fn note_favourite_refused(&mut self, now: Instant) {
        self.osd_since = Some(now);
        self.fav_osd = Some(FavOsd {
            starred: false,
            refused: true,
            until: now + FAV_REFUSED_DURATION,
        });
    }

    /// Replaces the playlist (typically when entering Pocket TV or when the library/Kids Mode changes).
    pub fn set_playlist(&mut self, playlist: Playlist) {
        self.playlist = Some(playlist);
    }

    /// Clears the cached playlist (for example when entering/leaving Kids Mode or editing the library).
    pub fn invalidate_playlist(&mut self) {
        self.playlist = None;
    }

    /// Smoothstep zoom progress in `[0.0, 1.0]` (`0.0` = on shelf TV glass, `1.0` = full-screen stage).
    pub fn zoom_progress(&self, now: Instant) -> f32 {
        match self.phase {
            Phase::Idle => 0.0,
            Phase::Playing { .. } => 1.0,
            Phase::ZoomIn { started, instant_motion } => {
                if instant_motion {
                    1.0
                } else {
                    let t = now.saturating_duration_since(started).as_secs_f32() / ZOOM_IN_DURATION.as_secs_f32();
                    smoothstep(t)
                }
            }
            Phase::ZoomOut { started, instant_motion } => {
                if instant_motion {
                    0.0
                } else {
                    let t = now.saturating_duration_since(started).as_secs_f32() / ZOOM_OUT_DURATION.as_secs_f32();
                    smoothstep(1.0 - t)
                }
            }
        }
    }

    /// Whether the channel-switch CRT static crossfade is currently active (`0.0..=1.0`, `None` when settled).
    pub fn static_crossfade(&self, now: Instant) -> Option<f32> {
        let Phase::Playing { switch_static_since: Some(since), .. } = self.phase else {
            return None;
        };
        let elapsed = now.saturating_duration_since(since);
        if elapsed >= STATIC_CROSSFADE_DURATION {
            None
        } else {
            Some(1.0 - elapsed.as_secs_f32() / STATIC_CROSSFADE_DURATION.as_secs_f32())
        }
    }

    /// Whether the current slideshow slot has passed the 8-second Title-to-Snap swap point.
    pub fn slideshow_past_title(&self, now: Instant) -> bool {
        match self.phase {
            Phase::Playing { channel_started, .. } => now.saturating_duration_since(channel_started) >= SLIDESHOW_SWAP_AT,
            _ => false,
        }
    }

    /// Smooth Title-to-Snap crossfade progress (`0.0` = Title, `1.0` = Snap) around `SLIDESHOW_SWAP_AT`.
    pub fn slideshow_swap_alpha(&self, now: Instant) -> f32 {
        match self.phase {
            Phase::Playing { channel_started, .. } => {
                let elapsed = now.saturating_duration_since(channel_started);
                if elapsed < SLIDESHOW_SWAP_AT {
                    0.0
                } else if elapsed >= SLIDESHOW_SWAP_AT + SLIDESHOW_FADE_DURATION {
                    1.0
                } else {
                    let t = (elapsed - SLIDESHOW_SWAP_AT).as_secs_f32() / SLIDESHOW_FADE_DURATION.as_secs_f32();
                    smoothstep(t)
                }
            }
            _ => 0.0,
        }
    }

    /// Single source of truth for `sleep::Ctx::screensaver_hold` (Linux/Brick) and `Awake.begin/end` (Android).
    ///
    /// True ONLY when:
    /// 1. Pocket TV is active (`ZoomIn` or `Playing`, never `Idle` or `ZoomOut`).
    /// 2. Battery is at or above `MIN_BATTERY_PERCENT` (20 %).
    /// 3. Session runtime is strictly within `config.max_run(charging)` (default 10 min on battery, 30 min on charger).
    pub fn active_and_within_budget(&self, now: Instant, charging: bool, battery_percent: Option<u8>) -> bool {
        if !self.is_active() {
            return false;
        }
        if battery_percent.is_some_and(|p| p < MIN_BATTERY_PERCENT) {
            return false;
        }
        let Some(started) = self.session_started else {
            return false;
        };
        now.saturating_duration_since(started) < self.config.max_run(charging)
    }

    /// Returns `true` when `tick(now, place, ...)` is about to enter Pocket TV from `Idle` and needs candidates.
    pub fn will_enter(&self, now: Instant, place: Place) -> bool {
        matches!(self.phase, Phase::Idle)
            && !self.budget_exhausted_until_input
            && place.eligible(&self.config)
            && now >= self.last_activity + self.config.delay()
    }

    /// Resets the idle timer on any real user activity and clears any budget-exhausted latch.
    pub fn note_activity(&mut self, now: Instant) {
        self.last_activity = now;
        self.budget_exhausted_until_input = false;
    }

    /// Immediately stops Pocket TV (no zoom-out animation) and releases `screensaver_hold`.
    /// Called on power key, lid close, swivel close, low battery, budget expiry, or leaving the shelf.
    pub fn abort(&mut self, now: Instant, reason: StopReason) {
        self.phase = Phase::Idle;
        self.session_started = None;
        self.preview = false;
        self.osd_since = None;
        self.fav_osd = None;
        self.last_stop = Some(reason);
        match reason {
            StopReason::BudgetExpired => {
                // Keep the latch armed until real user activity so Pocket TV cannot immediately re-enter
                // before auto-sleep turns the screen off (or when screen_off is set to Never).
                self.budget_exhausted_until_input = true;
            }
            _ => {
                self.last_activity = now;
            }
        }
    }

    /// Handles a pad or touch event.
    ///
    /// Action mapping while active (`ZoomIn` or `Playing`):
    /// - `Power`: immediately aborts Pocket TV and returns `Outcome::PassToSleep` so sleep acts without delay.
    /// - `confirm` (`A`): immediately launches the currently shown game (`Outcome::Launch`).
    /// - `Button::North` (`X`): toggles favourite without exiting Pocket TV (`Outcome::ToggleFavourite`).
    /// - `Right` / `R1`: immediately jumps to the next game and resets the 20 s channel timer.
    /// - `Left` / `L1`: immediately steps back in the 16-entry channel history.
    /// - `cancel` (`B`) or any other button / Touch: zooms cleanly back to the shelf (`Outcome::Dismissed`),
    ///   swallowing the release and repeats so nothing underneath activates.
    pub fn on_input(
        &mut self,
        now: Instant,
        input: Input,
        confirm: Button,
        _cancel: Button,
        reduced_motion: bool,
    ) -> Outcome {
        // First, check if this event finishes or repeats an already-swallowed gesture.
        match (self.swallow, input) {
            (Some(Swallow::Touch), Input::Touch(phase)) => {
                if phase == crate::touch::Phase::Up {
                    self.swallow = None;
                }
                self.note_activity(now);
                return Outcome::Swallowed;
            }
            (Some(Swallow::Button(b)), Input::Release(r)) if b == r => {
                self.swallow = None;
                self.note_activity(now);
                return Outcome::Swallowed;
            }
            (Some(Swallow::Button(b)), Input::Press(p)) if b == p => {
                self.note_activity(now);
                return Outcome::Swallowed;
            }
            _ => {}
        }

        // Power button always wins immediately and passes straight to Sleep.
        if matches!(input, Input::Press(Button::Power) | Input::Release(Button::Power)) {
            if self.is_visible() {
                self.abort(now, StopReason::PowerOrLid);
                return Outcome::PassToSleep;
            }
            return Outcome::PassThrough;
        }

        match self.phase {
            Phase::Idle => {
                if matches!(input, Input::Press(_) | Input::Touch(_)) {
                    self.note_activity(now);
                }
                Outcome::PassThrough
            }
            Phase::ZoomOut { .. } => {
                // Any fresh press interrupts ZoomOut immediately so the shelf feels instant.
                if matches!(input, Input::Press(_) | Input::Touch(crate::touch::Phase::Down)) {
                    self.phase = Phase::Idle;
                    self.note_activity(now);
                }
                Outcome::PassThrough
            }
            Phase::ZoomIn { .. } | Phase::Playing { .. } => match input {
                Input::Release(_) => Outcome::Swallowed,
                Input::Touch(phase) => {
                    self.dismiss(now, reduced_motion);
                    if phase != crate::touch::Phase::Up {
                        self.swallow = Some(Swallow::Touch);
                    }
                    Outcome::Dismissed
                }
                Input::Press(b) if b == confirm => {
                    self.swallow = Some(Swallow::Button(b));
                    let entry = self.current_game().cloned();
                    self.phase = Phase::Idle;
                    self.session_started = None;
                    self.preview = false;
                    self.osd_since = None;
                    self.fav_osd = None;
                    self.note_activity(now);
                    match entry {
                        Some(game) => Outcome::Launch(game),
                        None => Outcome::Dismissed,
                    }
                }
                Input::Press(Button::North) => {
                    self.swallow = Some(Swallow::Button(Button::North));
                    match self.current_game().cloned() {
                        Some(game) => Outcome::ToggleFavourite(game),
                        None => Outcome::Swallowed,
                    }
                }
                Input::Press(b @ (Button::Right | Button::R1)) => {
                    self.swallow = Some(Swallow::Button(b));
                    if let Some(next) = self.playlist.as_mut().and_then(Playlist::next_game) {
                        self.osd_since = Some(now);
                        self.phase = Phase::Playing {
                            channel_started: now,
                            switch_static_since: Some(now),
                        };
                        Outcome::ChannelChanged(next)
                    } else {
                        Outcome::Swallowed
                    }
                }
                Input::Press(b @ (Button::Left | Button::L1)) => {
                    self.swallow = Some(Swallow::Button(b));
                    if let Some(prev) = self.playlist.as_mut().and_then(Playlist::prev_game) {
                        self.osd_since = Some(now);
                        self.phase = Phase::Playing {
                            channel_started: now,
                            switch_static_since: Some(now),
                        };
                        Outcome::ChannelChanged(prev)
                    } else {
                        Outcome::Swallowed
                    }
                }
                Input::Press(b) => {
                    self.dismiss(now, reduced_motion);
                    self.swallow = Some(Swallow::Button(b));
                    Outcome::Dismissed
                }
            },
        }
    }

    fn dismiss(&mut self, now: Instant, reduced_motion: bool) {
        self.session_started = None;
        self.preview = false;
        self.osd_since = None;
        self.fav_osd = None;
        self.note_activity(now);
        self.phase = if reduced_motion {
            Phase::Idle
        } else {
            Phase::ZoomOut {
                started: now,
                instant_motion: false,
            }
        };
    }

    /// Advances idle, zoom, channel rotation, low-battery, and wake-budget timers.
    ///
    /// Call `pocket_tv.tick(...)` BEFORE `sleep.tick(...)` so `screensaver_hold` is updated
    /// atomically at the exact `enter_after == screen_off` boundary and released immediately on budget expiry.
    pub fn tick<F>(&mut self, now: Instant, place: Place, build_playlist: F) -> Tick
    where
        F: FnOnce() -> Playlist,
    {
        if self.fav_osd.is_some_and(|o| now >= o.until) {
            self.fav_osd = None;
        }

        // Low-battery guard always wins immediately (< 20 %).
        if !place.battery_ok() {
            if self.is_visible() {
                self.abort(now, StopReason::LowBattery);
                return Tick::Stopped(StopReason::LowBattery);
            }
            self.last_activity = now;
            return Tick::Idle;
        }

        // Handle ZoomOut cleanly even if eligibility changed.
        if let Phase::ZoomOut { started, instant_motion } = self.phase {
            if instant_motion || now.saturating_duration_since(started) >= ZOOM_OUT_DURATION {
                self.phase = Phase::Idle;
                self.last_activity = now;
                return Tick::Exited;
            }
            return Tick::Redraw { next: now + ANIM_FRAME };
        }

        let allowed = if self.preview {
            place.battery_ok() && place.free_shelf && place.has_games
        } else {
            place.eligible(&self.config)
        };
        if !allowed {
            self.last_activity = now;
            if self.is_visible() {
                self.abort(now, StopReason::Ineligible);
                return Tick::Stopped(StopReason::Ineligible);
            }
            return Tick::Idle;
        }

        // Active phases (`ZoomIn` or `Playing`): enforce capped wake budget first!
        if self.is_active() {
            let max_run = self.config.max_run(place.charging);
            let started = self.session_started.unwrap_or(now);
            let budget_at = started + max_run;
            if now >= budget_at {
                self.abort(now, StopReason::BudgetExpired);
                return Tick::Stopped(StopReason::BudgetExpired);
            }

            match self.phase {
                Phase::ZoomIn { started: z_start, instant_motion } => {
                    if instant_motion || now.saturating_duration_since(z_start) >= ZOOM_IN_DURATION {
                        self.osd_since = Some(now);
                        self.phase = Phase::Playing {
                            channel_started: now,
                            switch_static_since: None,
                        };
                        let next = self.next_playing_deadline(now, budget_at);
                        return Tick::Redraw { next };
                    }
                    return Tick::Redraw {
                        next: (now + ANIM_FRAME).min(budget_at),
                    };
                }
                Phase::Playing { channel_started, switch_static_since } => {
                    let interval = self.config.interval();
                    if now.saturating_duration_since(channel_started) >= interval {
                        if let Some(pl) = self.playlist.as_mut() {
                            pl.next_game();
                        }
                        self.osd_since = Some(now);
                        self.phase = Phase::Playing {
                            channel_started: now,
                            switch_static_since: Some(now),
                        };
                        let next = self.next_playing_deadline(now, budget_at);
                        return Tick::ChannelChanged { next };
                    }
                    if let Some(since) = switch_static_since {
                        if now.saturating_duration_since(since) >= STATIC_CROSSFADE_DURATION {
                            self.phase = Phase::Playing {
                                channel_started,
                                switch_static_since: None,
                            };
                            let next = self.next_playing_deadline(now, budget_at);
                            return Tick::Redraw { next };
                        }
                        return Tick::Redraw {
                            next: (now + ANIM_FRAME).min(budget_at),
                        };
                    }
                    // Smooth OSD fade-out window (4.5 s .. 5.5 s) and Title->Snap crossfade window (8.0 s .. 8.36 s).
                    let osd_fading = self.osd_since.is_some_and(|s| {
                        let e = now.saturating_duration_since(s);
                        e >= OSD_HOLD && e < OSD_HOLD + OSD_FADE
                    });
                    let swap_fading = {
                        let e = now.saturating_duration_since(channel_started);
                        e >= SLIDESHOW_SWAP_AT && e < SLIDESHOW_SWAP_AT + SLIDESHOW_FADE_DURATION
                    };
                    if osd_fading || swap_fading {
                        return Tick::Redraw {
                            next: (now + ANIM_FRAME).min(budget_at),
                        };
                    }
                    let next = self.next_playing_deadline(now, budget_at);
                    return Tick::WaitUntil(next);
                }
                Phase::Idle | Phase::ZoomOut { .. } => {}
            }
        }

        // Idle phase: do not re-enter after budget exhaustion until real user input arrives.
        if self.budget_exhausted_until_input {
            return Tick::Idle;
        }

        let enter_at = self.last_activity + self.config.delay();
        if now >= enter_at {
            self.playlist = Some(build_playlist());
            if self.playlist.as_ref().is_none_or(Playlist::is_empty) {
                self.last_activity = now;
                return Tick::Idle;
            }
            if let Some(pl) = self.playlist.as_mut() {
                pl.next_game();
            }
            self.preview = false;
            self.session_started = Some(now);
            self.osd_since = Some(now);
            self.last_stop = None;
            let budget_at = now + self.config.max_run(place.charging);
            if place.reduced_motion {
                self.phase = Phase::Playing {
                    channel_started: now,
                    switch_static_since: None,
                };
                let next = self.next_playing_deadline(now, budget_at);
                Tick::Entered { next }
            } else {
                self.phase = Phase::ZoomIn {
                    started: now,
                    instant_motion: false,
                };
                Tick::Entered {
                    next: (now + ANIM_FRAME).min(budget_at),
                }
            }
        } else {
            Tick::WaitUntil(enter_at)
        }
    }

    fn next_playing_deadline(&self, now: Instant, budget_at: Instant) -> Instant {
        let mut next = budget_at;
        if let Phase::Playing { channel_started, switch_static_since } = self.phase {
            next = next.min(channel_started + self.config.interval());
            let swap_at = channel_started + SLIDESHOW_SWAP_AT;
            let swap_end = swap_at + SLIDESHOW_FADE_DURATION;
            if now < swap_at {
                next = next.min(swap_at);
            } else if now < swap_end {
                next = next.min(now + ANIM_FRAME).min(swap_end);
            }
            if let Some(since) = switch_static_since {
                let end = since + STATIC_CROSSFADE_DURATION;
                if now < end {
                    next = next.min(now + ANIM_FRAME).min(end);
                }
            }
        }
        if let Some(since) = self.osd_since {
            let fade_start = since + OSD_HOLD;
            let fade_end = fade_start + OSD_FADE;
            if now < fade_start {
                next = next.min(fade_start);
            } else if now < fade_end {
                next = next.min(now + ANIM_FRAME).min(fade_end);
            }
        }
        if let Some(osd) = self.fav_osd {
            if now < osd.until {
                next = next.min(osd.until);
            }
        }
        next
    }
}

/// Balanced Android `Awake.begin()` / `Awake.end()` lease tied strictly to `active_and_within_budget`.
/// Guarantees exact 1:1 pairing and releases on drop so `FLAG_KEEP_SCREEN_ON` can never leak.
pub struct AwakeLease {
    held: bool,
}

impl Default for AwakeLease {
    fn default() -> Self {
        Self::new()
    }
}

impl AwakeLease {
    pub const fn new() -> Self {
        Self { held: false }
    }

    pub const fn is_held(&self) -> bool {
        self.held
    }

    /// Synchronizes the lease using explicit `acquire` / `release` callbacks (pure and testable on every target).
    pub fn sync_with<A, R>(&mut self, want: bool, acquire: A, release: R)
    where
        A: FnOnce() -> bool,
        R: FnOnce(),
    {
        if want && !self.held {
            if acquire() {
                self.held = true;
            }
        } else if !want && self.held {
            release();
            self.held = false;
        }
    }

    /// Synchronizes with Android's `PocketBase.awakeHold("on" | "off")` (`Awake.java`). No-op on non-Android targets.
    pub fn sync_platform(&mut self, want: bool) {
        #[cfg(target_os = "android")]
        self.sync_with(
            want,
            || crate::platform::android::strings("awakeHold", &["on"]).is_ok(),
            || {
                let _ = crate::platform::android::strings("awakeHold", &["off"]);
            },
        );
        #[cfg(not(target_os = "android"))]
        let _ = want;
    }
}

impl Drop for AwakeLease {
    fn drop(&mut self) {
        if self.held {
            #[cfg(target_os = "android")]
            let _ = crate::platform::android::strings("awakeHold", &["off"]);
            self.held = false;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const A: Button = Button::East;
    const B: Button = Button::South;
    const X: Button = Button::North;

    fn sample_candidates() -> Vec<Candidate> {
        vec![
            Candidate { system: "gba".into(), name: "Advance Wars".into(), path: PathBuf::from("/roms/gba/aw.gba"), played: true, kid_allowed: true, hidden: false },
            Candidate { system: "gba".into(), name: "Metroid Fusion".into(), path: PathBuf::from("/roms/gba/mf.gba"), played: false, kid_allowed: false, hidden: false },
            Candidate { system: "snes".into(), name: "Chrono Trigger".into(), path: PathBuf::from("/roms/snes/ct.sfc"), played: false, kid_allowed: true, hidden: false },
            Candidate { system: "snes".into(), name: "EarthBound".into(), path: PathBuf::from("/roms/snes/eb.sfc"), played: true, kid_allowed: false, hidden: false },
            Candidate { system: "nes".into(), name: "Kirby's Adventure".into(), path: PathBuf::from("/roms/nes/ka.nes"), played: false, kid_allowed: true, hidden: false },
            Candidate { system: "gb".into(), name: "Hidden Game".into(), path: PathBuf::from("/roms/gb/hid.gb"), played: false, kid_allowed: true, hidden: true },
            Candidate { system: "ports".into(), name: "Celeste".into(), path: PathBuf::from("/roms/ports/celeste.sh"), played: false, kid_allowed: true, hidden: false },
            Candidate { system: "android".into(), name: "Android App".into(), path: PathBuf::from("/roms/android/app.app"), played: false, kid_allowed: true, hidden: false },
        ]
    }

    fn place_battery(pct: u8) -> Place {
        Place {
            charging: false,
            battery_percent: Some(pct),
            free_shelf: true,
            has_games: true,
            reduced_motion: false,
        }
    }

    fn place_charging(pct: u8) -> Place {
        Place {
            charging: true,
            battery_percent: Some(pct),
            free_shelf: true,
            has_games: true,
            reduced_motion: false,
        }
    }

    #[test]
    fn idle_trigger_zoom_in_and_20s_channel_rotation() {
        let t0 = Instant::now();
        let cfg = PocketTvConfig {
            mode: Mode::Always,
            delay_secs: 120,
            interval_secs: 20,
            ..PocketTvConfig::default()
        };
        let mut tv = PocketTv::new(cfg, t0);
        let cands = sample_candidates();
        let p = place_battery(80);

        // Before 120 s: still Idle, waiting until t0 + 120 s.
        let r = tv.tick(t0 + Duration::from_secs(119), p, || Playlist::build(&cands, false, cfg.pool, 42));
        assert_eq!(r, Tick::WaitUntil(t0 + Duration::from_secs(120)));
        assert!(!tv.is_active());
        assert!(!tv.active_and_within_budget(t0 + Duration::from_secs(119), false, Some(80)));

        // At 120 s: enters ZoomIn and holds wake budget.
        let t_enter = t0 + Duration::from_secs(120);
        let r = tv.tick(t_enter, p, || Playlist::build(&cands, false, cfg.pool, 42));
        assert!(matches!(r, Tick::Entered { .. }));
        assert!(matches!(tv.phase(), Phase::ZoomIn { .. }));
        assert!(tv.active_and_within_budget(t_enter, false, Some(80)));
        let first = tv.current_game().expect("initial game picked").clone();

        // Mid-zoom progress is strictly between 0 and 1, rect grows smoothly toward full screen.
        let mid_p = tv.zoom_progress(t_enter + Duration::from_millis(180));
        assert!(mid_p > 0.45 && mid_p < 0.55, "smoothstep midpoint ~0.5, got {mid_p}");
        let glass = (900, 120, 200, 150);
        let mid_rect = zoom_rect(glass, (1920, 1080), mid_p);
        assert!(mid_rect.2 > glass.2 && mid_rect.2 < 1920);
        assert!(mid_rect.3 > glass.3 && mid_rect.3 < 1080);

        // After 360 ms: settles into Playing at progress 1.0.
        let t_play = t_enter + ZOOM_IN_DURATION;
        let r = tv.tick(t_play, p, || Playlist::build(&cands, false, cfg.pool, 42));
        assert!(matches!(r, Tick::Redraw { .. }));
        assert!(matches!(tv.phase(), Phase::Playing { .. }));
        assert_eq!(tv.zoom_progress(t_play), 1.0);
        assert_eq!(zoom_rect(glass, (1920, 1080), 1.0), (0, 0, 1920, 1080));

        // After 20 s: rotates automatically to a different game with CRT static crossfade.
        let t_rot = t_play + Duration::from_secs(20);
        let r = tv.tick(t_rot, p, || Playlist::build(&cands, false, cfg.pool, 42));
        assert!(matches!(r, Tick::ChannelChanged { .. }));
        let second = tv.current_game().unwrap().clone();
        assert_ne!(second.path, first.path, "rotation must advance to another game");
        assert!(tv.static_crossfade(t_rot + Duration::from_millis(50)).is_some());
        assert!(tv.static_crossfade(t_rot + STATIC_CROSSFADE_DURATION).is_none());
    }

    #[test]
    fn battery_wake_budget_cap_stops_pocket_tv_and_prevents_reentry_until_input() {
        let t0 = Instant::now();
        let cfg = PocketTvConfig {
            mode: Mode::Always,
            delay_secs: 120,
            battery_cap_mins: 10,
            ..PocketTvConfig::default()
        };
        let mut tv = PocketTv::new(cfg, t0);
        let cands = sample_candidates();
        let p = place_battery(75);

        let t_enter = t0 + Duration::from_secs(120);
        assert!(matches!(tv.tick(t_enter, p, || Playlist::build(&cands, false, cfg.pool, 7)), Tick::Entered { .. }));
        assert!(tv.active_and_within_budget(t_enter + Duration::from_secs(599), false, Some(75)));

        // Exactly at 10 min on battery: budget expires, screensaver_hold drops immediately!
        let t_cap = t_enter + Duration::from_secs(600);
        assert!(!tv.active_and_within_budget(t_cap, false, Some(75)));
        let r = tv.tick(t_cap, p, || Playlist::build(&cands, false, cfg.pool, 7));
        assert_eq!(r, Tick::Stopped(StopReason::BudgetExpired));
        assert!(!tv.is_active());
        assert!(!tv.active_and_within_budget(t_cap, false, Some(75)));

        // Even 5 minutes later with no input, Pocket TV MUST stay idle (no infinite re-entry loop).
        let r2 = tv.tick(t_cap + Duration::from_secs(300), p, || Playlist::build(&cands, false, cfg.pool, 7));
        assert_eq!(r2, Tick::Idle);
        assert!(!tv.is_active());

        // Real user activity clears the latch and restarts the normal 120 s countdown.
        let t_input = t_cap + Duration::from_secs(310);
        tv.note_activity(t_input);
        let r3 = tv.tick(t_input + Duration::from_secs(119), p, || Playlist::build(&cands, false, cfg.pool, 7));
        assert_eq!(r3, Tick::WaitUntil(t_input + Duration::from_secs(120)));
        let r4 = tv.tick(t_input + Duration::from_secs(120), p, || Playlist::build(&cands, false, cfg.pool, 7));
        assert!(matches!(r4, Tick::Entered { .. }));
    }

    #[test]
    fn unplugging_after_12_min_on_charger_enforces_10_min_battery_cap_immediately() {
        let t0 = Instant::now();
        let cfg = PocketTvConfig {
            mode: Mode::Always,
            delay_secs: 120,
            battery_cap_mins: 10,
            ..PocketTvConfig::default()
        };
        let mut tv = PocketTv::new(cfg, t0);
        let cands = sample_candidates();

        let t_enter = t0 + Duration::from_secs(120);
        tv.tick(t_enter, place_charging(80), || Playlist::build(&cands, false, cfg.pool, 1));
        // 12 minutes in on charger: still within 30 min charging cap.
        let t_12m = t_enter + Duration::from_secs(12 * 60);
        assert!(tv.active_and_within_budget(t_12m, true, Some(80)));
        // Unplugged at 12 minutes: exceeds 10 min battery cap -> stops immediately!
        assert!(!tv.active_and_within_budget(t_12m, false, Some(80)));
        let r = tv.tick(t_12m, place_battery(80), || Playlist::build(&cands, false, cfg.pool, 1));
        assert_eq!(r, Tick::Stopped(StopReason::BudgetExpired));
    }

    #[test]
    fn low_battery_below_20_percent_blocks_entry_and_aborts_active_session() {
        let t0 = Instant::now();
        let cfg = PocketTvConfig {
            mode: Mode::Always,
            delay_secs: 120,
            ..PocketTvConfig::default()
        };
        let mut tv = PocketTv::new(cfg, t0);
        let cands = sample_candidates();

        // At 19 %: never enters Pocket TV.
        let r = tv.tick(t0 + Duration::from_secs(120), place_battery(19), || Playlist::build(&cands, false, cfg.pool, 9));
        assert_eq!(r, Tick::Idle);
        assert!(!tv.is_active());

        // At 20 %: allowed to enter.
        let t_enter = t0 + Duration::from_secs(240);
        let r = tv.tick(t_enter, place_battery(20), || Playlist::build(&cands, false, cfg.pool, 9));
        assert!(matches!(r, Tick::Entered { .. }));
        assert!(tv.active_and_within_budget(t_enter, false, Some(20)));

        // Drops to 19 %: immediately aborts and drops screensaver_hold.
        let t_drop = t_enter + Duration::from_secs(5);
        assert!(!tv.active_and_within_budget(t_drop, false, Some(19)));
        let r = tv.tick(t_drop, place_battery(19), || Playlist::build(&cands, false, cfg.pool, 9));
        assert_eq!(r, Tick::Stopped(StopReason::LowBattery));
        assert!(!tv.is_active());
    }

    #[test]
    fn kids_mode_strictly_filters_playlist_even_with_unplayed_fallback() {
        let mut cands = sample_candidates();
        // Mark all kid-allowed games as played, leaving only an adult game unplayed.
        for c in &mut cands {
            if c.kid_allowed {
                c.played = true;
            }
        }
        let mut pl = Playlist::build(&cands, true, Pool::Unplayed, 123);
        assert!(pl.used_unplayed_fallback(), "all kid games were played, so fallback applies within kid games");
        assert_eq!(pl.len(), 3, "only the 3 visible non-excluded kid-allowed games");
        for _ in 0..20 {
            let g = pl.next_game().unwrap();
            let orig = cands.iter().find(|c| c.path == g.path).unwrap();
            assert!(orig.kid_allowed, "adult game leaked into Kids Mode playlist: {:?}", orig.name);
            assert!(!orig.hidden, "hidden game leaked into playlist");
            assert!(!is_excluded_system(&orig.system), "excluded system leaked into playlist");
        }
    }

    #[test]
    fn unplayed_only_filter_selects_only_unplayed_and_falls_back_when_all_played() {
        let cands = sample_candidates();
        let mut pl = Playlist::build(&cands, false, Pool::Unplayed, 55);
        assert!(!pl.used_unplayed_fallback());
        assert_eq!(pl.len(), 3, "only the 3 unplayed non-hidden non-excluded games");
        for _ in 0..12 {
            let g = pl.next_game().unwrap();
            let orig = cands.iter().find(|c| c.path == g.path).unwrap();
            assert!(!orig.played, "played game {} leaked into unplayed pool", orig.name);
        }

        // Now mark every game played -> graceful fallback to full visible pool.
        let played_all: Vec<Candidate> = cands.into_iter().map(|mut c| { c.played = true; c }).collect();
        let pl_fb = Playlist::build(&played_all, false, Pool::Unplayed, 55);
        assert!(pl_fb.used_unplayed_fallback());
        assert_eq!(pl_fb.len(), 5, "all 5 visible non-excluded games");
    }

    #[test]
    fn picker_never_repeats_back_to_back_across_many_cycles_and_history_navigates() {
        let cands = sample_candidates();
        let mut pl = Playlist::build(&cands, false, Pool::All, 999);
        assert_eq!(pl.len(), 5);
        let mut seen = Vec::new();
        for _ in 0..40 {
            let next = pl.next_game().unwrap();
            if let Some(prev) = seen.last() {
                assert_ne!(next.path, *prev, "direct back-to-back repeat detected across rotation/wraparound");
            }
            seen.push(next.path);
        }
        // Left/L1 steps back through history, Right/R1 walks forward identically.
        let cur = pl.current().unwrap().clone();
        let back1 = pl.prev_game().unwrap();
        let back2 = pl.prev_game().unwrap();
        assert_ne!(back1.path, cur.path);
        assert_ne!(back2.path, back1.path);
        assert_eq!(pl.next_game().unwrap().path, back1.path);
        assert_eq!(pl.next_game().unwrap().path, cur.path);
    }

    #[test]
    fn actions_a_x_right_left_b_and_power_behave_as_specified() {
        let t0 = Instant::now();
        let cfg = PocketTvConfig { mode: Mode::Always, delay_secs: 60, ..PocketTvConfig::default() };
        let mut tv = PocketTv::new(cfg, t0);
        let cands = sample_candidates();
        let p = place_battery(90);

        let t_enter = t0 + Duration::from_secs(60);
        tv.tick(t_enter, p, || Playlist::build(&cands, false, cfg.pool, 11));
        let g1 = tv.current_game().unwrap().clone();

        // X toggles favourite WITHOUT exiting Pocket TV, release is swallowed.
        assert_eq!(tv.on_input(t_enter, Input::Press(X), A, B, false), Outcome::ToggleFavourite(g1.clone()));
        assert!(tv.is_active());
        tv.note_favourite_toggled(t_enter, true);
        assert_eq!(tv.fav_osd(t_enter + Duration::from_millis(500)).unwrap().label(), OSD_FAV_ADDED);
        assert!(tv.fav_osd(t_enter + FAV_OSD_DURATION).is_none());
        // One the card refused says so, never "Added".
        tv.note_favourite_refused(t_enter);
        assert_eq!(tv.fav_osd(t_enter).unwrap().label(), "Could not save: is the SD card full?");
        assert_eq!(tv.on_input(t_enter, Input::Release(X), A, B, false), Outcome::Swallowed);

        // Right jumps immediately to next game and keeps Pocket TV active.
        let Outcome::ChannelChanged(g2) = tv.on_input(t_enter + Duration::from_secs(1), Input::Press(Button::Right), A, B, false) else {
            panic!("Right must switch channel immediately");
        };
        assert_ne!(g2.path, g1.path);
        assert!(tv.is_active());
        assert_eq!(tv.on_input(t_enter + Duration::from_secs(1), Input::Release(Button::Right), A, B, false), Outcome::Swallowed);

        // Left jumps back to g1.
        assert_eq!(
            tv.on_input(t_enter + Duration::from_secs(2), Input::Press(Button::Left), A, B, false),
            Outcome::ChannelChanged(g1.clone())
        );
        assert_eq!(tv.on_input(t_enter + Duration::from_secs(2), Input::Release(Button::Left), A, B, false), Outcome::Swallowed);

        // A immediately launches current game and swallows its release.
        assert_eq!(
            tv.on_input(t_enter + Duration::from_secs(3), Input::Press(A), A, B, false),
            Outcome::Launch(g1.clone())
        );
        assert!(!tv.is_active());
        assert_eq!(tv.on_input(t_enter + Duration::from_secs(3), Input::Release(A), A, B, false), Outcome::Swallowed);

        // Re-enter and test B -> ZoomOut + swallow.
        let t_re = t_enter + Duration::from_secs(63);
        tv.tick(t_re, p, || Playlist::build(&cands, false, cfg.pool, 11));
        assert!(tv.is_active());
        assert_eq!(tv.on_input(t_re, Input::Press(B), A, B, false), Outcome::Dismissed);
        assert!(matches!(tv.phase(), Phase::ZoomOut { .. }));
        assert!(!tv.active_and_within_budget(t_re, false, Some(90)), "ZoomOut immediately drops screensaver_hold");
        assert_eq!(tv.on_input(t_re, Input::Release(B), A, B, false), Outcome::Swallowed);
        assert_eq!(tv.tick(t_re + ZOOM_OUT_DURATION, p, || Playlist::build(&cands, false, cfg.pool, 11)), Tick::Exited);
        assert_eq!(tv.phase(), Phase::Idle);

        // Re-enter and test Power -> immediate abort + PassToSleep (never swallowed!).
        let t_re2 = t_re + ZOOM_OUT_DURATION + Duration::from_secs(60);
        tv.tick(t_re2, p, || Playlist::build(&cands, false, cfg.pool, 11));
        assert!(tv.is_active());
        assert_eq!(tv.on_input(t_re2, Input::Press(Button::Power), A, B, false), Outcome::PassToSleep);
        assert_eq!(tv.phase(), Phase::Idle);
        assert_eq!(tv.last_stop(), Some(StopReason::PowerOrLid));
        assert!(!tv.active_and_within_budget(t_re2, false, Some(90)));
    }

    #[test]
    fn settings_config_roundtrip_and_lenient_backward_compat() {
        // Default config omits all non-default fields cleanly and is_default() == true.
        let def = PocketTvConfig::default();
        assert!(def.is_default());
        assert!(!def.is_enabled());
        assert_eq!(def.delay_secs, 120);
        assert_eq!(def.pool, Pool::All);
        assert_eq!(def.interval_secs, 20);
        assert_eq!(def.battery_cap_mins, 10);
        assert!(def.live_demos);

        // Full custom config round-trips cleanly.
        let custom = PocketTvConfig {
            mode: Mode::Always,
            delay_secs: 300,
            pool: Pool::Unplayed,
            interval_secs: 30,
            battery_cap_mins: 15,
            live_demos: false,
        };
        assert!(!custom.is_default());
        let json = serde_json::to_string(&custom).unwrap();
        let back: PocketTvConfig = serde_json::from_str(&json).unwrap();
        assert_eq!(back, custom);

        // Unknown / future / malformed values fall back leniently without breaking other fields.
        let future: PocketTvConfig = serde_json::from_str(
            r#"{"mode":"quantum","delay_secs":0,"pool":"unplayed","interval_secs":9999,"battery_cap_mins":"bad","live_demos":false}"#,
        )
        .unwrap();
        assert_eq!(future.mode, Mode::Off);
        assert_eq!(future.delay_secs, DEFAULT_DELAY_SECS);
        assert_eq!(future.pool, Pool::Unplayed);
        assert_eq!(future.interval_secs, DEFAULT_INTERVAL_SECS);
        assert_eq!(future.battery_cap_mins, DEFAULT_BATTERY_CAP_MINS);
        assert!(!future.live_demos);
    }

    #[test]
    fn awake_lease_pairs_acquire_and_release_exactly_once() {
        let mut lease = AwakeLease::new();
        let (mut begins, mut ends) = (0u32, 0u32);

        lease.sync_with(false, || { begins += 1; true }, || ends += 1);
        assert_eq!((begins, ends, lease.is_held()), (0, 0, false));

        lease.sync_with(true, || { begins += 1; true }, || ends += 1);
        lease.sync_with(true, || { begins += 1; true }, || ends += 1);
        assert_eq!((begins, ends, lease.is_held()), (1, 0, true));

        lease.sync_with(false, || { begins += 1; true }, || ends += 1);
        lease.sync_with(false, || { begins += 1; true }, || ends += 1);
        assert_eq!((begins, ends, lease.is_held()), (1, 1, false));
    }

    #[test]
    fn charging_mode_and_live_demo_platform_parity() {
        let cfg = PocketTvConfig { mode: Mode::Charging, ..PocketTvConfig::default() };
        assert!(!place_battery(90).eligible(&cfg));
        assert!(place_charging(90).eligible(&cfg));
        assert!(!place_charging(19).eligible(&cfg), "low battery blocks even on charger until >= 20 %");

        // Live demos: allowed on Linux/Brick when charging or >= 25 % battery, never on Android.
        assert!(cfg.allows_live_demo(false, false, Some(25)));
        assert!(!cfg.allows_live_demo(false, false, Some(24)));
        assert!(cfg.allows_live_demo(false, true, Some(20)));
        assert!(!cfg.allows_live_demo(true, true, Some(100)), "Android uses slideshow-only path");

        // Screen-off shorter than delay: screen-off wins.
        assert!(cfg.screen_off_wins(Some(60)));
        assert!(!cfg.screen_off_wins(Some(120)));
        assert!(!cfg.screen_off_wins(None));
    }

    #[test]
    fn start_now_preview_works_when_mode_off_and_enforces_all_safety_invariants() {
        let t0 = Instant::now();
        let cfg = PocketTvConfig::default(); // Mode::Off
        let mut tv = PocketTv::new(cfg, t0);
        let cands = sample_candidates();

        // Blocked when battery < 20 % even for manual preview.
        assert_eq!(
            tv.start_now(t0, place_battery(19), || Playlist::build(&cands, false, cfg.pool, 3)),
            Err(StartBlocked::LowBattery)
        );
        assert!(!tv.is_active());

        // Blocked when library has no eligible games.
        assert_eq!(
            tv.start_now(t0, Place { has_games: false, ..place_battery(80) }, || Playlist::build(&[], false, cfg.pool, 3)),
            Err(StartBlocked::NoGames)
        );

        // Succeeds when Mode::Off, respects Kids Mode, and holds capped budget.
        let ok = tv.start_now(t0, place_battery(80), || Playlist::build(&cands, true, cfg.pool, 3));
        assert!(ok.is_ok());
        assert!(tv.is_active() && tv.is_preview());
        assert!(tv.active_and_within_budget(t0, false, Some(80)));
        let picked = tv.current_game().unwrap();
        assert!(cands.iter().find(|c| c.path == picked.path).unwrap().kid_allowed);

        // Stays active across ticks while within 10 min battery cap, then stops at cap and does not re-enter.
        let t_mid = t0 + Duration::from_secs(300);
        assert!(!matches!(
            tv.tick(t_mid, place_battery(80), || Playlist::build(&cands, true, cfg.pool, 3)),
            Tick::Stopped(_)
        ));
        let t_cap = t0 + Duration::from_secs(600);
        assert_eq!(
            tv.tick(t_cap, place_battery(80), || Playlist::build(&cands, true, cfg.pool, 3)),
            Tick::Stopped(StopReason::BudgetExpired)
        );
        assert!(!tv.is_active() && !tv.is_preview());

        // After preview ends (or B dismisses), Mode::Off never auto-enters on idle.
        tv.note_activity(t_cap + Duration::from_secs(1));
        assert_eq!(
            tv.tick(t_cap + Duration::from_secs(500), place_battery(80), || Playlist::build(&cands, false, cfg.pool, 3)),
            Tick::Idle
        );
    }

    #[test]
    fn osd_fades_out_gently_and_wakes_on_channel_or_favourite() {
        let t0 = Instant::now();
        let cfg = PocketTvConfig { mode: Mode::Always, delay_secs: 60, ..PocketTvConfig::default() };
        let mut tv = PocketTv::new(cfg, t0);
        let cands = sample_candidates();
        let p = Place { reduced_motion: true, ..place_battery(85) };

        let t_enter = t0 + Duration::from_secs(60);
        assert!(matches!(tv.tick(t_enter, p, || Playlist::build(&cands, false, cfg.pool, 12)), Tick::Entered { .. }));
        assert_eq!(tv.osd_alpha(t_enter), 255);
        assert_eq!(tv.osd_alpha(t_enter + Duration::from_secs(4)), 255);

        let mid = tv.osd_alpha(t_enter + OSD_HOLD + OSD_FADE / 2);
        assert!(mid > 60 && mid < 200, "OSD should smoothly fade around midpoint, got {mid}");
        assert_eq!(tv.osd_alpha(t_enter + OSD_HOLD + OSD_FADE), 0, "OSD fades completely so gameplay shines");

        // Pressing X wakes the OSD back to full visibility.
        let t_fav = t_enter + Duration::from_secs(7);
        tv.note_favourite_toggled(t_fav, true);
        assert_eq!(tv.osd_alpha(t_fav), 255);

        // Slideshow Title->Snap crossfade sweeps cleanly around 8 s.
        assert_eq!(tv.slideshow_swap_alpha(t_enter + Duration::from_secs(7)), 0.0);
        let swap_mid = tv.slideshow_swap_alpha(t_enter + SLIDESHOW_SWAP_AT + SLIDESHOW_FADE_DURATION / 2);
        assert!(swap_mid > 0.3 && swap_mid < 0.7, "got {swap_mid}");
        assert_eq!(tv.slideshow_swap_alpha(t_enter + SLIDESHOW_SWAP_AT + SLIDESHOW_FADE_DURATION), 1.0);
    }

    #[test]
    fn slideshow_loader_prefers_title_plus_snap_and_caps_ram_and_dimensions() {
        let dir = crate::testutil::TestDir::new("pocket-tv-slideshow");
        let rom = dir.join("roms/snes/Chrono Trigger.sfc");
        std::fs::create_dir_all(rom.parent().unwrap()).unwrap();
        std::fs::write(&rom, b"rom").unwrap();

        // Write a tiny valid PNG helper.
        let write_png = |path: &PathBuf, w: u32, h: u32, rgb: [u8; 3]| {
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            let file = std::fs::File::create(path).unwrap();
            let mut enc = png::Encoder::new(file, w, h);
            enc.set_color(png::ColorType::Rgb);
            enc.set_depth(png::BitDepth::Eight);
            let mut writer = enc.write_header().unwrap();
            let mut data = Vec::with_capacity((w * h * 3) as usize);
            for _ in 0..(w * h) {
                data.extend_from_slice(&rgb);
            }
            writer.write_image_data(&data).unwrap();
        };

        let title = crate::game_pictures::path(&dir, crate::game_pictures::Kind::Title, "snes", &rom);
        let snap = crate::game_pictures::path(&dir, crate::game_pictures::Kind::Snap, "snes", &rom);
        write_png(&title, 16, 12, [0x20, 0x40, 0xc0]);
        write_png(&snap, 16, 12, [0xc0, 0x40, 0x20]);

        let mut loader = SlideshowLoader::new(&dir);
        let want = SlideshowWant { system: "snes".into(), rom: rom.clone(), cover: None };
        let media = loader.settle(&want).expect("Title + Snap resolved");
        assert!(media.secondary.is_some(), "both Title and Snap should be loaded for the 8 s crossfade");
        assert_eq!(media.primary.px[0] & 0x00ff_ffff, 0x2040c0);
        assert_eq!(media.secondary.as_ref().unwrap().px[0] & 0x00ff_ffff, 0xc04020);

        // Oversized cover image is bounded to <= MAX_SLIDESHOW_W x MAX_SLIDESHOW_H.
        let big_cover = dir.join("covers/big.png");
        write_png(&big_cover, 1200, 900, [0x44, 0x88, 0x22]);
        let want_big = SlideshowWant {
            system: "psx".into(),
            rom: dir.join("roms/psx/BigGame.chd"),
            cover: Some(big_cover.clone()),
        };
        let big_media = loader.settle(&want_big).expect("cover fallback resolved");
        assert!(big_media.primary.w <= MAX_SLIDESHOW_W && big_media.primary.h <= MAX_SLIDESHOW_H);

        // Cache never exceeds SLIDESHOW_CACHE_CAP even after loading many channels.
        for i in 0..8 {
            let w = SlideshowWant {
                system: "gba".into(),
                rom: dir.join(format!("roms/gba/Game{i}.gba")),
                cover: Some(big_cover.clone()),
            };
            let _ = loader.settle(&w);
        }
        assert!(loader.cached_len() <= SLIDESHOW_CACHE_CAP, "cache grew to {}", loader.cached_len());
    }

    #[test]
    fn paint_stage_renders_crt_bezel_osd_fade_static_and_standby_across_sizes() {
        let mut text = crate::text::Text::new();
        let art = crate::image::Image {
            w: 64,
            h: 48,
            px: vec![0x3a64a8; 64 * 48],
        };
        for (w, h, step) in [(640u32, 480u32, 2u32), (720, 720, 2), (1024, 768, 1), (1280, 720, 1)] {
            for &ts in &[crate::type_scale::TextSize::Normal, crate::type_scale::TextSize::Large] {
                crate::type_scale::set(ts);
                for &style in &[crate::font_style::FontStyle::Barlow, crate::font_style::FontStyle::Retro] {
                    let _guard = crate::font_style::for_this_thread(style, crate::font_style::RetroLetters::Departure);
                    let mut buf_osd = vec![0u32; (w * h) as usize];
                    let mut buf_faded = vec![0u32; (w * h) as usize];
                    let mut buf_standby = vec![0u32; (w * h) as usize];
                    let base = StageSnapshot {
                        system: "snes",
                        system_label: "Super Nintendo",
                        game_title: "Chrono Trigger: Crimson Echoes Extended",
                        is_favourite: true,
                        is_live: false,
                        channel_number: 3,
                        anchor: fallback_anchor((w * step) as i32, (h * step) as i32),
                        zoom: 1.0,
                        osd_alpha: 255,
                        osd_drift: (4, 0),
                        static_alpha: None,
                        static_seed: 1,
                        swap_alpha: 0.0,
                        fav_osd: None,
                        unplayed_fallback: false,
                        live_pic: None,
                        primary_img: Some(&art),
                        secondary_img: None,
                        confirm_key: "A",
                        cancel_key: "B",
                    };
                    {
                        let mut c = if step > 1 {
                            crate::gfx::Canvas::screen(&mut buf_osd, (w, h), step)
                        } else {
                            crate::gfx::Canvas::new(&mut buf_osd, w, h)
                        };
                        paint_stage(&mut c, &mut text, &base);
                    }
                    {
                        let mut c = if step > 1 {
                            crate::gfx::Canvas::screen(&mut buf_faded, (w, h), step)
                        } else {
                            crate::gfx::Canvas::new(&mut buf_faded, w, h)
                        };
                        paint_stage(&mut c, &mut text, &StageSnapshot { osd_alpha: 0, ..base });
                    }
                    {
                        let mut c = if step > 1 {
                            crate::gfx::Canvas::screen(&mut buf_standby, (w, h), step)
                        } else {
                            crate::gfx::Canvas::new(&mut buf_standby, w, h)
                        };
                        paint_stage(&mut c, &mut text, &StageSnapshot { primary_img: None, ..base });
                    }
                    let diff_osd = buf_osd.iter().zip(&buf_faded).filter(|(a, b)| a != b).count();
                    assert!(diff_osd > 200, "{w}x{h} {ts:?} {style:?}: OSD must paint visibly and fade out cleanly (diff={diff_osd})");
                    let diff_art = buf_faded.iter().zip(&buf_standby).filter(|(a, b)| a != b).count();
                    assert!(diff_art > 1000, "{w}x{h} {ts:?} {style:?}: artwork vs standby must differ visibly");
                }
            }
        }
        crate::type_scale::set(crate::type_scale::TextSize::Normal);
    }
}
