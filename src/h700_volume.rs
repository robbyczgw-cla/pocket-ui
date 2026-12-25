//! Speaker gain curve and persisted-mute repair for ROCKNIX 20261001's H616 UCM.
//! All helpers run on one worker. No mixer watchdog: unchanged wishes never overwrite an external ALSA edit.
//! See docs/H700-VOLUME.md for the dB curve, ownership, handover and hardware-test limits.

use std::process::Command;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicU8, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// ROCKNIX's speaker-route DAC gain (0 dB).
pub const SPEAKER_MAX_RAW: u8 = 63;
const LEGACY_SPEAKER_RAW: u8 = 44;

const POLL: Duration = Duration::from_millis(500);
const RAMP_STEP: Duration = Duration::from_millis(20);
const ACTIVE_POLL: Duration = Duration::from_millis(100);
/// Wait before repairing a persistent `HiFi__Headphones__sink` while ALSA `Headphone Jack` reads unplugged, so a
/// transient jack/sink race during real headphone insertion never switches back to the speaker.
const STUCK_HEADPHONES_SETTLE: Duration = Duration::from_secs(1);
/// Minimum interval between automatic speaker-route repair attempts if PipeWire stays stuck.
const STUCK_HEADPHONES_RETRY: Duration = Duration::from_secs(5);
/// Maximum automatic speaker-route repair attempts per stuck episode until route or jack state changes.
const STUCK_HEADPHONES_MAX_ATTEMPTS: u32 = 3;
static REVISION: AtomicU64 = AtomicU64::new(0);
static REPAIR: AtomicU64 = AtomicU64::new(0);
/// Incremented when PipeWire was moved off a stuck internal headphone route back to the speaker (for example after
/// HDMI unplug), distinct from sleep's `REPAIR`.
static ROUTE_REPAIRED: AtomicU64 = AtomicU64::new(0);
/// A game, app or tool runs or is starting: only then may zero volume keep the speaker route clocked (`game_running`).
static GAME: AtomicBool = AtomicBool::new(false);
static WAKE: Mutex<Option<Sender<Message>>> = Mutex::new(None);

/// What the worker last read from the default sink, and when (`last_read_silent`).
static LAST_READ: Mutex<Option<LastRead>> = Mutex::new(None);
/// How long the worker's audible read stands in for the UI sound's own: three of its polls. An older one may be of a
/// sink the player has left since (Bluetooth connected or gone, headphones in) or of a level changed since. A silent
/// read of the codec stands until the next read (`last_read_silent`): a missed menu sound is the safe side.
const READ_FRESH: Duration = Duration::from_millis(1500);
/// Where the worker is (`Status`), for the problem report.
static STATUS: AtomicU8 = AtomicU8::new(Status::NotStarted as u8);
/// The last update kept the zero-volume route clocked (`Session::clocked`), for the problem report.
static CLOCKED: AtomicBool = AtomicBool::new(false);
/// Live audio route last observed by the running worker (0 = none, 1..=6 = `RouteKind`).
static LIVE_ROUTE: AtomicU8 = AtomicU8::new(0);

fn encode_route(route: crate::audio_route::RouteKind) -> u8 {
    match route {
        crate::audio_route::RouteKind::Speaker => 1,
        crate::audio_route::RouteKind::WiredHeadphones => 2,
        crate::audio_route::RouteKind::BluetoothHeadphones => 3,
        crate::audio_route::RouteKind::UsbHeadphones => 4,
        crate::audio_route::RouteKind::ExternalDisplay => 5,
        crate::audio_route::RouteKind::Unknown => 6,
    }
}

fn decode_route(raw: u8) -> Option<crate::audio_route::RouteKind> {
    match raw {
        1 => Some(crate::audio_route::RouteKind::Speaker),
        2 => Some(crate::audio_route::RouteKind::WiredHeadphones),
        3 => Some(crate::audio_route::RouteKind::BluetoothHeadphones),
        4 => Some(crate::audio_route::RouteKind::UsbHeadphones),
        5 => Some(crate::audio_route::RouteKind::ExternalDisplay),
        6 => Some(crate::audio_route::RouteKind::Unknown),
        _ => None,
    }
}

/// Live audio route last observed by the running H700 volume worker (combining PipeWire's default sink and ALSA
/// `Headphone Jack`). `None` when the worker is not running or has not read a route yet.
pub fn live_route() -> Option<crate::audio_route::RouteKind> {
    if !POLLING.load(Ordering::Relaxed) {
        return None;
    }
    decode_route(LIVE_ROUTE.load(Ordering::Relaxed))
}

/// The worker's state as the problem report shows it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Status {
    NotStarted,
    /// The UCM file is not the H616 one this worker knows: it does nothing (`affected_ucm`).
    OtherUcm,
    WaitingForControls,
    Running,
    Ended,
}

impl Status {
    fn from_u8(v: u8) -> Self {
        [Self::NotStarted, Self::OtherUcm, Self::WaitingForControls, Self::Running, Self::Ended].get(v as usize).copied().unwrap_or(Self::NotStarted)
    }
    pub fn text(self) -> &'static str {
        match self {
            Self::NotStarted => "not started (not an H700, or before the first frame)",
            Self::OtherUcm => "off: the codec's UCM file is not the H616 one it knows",
            Self::WaitingForControls => "waiting for the codec's controls",
            Self::Running => "running",
            Self::Ended => "ended",
        }
    }
}

pub fn status() -> Status {
    Status::from_u8(STATUS.load(Ordering::Relaxed))
}

/// The zero-volume route was last kept clocked for a game or an open stream.
pub fn clocked() -> bool {
    CLOCKED.load(Ordering::Relaxed)
}

/// One read of the default sink by the worker.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct LastRead {
    at: Instant,
    /// The codec's own speaker or headphone sink (`Wish::internal`), not Bluetooth, USB or HDMI.
    internal: bool,
    silent: bool,
}

/// Whether the running worker last read the codec's sink as silent (0 % or muted). The UI sound's mute check falls
/// back on it when its own `pactl` gets no answer (`ui_sound::audible_or_last_read`): an unknown answer must not open a
/// stream at 0 %, which would keep the speaker route and its amplifier powered for as long as it is open. A silent read
/// stands until the worker reads again, also through a longer `pactl` outage (the worker's own reads fail then too):
/// a menu sound per D-pad press would otherwise open the codec again and again. An audible read counts only within
/// `READ_FRESH`. `None`, so unknown stays audible as on every other device, when the worker does not run, its audible
/// read is older than that, or the read was of another sink (a Bluetooth, USB or HDMI level says nothing about the
/// codec, and the codec's says nothing about them), and after a sleep or a volume change until it has read again.
pub fn last_read_silent() -> Option<bool> {
    read_fallback(*LAST_READ.lock().unwrap_or_else(|e| e.into_inner()), POLLING.load(Ordering::Relaxed), Instant::now())
}

fn read_fallback(read: Option<LastRead>, polling: bool, now: Instant) -> Option<bool> {
    let read = read.filter(|_| polling)?;
    (read.internal && (read.silent || now.saturating_duration_since(read.at) <= READ_FRESH)).then_some(read.silent)
}

/// A successful read of the default sink. A failed one keeps the last: an audible one ages out by `READ_FRESH`.
fn remember_read(wish: &Wish) {
    *LAST_READ.lock().unwrap_or_else(|e| e.into_inner()) = Some(LastRead { at: Instant::now(), internal: wish.internal(), silent: wish.silent() });
}

/// The last read is of no use any more: the device sleeps (`ui_sound`'s `CloseForSleep`), the volume was just changed,
/// or the worker ends. The next read of the worker decides again.
pub fn forget_read() {
    *LAST_READ.lock().unwrap_or_else(|e| e.into_inner()) = None;
}

#[cfg(test)]
pub(crate) fn remember_read_for_test(internal: bool, silent: bool) {
    *LAST_READ.lock().unwrap_or_else(|e| e.into_inner()) = Some(LastRead { at: Instant::now(), internal, silent });
}

#[cfg(test)]
pub(crate) fn has_read_for_test() -> bool {
    LAST_READ.lock().unwrap_or_else(|e| e.into_inner()).is_some()
}

/// A deliberate volume write. No helper I/O here.
pub fn key_activity() {
    *BAR.lock().unwrap_or_else(|e| e.into_inner()) = None;
    forget_read();
    notify();
}

/// Where the level read after a volume key goes, while a game's level bar wants it (`key_activity_shown`).
type Bar = Box<dyn Fn(u8) + Send>;
static BAR: Mutex<Option<Bar>> = Mutex::new(None);
/// A key arrived since the worker last handed a level to the bar: the next read is shown even when unchanged.
static BAR_FRESH: AtomicBool = AtomicBool::new(false);
/// The worker is in its loop and reads the level after every key.
static POLLING: AtomicBool = AtomicBool::new(false);

/// A volume key over a pocket-core game on H700, where ROCKNIX changes the volume and pocket-ui draws the level bar
/// (`quick`). The worker already reads the level after every key (`ACTIVE_POLL`), so the bar takes it from there
/// instead of a second poll: `show` gets the first level read after this key and then every change while the keys
/// are in use (0 when muted). False when no worker reads the level (another UCM, not started): the caller reads it.
pub fn key_activity_shown(show: impl Fn(u8) + Send + 'static) -> bool {
    if !POLLING.load(Ordering::Relaxed) {
        return false;
    }
    *BAR.lock().unwrap_or_else(|e| e.into_inner()) = Some(Box::new(show));
    BAR_FRESH.store(true, Ordering::Relaxed);
    notify();
    true
}

/// The level a bar shows for what the worker read: the first read after a key, then only changes.
#[derive(Default)]
struct BarFeed {
    last: Option<u8>,
}

impl BarFeed {
    fn next(&mut self, fresh: bool, wish: Option<&Wish>) -> Option<u8> {
        let level = wish.map(|w| if w.muted { 0 } else { w.percent })?;
        let new = fresh || self.last != Some(level);
        self.last = Some(level);
        new.then_some(level)
    }
}

/// Hands the level just read to the game's bar while the keys are in use; drops the bar once they rest.
fn feed_bar(feed: &mut BarFeed, active: bool, wish: Option<&Wish>) {
    feed_bar_in(&BAR, &BAR_FRESH, feed, active, wish);
}

fn feed_bar_in(slot: &Mutex<Option<Bar>>, fresh: &AtomicBool, feed: &mut BarFeed, active: bool, wish: Option<&Wish>) {
    let mut bar = slot.lock().unwrap_or_else(|e| e.into_inner());
    if !active {
        *bar = None;
        feed.last = None;
        return;
    }
    let Some(show) = bar.as_ref() else { return };
    if let Some(level) = feed.next(fresh.swap(false, Ordering::Relaxed), wish) {
        show(level);
    }
}

pub fn changed() {
    REVISION.fetch_add(1, Ordering::Relaxed);
    forget_read();
    notify();
}

/// Whether a game, app or tool runs (or is starting) in front of the shelf. At zero volume the codec's speaker route
/// stays powered only then: on the H700 it is the PCM clock that a game's blocking audio queue waits on, but it is
/// also the speaker amplifier, powered for as long as any stream is open. On the shelf and in the menus zero volume
/// powers the route off, so no stream there can wake the amplifier. Cheap to call every turn: only a change wakes
/// the worker.
pub fn game_running(running: bool) {
    if GAME.swap(running, Ordering::Relaxed) != running {
        notify();
    }
}

/// Whether a game, app, or tool is currently running or starting according to [`game_running`].
pub fn is_game_running() -> bool {
    GAME.load(Ordering::Relaxed)
}

/// The worker runs and holds zero volume silent by itself (`Session::update_at`): a wake's restore needs no positive
/// kick at 0 % then (`sleep::set_volume`), which the worker could read as a wish for sound.
pub fn guards_zero() -> bool {
    POLLING.load(Ordering::Relaxed)
}

/// Recheck after sleep hooks without treating the repair as permission to undo a hardware mute.
pub fn repair() {
    REPAIR.fetch_add(1, Ordering::Relaxed);
    notify();
}

/// Wakes the worker right after PipeWire was moved off a stuck internal headphone profile/sink back to the speaker
/// (for example on HDMI disconnect), so the worker immediately re-polls the speaker sink and ensures `Speaker Switch`
/// matches the current level (while still keeping 0 % silent and never overriding a user's hardware mute).
pub fn speaker_route_repaired() {
    ROUTE_REPAIRED.fetch_add(1, Ordering::Relaxed);
    notify();
}

fn notify() {
    if let Ok(wake) = WAKE.lock() {
        if let Some(tx) = wake.as_ref() {
            let _ = tx.send(Message::Wake);
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Control {
    Speaker,
    Dac,
    DacOn,
    Line,
    LineOn,
}
const CONTROLS: [Control; 5] = [Control::Speaker, Control::Dac, Control::DacOn, Control::Line, Control::LineOn];
type Raw = [u8; 2];
impl Control {
    fn index(self) -> usize {
        self as usize
    }
    fn name(self) -> &'static str {
        match self {
            Self::Speaker => "Speaker Switch",
            Self::Dac => "DAC Playback Volume",
            Self::DacOn => "DAC Playback Switch",
            Self::Line => "Line Out Playback Volume",
            Self::LineOn => "Line Out Playback Switch",
        }
    }
    fn channels(self) -> usize {
        if matches!(self, Self::DacOn | Self::LineOn) {
            2
        } else {
            1
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Mixer {
    values: [Raw; 5],
    jack: bool,
}
#[derive(Clone, Debug, PartialEq, Eq)]
struct Wish {
    sink: String,
    percent: u8,
    muted: bool,
}
impl Wish {
    fn internal(&self) -> bool {
        // Exact codec + UCM device: never treat an unknown, USB, HDMI or Bluetooth sink as the speaker.
        self.sink.starts_with("alsa_output.")
            && self.sink.contains("5096000.codec")
            && (self.sink.ends_with(".HiFi__Speaker__sink") || self.sink.ends_with(".HiFi__Headphones__sink"))
    }
    fn headphones(&self) -> bool {
        self.sink.ends_with(".HiFi__Headphones__sink")
    }
    fn silent(&self) -> bool {
        self.muted || self.percent == 0
    }
}

trait Alsa {
    fn read(&mut self) -> Option<Mixer>;
    fn write(&mut self, control: Control, value: Raw) -> bool;
    /// `pactl set-sink-mute <sink> 0`: PipeWire turns Line Out's switch back on and WirePlumber stores the unmute.
    fn unmute(&mut self, sink: &str) -> bool;
    /// Moves PipeWire off a stuck internal headphone profile/sink back to the speaker when `Headphone Jack` is out.
    fn repair_speaker_route(&mut self) -> bool {
        false
    }
}

/// PipeWire applies the whole level curve through Line Out and its software residual.
fn speaker_dac(percent: u8) -> u8 {
    if percent == 0 { 0 } else { SPEAKER_MAX_RAW }
}

/// Recognition only: never used as the new volume target.
fn legacy_040_dac(percent: u8) -> u8 {
    let ceiling = f64::from(LEGACY_SPEAKER_RAW);
    let floor = 10.0_f64.powf(-ceiling * 1.16 / 60.0);
    let normalized = percent.min(100) as f64 / 100.0 * (1.0 - floor) + floor;
    (ceiling + 60.0 * normalized.log10() / 1.16).floor().clamp(1.0, ceiling) as u8
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Migration {
    #[default]
    Check,
    Correcting,
    Done,
    Off,
}

#[derive(Default)]
struct Session {
    migration: Migration,
    /// Keep the gain reached by a startup ramp when handing the mixer back.
    keep_startup_gain: bool,
    /// Downward-only diagnostic ceiling; never persisted as a player preference.
    max_raw: Option<u8>,
    original: Option<Mixer>,
    first_wish: Option<(u8, bool)>,
    first_sink: Option<String>,
    pending: bool,
    /// A game, app or tool runs or is starting (`game_running`): read by the worker before every update.
    game: bool,
    /// The codec's playback PCM is open (`pcm_open`): a stream already running must never be stalled.
    pcm_open: bool,
    /// The last update kept the zero-volume route clocked for a game. The observed Line Out mute may arrive after
    /// the sink wish, and a game may start or end without a new wish: either change is noticed on the same wish.
    clocked: bool,
    owned: [Option<Raw>; 5],
    last: Option<(Wish, bool, u64)>,
    /// An external mixer edit gives up ownership until the next deliberate wish.
    yielded: bool,
    force: bool,
    authorized_sound: bool,
    next_gain: Option<Instant>,
    /// The sink's mute was lifted this tick: the worker's cached wish says unmuted until its next poll.
    lifted: bool,
    /// When the default sink first appeared on `HiFi__Headphones__sink` while ALSA `Headphone Jack` read unplugged.
    stuck_hp_since: Option<Instant>,
    /// Last time this session asked PipeWire to leave a stuck headphone route.
    stuck_hp_last_try: Option<Instant>,
    /// Automatic stuck-headphone repair attempts in the current episode.
    stuck_hp_attempts: u32,
    /// This tick triggered a PipeWire speaker-route repair; the worker should re-poll immediately.
    route_repaired: bool,
    /// A stuck headphone route was just repaired to speaker (from panel return or this worker); allows re-enabling
    /// `Speaker Switch` on the speaker route when DAC is on and volume is nonzero.
    speaker_route_repaired: bool,
    /// Effective audio route from the latest sink wish and ALSA `Headphone Jack` state.
    route: Option<crate::audio_route::RouteKind>,
}
impl Session {
    fn start(max_raw: Option<u8>, marker: &std::path::Path) -> Self {
        Self { max_raw, migration: if max_raw.is_some() || marker.exists() { Migration::Off } else { Migration::Check }, ..Self::default() }
    }
    fn save_migration(&mut self, marker: &std::path::Path) -> std::io::Result<()> {
        if self.migration == Migration::Done {
            crate::fsutil::write_atomic(marker, b"done\n")?;
            self.migration = Migration::Off;
        }
        Ok(())
    }
    fn dac_target(&self, percent: u8) -> u8 {
        speaker_dac(percent).min(self.max_raw.unwrap_or(SPEAKER_MAX_RAW))
    }
    fn put(&mut self, io: &mut impl Alsa, mixer: &mut Mixer, c: Control, value: Raw) -> bool {
        let i = c.index();
        if c == Control::Speaker && value == [1; 2] && mixer.jack {
            return false;
        }
        if mixer.values[i] == value {
            return true;
        }
        if !io.write(c, value) {
            eprintln!("h700 volume: could not write {}", c.name());
            return false;
        }
        // Read back before claiming ownership; failed/clamped writes must not be restored later.
        let Some(actual) = io.read() else { return false };
        *mixer = actual;
        if mixer.values[i] != value {
            return false;
        }
        self.owned[i] = Some(value);
        true
    }

    fn update_at(&mut self, io: &mut impl Alsa, mut wish: Wish, revision: u64, now: Instant) {
        let was_pending = std::mem::replace(&mut self.pending, true);
        let Some(mut mixer) = io.read() else { return };
        self.route = Some(crate::audio_route::effective_route(
            crate::audio_route::route_kind_of_sink(Some(&wish.sink)),
            Some(mixer.jack),
        ));
        if !wish.internal() {
            self.stuck_hp_since = None;
            self.stuck_hp_last_try = None;
            self.stuck_hp_attempts = 0;
            self.speaker_route_repaired = false;
            // Keep the inactive codec quiet; never copy a Bluetooth/HDMI volume into its DAC.
            if self.original.is_some() && self.last.as_ref().is_some_and(|(w, _, _)| w.internal()) {
                let speaker = self.put(io, &mut mixer, Control::Speaker, [0; 2]);
                let dac = self.put(io, &mut mixer, Control::DacOn, [0; 2]);
                if !speaker || !dac {
                    return;
                }
            }
            self.clocked = false;
            self.last = Some((wish, mixer.jack, revision));
            self.force = false;
            self.pending = false;
            return;
        }
        let initial = self.original.is_none();
        let live_speaker_at_start = initial && !wish.silent() && !wish.headphones() && !mixer.jack
            && [Control::Speaker, Control::DacOn, Control::LineOn].iter().all(|c| mixer.values[c.index()] == [1; 2]);
        let inherited = live_speaker_at_start && self.migration == Migration::Check
            && mixer.values[Control::Dac.index()][0].abs_diff(legacy_040_dac(wish.percent)) <= 1;
        if initial {
            self.original = Some(mixer.clone());
            self.first_wish = Some((wish.percent, wish.muted));
            self.first_sink = Some(wish.sink.clone());
            if self.migration == Migration::Check {
                self.migration = if inherited { Migration::Correcting } else { Migration::Done };
                self.keep_startup_gain = inherited;
            }
        }
        // Self-heal a codec stuck on `HiFi__Headphones__sink` while ALSA `Headphone Jack` is physically unplugged
        // (for example after ROCKNIX's `output_monitor` picks `HiFi (Headphones)` on HDMI unplug). Wait for
        // `STUCK_HEADPHONES_SETTLE` so a brief jack/sink race during real headphone insertion is never fought.
        if wish.headphones() && !mixer.jack {
            let since = *self.stuck_hp_since.get_or_insert(now);
            let due = now.saturating_duration_since(since) >= STUCK_HEADPHONES_SETTLE
                && self.stuck_hp_attempts < STUCK_HEADPHONES_MAX_ATTEMPTS
                && self.stuck_hp_last_try.is_none_or(|t| now.saturating_duration_since(t) >= STUCK_HEADPHONES_RETRY);
            if due {
                self.stuck_hp_attempts = self.stuck_hp_attempts.saturating_add(1);
                self.stuck_hp_last_try = Some(now);
                if io.repair_speaker_route() {
                    self.route_repaired = true;
                    self.speaker_route_repaired = true;
                    self.pending = false;
                    return;
                }
            }
        } else {
            self.stuck_hp_since = None;
            self.stuck_hp_last_try = None;
            self.stuck_hp_attempts = 0;
            if mixer.jack {
                self.speaker_route_repaired = false;
            }
        }
        // Both raw 0 and 1 are hardware mute in the validated Line Out TLV. Use the exact zero-volume
        // readback here; never power a route on from the sink wish alone, before Line Out is silenced.
        let zero_wish = wish.percent == 0 && !wish.muted && mixer.values[Control::LineOn.index()] == [1; 2];
        let line_zero = mixer.values[Control::Line.index()] == [0; 2];
        // The H700 speaker route is both the PCM clock and the amplifier (DAPM: Speaker <- LINEOUT, and the amplifier's
        // enable follows the Speaker widget). With Speaker Switch off no endpoint is left, DAPM drops DAC Enable and an
        // open PCM stalls; with it on, any open stream powers the amplifier, whose hiss and the stream's open/close
        // pops are heard at zero volume. So the clock is kept only while a game needs it, or while a stream is still
        // open (a UI stream closes within its mute check, PipeWire suspends the sink after it): once nothing plays,
        // zero volume powers the route off.
        // An open stream only holds a route that is still on (volume just turned down to 0 %, a game just ended):
        // it never powers one back on that zero volume has switched off. A stream opened later on the shelf would
        // otherwise wake the amplifier at 0 % (hiss, and a pop when it closes); a game asks for the clock itself.
        let route_on = mixer.values[Control::DacOn.index()] == [1; 2]
            && (mixer.values[Control::Speaker.index()] == [1; 2] || mixer.jack || wish.headphones());
        // Only a route the worker itself clocked (a game just ended) or one an audible wish left on (volume just turned
        // down to 0 %) is held, and only at Line Out's own zero. One a UCM device enable switched back on after zero
        // volume had switched it off is a stray: held for an open stream, it would keep the amplifier powered without
        // a game for as long as any stream opens.
        let left_on = self.last.as_ref().map_or(true, |(w, _, _)| w.internal() && !w.silent());
        let held = self.pcm_open && line_zero && (self.clocked || (route_on && left_on));
        // A game waits on the clock even when Line Out is not at zero yet: after a wake that reset the codec (sleep
        // sends no volume kick at 0 % here) or before PipeWire has written the new level. The worker then mutes Line
        // Out's volume itself first (what PipeWire writes at 0 %; never its switch), and the route stays inaudible.
        let clocked = zero_wish && (self.game || held);
        // Silent and not clocked, the route is meant to be off. Something that switches it back on with the wish
        // unchanged (a UCM device enable on a port or profile change, a PipeWire restart: Speaker Switch on and DAC
        // 63) is noticed on the next poll, not only at the next wish. Only ever switched off again (below).
        let stray_on = wish.internal() && wish.silent() && !clocked
            && [Control::Speaker, Control::DacOn, Control::Dac].iter().any(|c| mixer.values[c.index()] != [0; 2]);
        // Clocked is checked on the mixer itself, every poll: a UCM device disable or reset under a running game (same
        // wish) that leaves the route off would otherwise be skipped for good, and the game's audio queue hangs.
        let clock_lost = clocked && !route_clocked(&mixer, mixer.jack || wish.headphones());
        let pending_route_repair = self.speaker_route_repaired && !mixer.jack && !wish.headphones();
        if self.last.as_ref() == Some(&(wish.clone(), mixer.jack, revision)) && !self.force && !was_pending
            && !pending_route_repair && self.clocked == clocked && !stray_on && !clock_lost {
            self.pending = false;
            return;
        }
        let route_changed = self.last.as_ref().is_some_and(|(w, jack, _)| w.sink != wish.sink || *jack != mixer.jack);
        let mut ramping = false;
        let mut deliberate = self
            .last
            .as_ref()
            .is_some_and(|(w, _, r)| *r != revision || (!self.force && w.sink == wish.sink && (w.percent != wish.percent || w.muted != wish.muted)));
        // A muted codec sink is nobody's choice on H700: pocket-ui has no mute there (0 % is the silent level), and
        // WirePlumber keeps a mute for good, over restarts, while ROCKNIX's `volume` never lifts one (issue #3). Lifted
        // at attach (heals a state stored earlier), on a jack/sink change and on any new wish; a wake repair is no
        // such moment (sleep mutes the sink itself for a game's last moment before a power off).
        let heal = wish.muted && (initial || route_changed || deliberate) && io.unmute(&wish.sink);
        if heal {
            eprintln!("h700 volume: lifted a mute nobody chose on {}", wish.sink);
            wish.muted = false;
            deliberate = true;
            self.lifted = true;
        }
        let key = (wish.clone(), mixer.jack, revision);
        let headphones = mixer.jack || wish.headphones();
        let route_repaired = if !headphones { std::mem::take(&mut self.speaker_route_repaired) } else { false };
        let leaving_headphones = route_changed
            && !headphones
            && self.last.as_ref().is_some_and(|(w, jack, _)| w.headphones() || *jack);
        // UCM's own EnableSequence/DisableSequence writes Speaker Switch and DAC 63 when switching between Speaker
        // and Headphones. Do not mistake those UCM route writes for a manual user `amixer` edit.
        let is_expected_ucm_route_write = |i: usize, actual: Raw| -> bool {
            if route_changed && headphones {
                (i == Control::Speaker.index() && actual == [0; 2])
                    || (i == Control::Dac.index() && actual == [SPEAKER_MAX_RAW; 2])
            } else if (route_changed && !headphones) || route_repaired {
                (i == Control::Speaker.index() && (actual == [1; 2] || (route_repaired && actual == [0; 2])))
                    || (i == Control::Dac.index() && actual == [SPEAKER_MAX_RAW; 2])
            } else {
                false
            }
        };
        // A raw amixer edit is not a request for us to turn anything back on. Route changes alone cannot take it back.
        let external = self
            .owned
            .iter()
            .enumerate()
            .any(|(i, v)| v.is_some_and(|v| v != mixer.values[i] && !is_expected_ucm_route_write(i, mixer.values[i])));
        if route_changed && headphones && self.owned[Control::Speaker.index()] == Some([1; 2]) && mixer.values[Control::Speaker.index()] == [0; 2] {
            self.owned[Control::Speaker.index()] = Some([0; 2]);
        }
        // At silent zero the worker holds the route itself, off on the shelf or clocked for a game: an outside edit
        // there (a UCM device enable or disable, a PipeWire restart) is corrected below, never taken as the user's.
        // Given up, a game starting or running at 0 % would lose its clock to the silent branch and hang.
        self.yielded |= external && !deliberate && !wish.silent();
        if deliberate {
            self.yielded = false;
        }
        let silent = wish.silent();
        if deliberate && !silent {
            self.authorized_sound = true;
        }
        let was_on = mixer.values[Control::Speaker.index()] == [1; 2];
        let dac_on = mixer.values[Control::DacOn.index()] == [1; 2];
        // Silence / jack insertion first, before changing any gain. Never enable a physically absent headphone route.
        if !silent && headphones && !self.put(io, &mut mixer, Control::Speaker, [0; 2]) {
            self.put(io, &mut mixer, Control::DacOn, [0; 2]);
            return;
        }
        if silent && clocked {
            // Powering down this codec stops its PCM clock: RetroArch's blocking audio queue then hangs N64
            // after "Init new dynarec". With Line Out muted at zero, keep the selected route clocked with extra DAC
            // attenuation while a game runs. On the shelf the branch below powers it off: no game waits on the clock
            // there.
            // With headphones the speaker goes off first, so a failed DAC write can't leave it on. Line Out at its zero
            // before anything is powered: written, not owned (PipeWire's level, never restored or taken as an edit).
            if (headphones && !self.put(io, &mut mixer, Control::Speaker, [0; 2]))
                || !mute_line(io, &mut mixer)
                || !self.put(io, &mut mixer, Control::Dac, [0; 2])
                || !self.put(io, &mut mixer, Control::DacOn, [1; 2])
                || (!headphones && !self.put(io, &mut mixer, Control::Speaker, [1; 2])) {
                // Not clocked yet: the next tick tries again (still pending), and nothing may skip it as done.
                self.clocked = false;
                return;
            }
        } else if silent {
            // Try every independent way to silence even if a switch/helper fails. Never Line Out's switch: it is
            // PipeWire's mute of both codec sinks (UCM PlaybackMixerElem), which WirePlumber would store for good.
            let mut ok = true;
            for c in [Control::Speaker, Control::DacOn, Control::Dac] {
                ok &= self.put(io, &mut mixer, c, [0; 2]);
            }
            if !ok {
                return;
            }
        } else if self.yielded {
            if route_changed
                && !headphones
                && mixer.values[Control::Dac.index()][0] > self.dac_target(wish.percent)
                && !self.put(io, &mut mixer, Control::Dac, [self.dac_target(wish.percent); 2])
            {
                return;
            }
        } else {
            let ours_off = |c: Control| {
                !initial
                    && self.owned[c.index()] == Some([0; 2])
                    && (self.authorized_sound || self.original.as_ref().is_some_and(|m| m.values[c.index()] == [1; 2]))
            };
            let restore_dac = ours_off(Control::DacOn);
            let started_on_hp = self.first_sink.as_deref().is_some_and(|s| s.ends_with(".HiFi__Headphones__sink"));
            let speaker_was_enabled = self.authorized_sound
                || self.original.as_ref().is_some_and(|m| m.values[Control::Speaker.index()] == [1; 2])
                || started_on_hp;
            let restore_speaker = ours_off(Control::Speaker)
                || ((leaving_headphones || route_repaired) && dac_on && speaker_was_enabled);
            let target = if headphones { 63 } else { self.dac_target(wish.percent) };
            let current = mixer.values[Control::Dac.index()][0];
            // Migrate the previous speaker curve smoothly. A DAC already at unity needs no startup ramp.
            let ramp_from_saved_gain = live_speaker_at_start && self.max_raw.is_none()
                && current >= LEGACY_SPEAKER_RAW && target > current;
            self.keep_startup_gain |= ramp_from_saved_gain;
            let preserve_at_attach = initial && !heal && !inherited && !ramp_from_saved_gain;
            // A DAC already at unity on attach needed no write. Wake must still preserve a later external reduction.
            let preserve_unowned_gain = !initial && !was_pending && !deliberate && !route_changed
                && self.owned[Control::Dac.index()].is_none();
            let target = if preserve_at_attach || preserve_unowned_gain { target.min(current) } else { target };
            let next = if preserve_at_attach || (route_changed && !headphones && current > target) {
                // Jack removal must lower the former headphone gain before enabling the speaker.
                target
            } else if target > current {
                current + 1
            } else if target < current {
                current - 1
            } else {
                target
            };
            ramping = next != target;
            if current != next && !initial && self.next_gain.is_some_and(|at| now < at) {
                self.last = Some(key);
                self.force = false;
                return; // pending: a later tick applies the latest target, never a queue of old key presses.
            }
            if !self.put(io, &mut mixer, Control::Dac, [next; 2]) {
                return;
            }
            if current != next {
                self.next_gain = Some(now + RAMP_STEP);
            }
            if (deliberate || restore_dac || (!initial && dac_on)) && !self.put(io, &mut mixer, Control::DacOn, [1; 2]) {
                return;
            }
            if !headphones && (deliberate || restore_speaker || (!initial && was_on)) && !self.put(io, &mut mixer, Control::Speaker, [1; 2]) {
                return;
            }
            // Line Out stays PipeWire's: its attenuation and its switch (the sink mute).
        }
        self.last = Some(key);
        self.force = false;
        self.pending = ramping;
        // Recorded as clocked only when the mixer really is: a skipped poll must never leave a game without its clock.
        self.clocked = clocked && route_clocked(&mixer, headphones);
        if self.migration == Migration::Correcting && !ramping {
            self.migration = Migration::Done;
        }
    }

    fn restore(&mut self, io: &mut impl Alsa) {
        let (Some(original), Some((wish, jack, _)), Some(now)) = (&self.original, &self.last, io.read()) else {
            return;
        };
        // No stale speaker route after jack/sink changes, no unmute after the player asked for silence.
        if self.keep_startup_gain || self.pending || self.first_sink.as_ref() != Some(&wish.sink) || !wish.internal() || wish.silent() || now.jack != *jack || now.jack != original.jack {
            return;
        }
        // Restore the snapshot only if the whole owned group is still ours, and volume hasn't changed.
        // Returning a full-scale DAC after a volume-down would undo the player's wish on this broken UCM.
        if self.yielded || self.owned.iter().enumerate().any(|(i, v)| v.is_some_and(|v| v != now.values[i])) {
            return;
        }
        let Some((first_percent, first_mute)) = self.first_wish else { return };
        if wish.percent != first_percent || wish.muted != first_mute {
            return;
        }
        // Speaker is restored last. Jack checked again before every possible unmute.
        for c in [Control::DacOn, Control::LineOn, Control::Line, Control::Dac, Control::Speaker] {
            let i = c.index();
            if self.owned[i].is_none() {
                continue;
            }
            let Some(current) = io.read() else { return };
            if current.jack != original.jack || current.values[i] != self.owned[i].unwrap() {
                return;
            }
            if !io.write(c, original.values[i]) {
                return;
            }
        }
    }
}

/// Line Out's volume at its hardware mute, as PipeWire writes it at 0 %, read back. Not recorded as the worker's own
/// (`Session::owned`): a later level from PipeWire is no outside edit, and nothing restores it.
fn mute_line(io: &mut impl Alsa, mixer: &mut Mixer) -> bool {
    let i = Control::Line.index();
    if mixer.values[i] == [0; 2] {
        return true;
    }
    if !io.write(Control::Line, [0; 2]) {
        eprintln!("h700 volume: could not write {}", Control::Line.name());
        return false;
    }
    let Some(actual) = io.read() else { return false };
    *mixer = actual;
    mixer.values[i] == [0; 2]
}

/// The zero-volume route as a game needs it: Line Out at its mute, DAC Playback Switch on with the DAC at its mute, and
/// the speaker on, or off for headphones (their route clocks the PCM without it).
fn route_clocked(mixer: &Mixer, headphones: bool) -> bool {
    mixer.values[Control::Line.index()] == [0; 2]
        && mixer.values[Control::DacOn.index()] == [1; 2]
        && mixer.values[Control::Dac.index()] == [0; 2]
        && mixer.values[Control::Speaker.index()] == if headphones { [0; 2] } else { [1; 2] }
}

/// Whether the codec's playback PCM is open (any state but "closed"), from procfs by the card's ALSA ID: one small
/// read, no subprocess. Unknown counts as open, so a stream is never stalled on a guess.
fn pcm_open() -> bool {
    static WARNED: AtomicBool = AtomicBool::new(false);
    match std::fs::read_to_string("/proc/asound/Codec/pcm0p/sub0/status") {
        Ok(s) => s.trim() != "closed",
        Err(e) => {
            if !WARNED.swap(true, Ordering::Relaxed) {
                eprintln!("h700 volume: cannot read the codec's PCM state ({e}); an open stream is assumed");
            }
            true
        }
    }
}

/// Persistent ALSA control handle: a ramp step never forks amixer/pactl or touches a PCM stream.
mod native {
    use super::{Control, Mixer, Raw, CONTROLS};
    use libloading::Library;
    use std::ffi::{c_char, c_int, c_long, c_uint, c_void, CString};
    type Open = unsafe extern "C" fn(*mut *mut c_void, *const c_char, c_int) -> c_int;
    type Close = unsafe extern "C" fn(*mut c_void) -> c_int;
    type Malloc = unsafe extern "C" fn(*mut *mut c_void) -> c_int;
    type Free = unsafe extern "C" fn(*mut c_void);
    type Interface = unsafe extern "C" fn(*mut c_void, c_int);
    type Name = unsafe extern "C" fn(*mut c_void, *const c_char);
    type Io = unsafe extern "C" fn(*mut c_void, *mut c_void) -> c_int;
    type Integer = unsafe extern "C" fn(*const c_void, c_uint) -> c_long;
    type Boolean = unsafe extern "C" fn(*const c_void, c_uint) -> c_int;
    type Set = unsafe extern "C" fn(*mut c_void, c_uint, c_long);

    pub(super) struct Controls {
        _lib: Library,
        ctl: *mut c_void,
        value: *mut c_void,
        close: Close,
        free: Free,
        clear: Free,
        interface: Interface,
        name: Name,
        read: Io,
        write: Io,
        integer: Integer,
        boolean: Boolean,
        set_integer: Set,
        set_boolean: Set,
    }
    impl Controls {
        pub(super) fn open() -> Option<Self> {
            // SAFETY: exact ALSA control.h signatures; library retained until both ALSA objects are released.
            unsafe {
                let lib = Library::new("libasound.so.2").ok()?;
                let open = *lib.get::<Open>(b"snd_ctl_open").ok()?;
                let close = *lib.get::<Close>(b"snd_ctl_close").ok()?;
                let malloc = *lib.get::<Malloc>(b"snd_ctl_elem_value_malloc").ok()?;
                let free = *lib.get::<Free>(b"snd_ctl_elem_value_free").ok()?;
                let clear = *lib.get::<Free>(b"snd_ctl_elem_value_clear").ok()?;
                let interface = *lib.get::<Interface>(b"snd_ctl_elem_value_set_interface").ok()?;
                let name = *lib.get::<Name>(b"snd_ctl_elem_value_set_name").ok()?;
                let read = *lib.get::<Io>(b"snd_ctl_elem_read").ok()?;
                let write = *lib.get::<Io>(b"snd_ctl_elem_write").ok()?;
                let integer = *lib.get::<Integer>(b"snd_ctl_elem_value_get_integer").ok()?;
                let boolean = *lib.get::<Boolean>(b"snd_ctl_elem_value_get_boolean").ok()?;
                let set_integer = *lib.get::<Set>(b"snd_ctl_elem_value_set_integer").ok()?;
                let set_boolean = *lib.get::<Set>(b"snd_ctl_elem_value_set_boolean").ok()?;
                let mut ctl = std::ptr::null_mut();
                if open(&mut ctl, c"hw:Codec".as_ptr(), 0) < 0 || ctl.is_null() {
                    return None;
                }
                let mut value = std::ptr::null_mut();
                if malloc(&mut value) < 0 || value.is_null() {
                    close(ctl);
                    return None;
                }
                Some(Self {
                    _lib: lib,
                    ctl,
                    value,
                    close,
                    free,
                    clear,
                    interface,
                    name,
                    read,
                    write,
                    integer,
                    boolean,
                    set_integer,
                    set_boolean,
                })
            }
        }
        fn prepare(&self, name: &str, card: bool) {
            let name = CString::new(name).expect("constant ALSA name");
            // SAFETY: value belongs to this worker, clear resets numid/index before resolving the named control.
            unsafe {
                (self.clear)(self.value);
                (self.interface)(self.value, if card { 0 } else { 2 }); // CARD / MIXER, ALSA control.h.
                (self.name)(self.value, name.as_ptr());
            }
        }
        fn get(&self, name: &str, card: bool, channels: usize, integer: bool, max: u8) -> Option<Raw> {
            self.prepare(name, card);
            // SAFETY: control shape/ranges were validated before this handle was opened; indices are bounded.
            unsafe {
                if (self.read)(self.ctl, self.value) < 0 {
                    return None;
                }
                let mut result = [0; 2];
                for (channel, slot) in result.iter_mut().enumerate().take(channels) {
                    let raw = if integer {
                        (self.integer)(self.value, channel as c_uint)
                    } else {
                        (self.boolean)(self.value, channel as c_uint) as c_long
                    };
                    *slot = u8::try_from(raw).ok().filter(|v| *v <= max)?;
                }
                if channels == 1 {
                    result[1] = result[0];
                }
                Some(result)
            }
        }
        pub(super) fn jack_in(&self) -> Option<bool> {
            self.get("Headphone Jack", true, 1, false, 1).map(|v| v[0] != 0)
        }
        pub(super) fn read(&self) -> Option<Mixer> {
            let mut values = [[0; 2]; 5];
            for control in CONTROLS {
                let integer = matches!(control, Control::Dac | Control::Line);
                let max = match control {
                    Control::Dac => 63,
                    Control::Line => 31,
                    _ => 1,
                };
                values[control.index()] = self.get(control.name(), false, control.channels(), integer, max)?;
            }
            Some(Mixer {
                values,
                jack: self.get("Headphone Jack", true, 1, false, 1)?[0] != 0,
            })
        }
        pub(super) fn write(&self, control: Control, raw: Raw) -> bool {
            self.prepare(control.name(), false);
            let setter = if matches!(control, Control::Dac | Control::Line) {
                self.set_integer
            } else {
                self.set_boolean
            };
            // SAFETY: validated fixed control shape, value buffer/ctl stay alive for the call on this worker only.
            unsafe {
                for (channel, value) in raw.into_iter().enumerate().take(control.channels()) {
                    setter(self.value, channel as c_uint, value as c_long);
                }
                (self.write)(self.ctl, self.value) >= 0
            }
        }
    }
    impl Drop for Controls {
        fn drop(&mut self) {
            // SAFETY: the worker owns both live allocations; their library is dropped only after this destructor.
            unsafe {
                (self.free)(self.value);
                (self.close)(self.ctl);
            }
        }
    }
}

struct Real {
    native: native::Controls,
    unavailable: bool,
    stop: Arc<AtomicBool>,
}
impl Real {
    fn open(stop: Arc<AtomicBool>) -> Option<Self> {
        // Validate the known control ABI/TLV once; no subprocesses on the DAC ramp path.
        parse_mixer(&output("amixer", &["-c", "Codec", "contents"], &stop)?)?;
        Some(Self {
            native: native::Controls::open()?,
            unavailable: false,
            stop,
        })
    }
}

fn output(program: &str, args: &[&str], stop: &AtomicBool) -> Option<String> {
    let out = crate::proc::run_until(Command::new(program).args(args).env("LC_ALL", "C"), crate::proc::HELPER, stop).ok()?;
    out.status.success().then(|| String::from_utf8_lossy(&out.stdout).into_owned())
}

/// cget/contents values are raw, not amixer's perceptual percentages; the jack has CARD rather than MIXER iface.
fn values(text: &str, name: &str, count: usize, max: u8) -> Option<Raw> {
    let header = format!("name='{name}'");
    let section = text.split("numid=").find(|s| s.lines().next().is_some_and(|l| l.ends_with(&header)))?;
    let raw = section.lines().find_map(|l| l.trim().strip_prefix(": values="))?;
    let parts: Vec<u8> = raw
        .split(',')
        .map(|v| match v.trim() {
            "off" => Some(0),
            "on" => Some(1),
            v => v.parse::<u8>().ok().filter(|v| *v <= max),
        })
        .collect::<Option<_>>()?;
    if parts.len() != count {
        return None;
    }
    Some([parts[0], *parts.get(1).unwrap_or(&parts[0])])
}
fn parse_mixer(text: &str) -> Option<Mixer> {
    // Refuse a different codec/control ABI instead of guessing at raw gain.
    let section = |name: &str| {
        text.split("numid=")
            .find(|s| s.lines().next().is_some_and(|l| l.ends_with(&format!("name='{name}'"))))
    };
    let dac = section("DAC Playback Volume")?;
    let line = section("Line Out Playback Volume")?;
    if !dac.contains("min=0,max=63") || !dac.contains("dBscale-min=-73.08dB,step=1.16dB") || !line.contains("min=0,max=31")
        || !line.contains("rangemin=0,,rangemax=1") || !line.contains("dBscale-min=-99999.99dB,step=0.00dB,mute=1") {
        return None;
    }
    let mut raw = [[0; 2]; 5];
    for c in CONTROLS {
        let max = match c {
            Control::Dac => 63,
            Control::Line => 31,
            _ => 1,
        };
        raw[c.index()] = values(text, c.name(), c.channels(), max)?;
    }
    Some(Mixer {
        values: raw,
        jack: values(text, "Headphone Jack", 1, 1)?[0] != 0,
    })
}
impl Alsa for Real {
    fn read(&mut self) -> Option<Mixer> {
        let mixer = self.native.read();
        if mixer.is_none() && !self.unavailable {
            eprintln!("h700 volume: Codec controls unavailable; hardware volume/mute unverified");
        }
        self.unavailable = mixer.is_none();
        mixer
    }
    fn write(&mut self, control: Control, value: Raw) -> bool {
        self.native.write(control, value)
    }
    fn unmute(&mut self, sink: &str) -> bool {
        output("pactl", &["set-sink-mute", sink, "0"], &self.stop).is_some()
    }
    fn repair_speaker_route(&mut self) -> bool {
        let probe = || self.native.jack_in();
        crate::audio_route::repair_stuck_headphones_route_with_jack(
            "h700-volume-jack-out",
            Some(&probe),
            Some(&self.stop),
        ) == crate::audio_route::RouteRepairResult::Repaired
    }
}

fn wish_until(stop: &AtomicBool) -> Option<Wish> {
    let sink = output("pactl", &["get-default-sink"], stop)?;
    parse_wish(sink.trim(), &output("pactl", &["-f", "json", "list", "sinks"], stop)?)
}

/// Number of consecutive failed `pactl` polls before probing systemd for a crashed PipeWire service.
const WISH_RECOVERY_STREAK: u32 = 3;

/// Polls the default sink wish; after `WISH_RECOVERY_STREAK` consecutive `pactl` failures, triggers
/// throttled PipeWire recovery on the worker thread and immediately re-polls if a service was restarted.
/// Honors `stop` before and during recovery so worker shutdown never blocks on `join()`.
fn poll_wish_with_recovery(
    mut read_wish: impl FnMut() -> Option<Wish>,
    mut recover: impl FnMut() -> bool,
    mut on_healthy: impl FnMut(),
    stop: &AtomicBool,
    failures: &mut u32,
) -> (Option<Wish>, bool) {
    if stop.load(Ordering::Acquire) {
        return (None, false);
    }
    if let Some(w) = read_wish() {
        *failures = 0;
        on_healthy();
        return (Some(w), false);
    }
    if stop.load(Ordering::Acquire) {
        return (None, false);
    }
    *failures = failures.saturating_add(1);
    if *failures >= WISH_RECOVERY_STREAK && recover() {
        *failures = 0;
        if stop.load(Ordering::Acquire) {
            return (None, true);
        }
        let next = read_wish();
        if next.is_some() {
            on_healthy();
        }
        return (next, true);
    }
    (None, false)
}
fn parse_wish(name: &str, json: &str) -> Option<Wish> {
    let sinks: serde_json::Value = serde_json::from_str(json).ok()?;
    let sink = sinks.as_array()?.iter().find(|s| s["name"].as_str() == Some(name))?;
    let percent = sink["volume"]
        .as_object()?
        .values()
        .map(|v| {
            v["value_percent"]
                .as_str()?
                .trim()
                .strip_suffix('%')?
                .trim()
                .parse::<u32>()
                .ok()
                .map(|v| v.min(100) as u8)
        })
        .collect::<Option<Vec<_>>>()?
        .into_iter()
        .max()?;
    Some(Wish {
        sink: name.into(),
        percent,
        muted: sink["mute"].as_bool()?,
    })
}
fn affected_ucm_file(path: &std::path::Path) -> bool {
    std::fs::read_to_string(path).ok().is_some_and(|s| affected_ucm(&s))
}
fn affected_ucm(text: &str) -> bool {
    let speaker = text.split("SectionDevice.\"Speaker\"").nth(1).and_then(|s| s.split("SectionDevice.").next());
    speaker
        .is_some_and(|s| s.contains("PlaybackMixerElem \"Line Out\"") && s.contains("name='DAC Playback Volume' 63") && s.contains("name='Speaker Switch' on"))
}

/// A lab may only lower the compiled speaker ceiling. Zero/invalid values do not enable a test mode.
fn diagnostic_ceiling(value: Option<&str>) -> Option<u8> {
    value?.parse::<u8>().ok().filter(|v| (1..=SPEAKER_MAX_RAW).contains(v))
}

/// The codec's sound state for the problem report's `[codec_audio]` section (read-only, a few small reads and three
/// helper runs through `run`, which gets a program name and its arguments): the worker's state, whether the codec's
/// playback PCM is open, the five controls the worker uses and the jack, the speaker amplifier's enable line
/// (debugfs, when mounted), the default sink (its kind, never a Bluetooth name or address), the open streams by kind
/// (`stream_kind`), and how many PipeWire and WirePlumber drop-in files the user has (named only when known,
/// `KNOWN_AUDIO_FILES`). Empty where there is no `Codec` card.
pub fn report_lines(root: &std::path::Path, storage: &std::path::Path, run: &dyn Fn(&str, &[&str]) -> Option<String>) -> Vec<String> {
    let card = root.join("proc/asound/Codec");
    if !card.exists() {
        return Vec::new();
    }
    let mut lines = vec![format!("keeper = {}", status().text())];
    if status() == Status::Running {
        lines.push(format!("zero_route_clocked = {}", if clocked() { "yes" } else { "no" }));
    }
    let pcm = std::fs::read_to_string(card.join("pcm0p/sub0/status")).ok().map(|s| {
        let s = s.trim();
        if s == "closed" { "closed".to_string() } else { s.lines().find_map(|l| l.trim().strip_prefix("state:")).map_or("open".into(), |v| format!("open, {}", v.trim())) }
    });
    lines.push(format!("pcm = {}", pcm.as_deref().unwrap_or("unknown")));
    match run("amixer", &["-c", "Codec", "contents"]) {
        Some(text) => {
            for c in CONTROLS {
                let (switch, max) = match c {
                    Control::Dac => (false, 63),
                    Control::Line => (false, 31),
                    _ => (true, 1),
                };
                let value = values(&text, c.name(), c.channels(), max).map_or_else(
                    || "unknown".to_string(),
                    |v| if switch { [v[0], v[1]].map(|b| if b == 1 { "on" } else { "off" }).join(",") } else { v[0].to_string() },
                );
                lines.push(format!("{} = {value}", c.name()));
            }
            let jack = values(&text, "Headphone Jack", 1, 1).map_or("unknown", |v| if v[0] == 1 { "in" } else { "out" });
            lines.push(format!("Headphone Jack = {jack}"));
        }
        None => lines.push("mixer = amixer did not answer".into()),
    }
    let gpio = std::fs::read_to_string(root.join("sys/kernel/debug/gpio")).ok();
    for (key, label) in [("amp_enable", "allwinner,pa"), ("jack_detect", "hp-det")] {
        let line = gpio.as_deref().map(|g| g.lines().find(|l| l.contains(label)).map_or("not listed".to_string(), |l| l.split_whitespace().collect::<Vec<_>>().join(" ")));
        lines.push(format!("{key} = {}", line.as_deref().unwrap_or("not readable (no debugfs)")));
    }
    match (run("pactl", &["get-default-sink"]), run("pactl", &["-f", "json", "list", "sinks"])) {
        (Some(name), Some(json)) => {
            let name = name.trim();
            let wish = parse_wish(name, &json);
            let kind = match &wish {
                Some(w) if w.internal() && w.headphones() => "codec headphones",
                Some(w) if w.internal() => "codec speaker",
                Some(_) => "another output (Bluetooth, USB or HDMI)",
                None => "not found in the sink list",
            };
            lines.push(format!("default_sink = {kind}"));
            let state = serde_json::from_str::<serde_json::Value>(&json).ok().and_then(|v| {
                v.as_array()?.iter().find(|s| s["name"].as_str() == Some(name))?["state"].as_str().map(str::to_string)
            });
            lines.push(format!("sink_state = {}", state.as_deref().unwrap_or("unknown")));
            if let Some(w) = wish {
                lines.push(format!("sink_volume = {} %{}", w.percent, if w.muted { ", muted" } else { "" }));
            }
        }
        _ => lines.push("default_sink = pactl did not answer".into()),
    }
    let streams = run("pactl", &["-f", "json", "list", "sink-inputs"]).and_then(|j| serde_json::from_str::<serde_json::Value>(&j).ok()).and_then(|v| {
        Some(v.as_array()?.iter().map(|s| {
            let p = &s["properties"];
            stream_kind(p["application.process.binary"].as_str(), p["application.name"].as_str())
        }).collect::<Vec<_>>())
    });
    lines.push(match streams {
        Some(s) => format!("streams = {}", counted(&s)),
        None => "streams = pactl did not answer".into(),
    });
    for (key, dir) in [("wireplumber_files", ".config/wireplumber/wireplumber.conf.d"), ("pipewire_files", ".config/pipewire/pipewire.conf.d")] {
        let kinds: Vec<&str> = std::fs::read_dir(storage.join(dir)).into_iter().flatten().flatten().map(|e| {
            let name = e.file_name();
            KNOWN_AUDIO_FILES.iter().copied().find(|k| name.to_str() == Some(k)).unwrap_or("other-file")
        }).collect();
        lines.push(format!("{key} = {}", counted(&kinds)));
    }
    lines
}

/// Programs that play through PipeWire here, named in the report by one of these kinds only: a stream's name can be
/// a game's title or anything a program chose, and a short one (a user name, a network, "Ys") would get past every
/// later filter.
const STREAM_KINDS: [&str; 5] = ["pocket-ui", "pocket-core", "retroarch", "standalone", "other-stream"];

/// Standalone emulators' program names (lowercase, without a version or `-sdl` suffix) that pocket-ui starts.
const STANDALONE_PROGRAMS: &[&str] = &[
    "ppsspp", "dolphin", "duckstation", "flycast", "mupen64plus", "drastic", "pcsx2", "aethersx2", "armsx2", "yabasanshiro",
    "azahar", "citra", "lime3ds", "melonds", "xemu", "hakux", "scummvm", "dosbox", "openbor", "easyrpg", "amiberry", "gzdoom",
];

/// The kind of one stream (`STREAM_KINDS`), from its program's binary or, without one, its application name.
fn stream_kind(binary: Option<&str>, application: Option<&str>) -> &'static str {
    let name = binary.or(application).unwrap_or("").trim().to_ascii_lowercase();
    let name = name.rsplit('/').next().unwrap_or("");
    if name == "pocket-ui" || name.starts_with("pocket-ui-") {
        "pocket-ui"
    } else if name == "pocket-core" || name == "pocket_core" || name.starts_with("pocket-core-") {
        "pocket-core"
    } else if name == "retroarch" || name.starts_with("retroarch") {
        "retroarch"
    } else if STANDALONE_PROGRAMS.iter().any(|p| name.starts_with(p)) {
        "standalone"
    } else {
        "other-stream"
    }
}

/// PipeWire and WirePlumber drop-in files known by name: a fix a pocket-ui page or a card ships. Any other file is
/// counted as `other-file`, never named (a user's own file name can say anything).
const KNOWN_AUDIO_FILES: &[&str] = &["10-rg556-quantum.conf"];

/// "none", or how many of each kind in a fixed order: "3 (pocket-ui 2, other-stream 1)".
fn counted(kinds: &[&str]) -> String {
    if kinds.is_empty() {
        return "none".into();
    }
    let mut order: Vec<&str> = STREAM_KINDS.to_vec();
    order.extend(KNOWN_AUDIO_FILES);
    order.push("other-file");
    let parts: Vec<String> = order.iter().filter_map(|k| {
        let n = kinds.iter().filter(|x| *x == k).count();
        (n > 0).then(|| format!("{k} {n}"))
    }).collect();
    format!("{} ({})", kinds.len(), parts.join(", "))
}

enum Message {
    Start,
    Wake,
    Stop,
}
/// One UI lifetime, including games and standalones. Stop explicitly before process::exit.
pub struct Keeper {
    tx: Sender<Message>,
    stop: Arc<AtomicBool>,
    worker: Option<std::thread::JoinHandle<()>>,
}
fn card_mixer() -> bool {
    crate::card_host::here()
}

#[cfg(all(test, target_os = "linux", feature = "brick"))]
#[test]
fn paperplane_mixer() {
    crate::paperplane::check_hosts(|h| assert_eq!(card_mixer(), matches!(h, "baseos" | "paperplane")));
}

impl Keeper {
    pub fn start() -> Option<Self> {
        // ROCKNIX's H616 UCM and PipeWire only: BaseOS on the same H700 boards has neither (its `volume` shim owns the
        // chip's controls there).
        if std::env::var_os("POCKETUI_MOCK").is_some() || !crate::device::current().model.is_some_and(|m| m.is_h700()) || card_mixer() {
            return None;
        }
        let (tx, rx) = mpsc::channel();
        let stop_flag = Arc::new(AtomicBool::new(false));
        let worker_stop = stop_flag.clone();
        let start = tx.clone();
        crate::startup::after_first_frame("h700-volume-start", move || {
            let _ = start.send(Message::Start);
        });
        let worker = std::thread::Builder::new()
            .name("h700-volume".into())
            .spawn(move || {
                loop {
                    if worker_stop.load(Ordering::Acquire) {
                        return;
                    }
                    match rx.recv() {
                        Ok(Message::Start) => break,
                        Ok(Message::Wake) => {}
                        _ => return,
                    }
                }
                let path = "/usr/share/alsa/ucm2/Allwinner/sun4i-h616/HiFi.conf";
                if !affected_ucm_file(std::path::Path::new(path)) {
                    // Nothing is held silent at 0 % then: say so, a report about noise at zero starts here.
                    eprintln!("h700 volume: {path} is not the H616 UCM this worker knows; zero volume is left to PipeWire");
                    STATUS.store(Status::OtherUcm as u8, Ordering::Relaxed);
                    return;
                }
                STATUS.store(Status::WaitingForControls as u8, Ordering::Relaxed);
                let mut warned = false;
                let mut io = loop {
                    if worker_stop.load(Ordering::Acquire) {
                        return;
                    }
                    if let Some(io) = Real::open(worker_stop.clone()) {
                        break io;
                    }
                    if !warned {
                        eprintln!("h700 volume: waiting for validated Codec controls; hardware mute unverified");
                        warned = true;
                    }
                    match rx.recv_timeout(POLL) {
                        Ok(Message::Stop) | Err(RecvTimeoutError::Disconnected) => return,
                        _ => {}
                    }
                };
                let max_raw = diagnostic_ceiling(std::env::var("POCKETUI_H700_SPEAKER_MAX_RAW").ok().as_deref());
                let data_dir = std::path::PathBuf::from(std::env::var_os("POCKETUI_DATA")
                    .unwrap_or_else(|| "/storage/.config/pocket-ui".into()));
                let marker = data_dir.join("h700-volume-041");
                let mut session = Session::start(max_raw, &marker);
                let mut migration_warned = false;
                let mut repaired = REPAIR.load(Ordering::Relaxed);
                let mut route_repaired_seen = ROUTE_REPAIRED.load(Ordering::Relaxed);
                let mut cached: Option<Wish> = None;
                let mut wish_failures = 0u32;
                let mut last_silent: Option<bool> = None;
                let mut next_poll = Instant::now();
                let mut last_poll = next_poll;
                let mut active_until = next_poll;
                let mut stop = false;
                let mut bar = BarFeed::default();
                POLLING.store(true, Ordering::Relaxed);
                STATUS.store(Status::Running as u8, Ordering::Relaxed);
                while !stop && !worker_stop.load(Ordering::Acquire) {
                    let now = Instant::now();
                    let revision = REVISION.load(Ordering::Relaxed);
                    let route_repaired = ROUTE_REPAIRED.load(Ordering::Relaxed);
                    if route_repaired_seen != route_repaired {
                        route_repaired_seen = route_repaired;
                        session.force = true;
                        session.speaker_route_repaired = true;
                        next_poll = now;
                    }
                    if now >= next_poll {
                        let (next_wish, recovered) = poll_wish_with_recovery(
                            || wish_until(&worker_stop),
                            || crate::audio_route::recover_pipewire_if_dead_within(
                                "h700-volume-pactl",
                                crate::audio_route::PW_BACKGROUND_RECOVERY_BUDGET,
                                Some(&worker_stop),
                            ),
                            crate::audio_route::note_pipewire_healthy,
                            &worker_stop,
                            &mut wish_failures,
                        );
                        if worker_stop.load(Ordering::Acquire) {
                            break;
                        }
                        cached = next_wish;
                        if recovered {
                            session.force = true;
                        }
                        if let Some(w) = cached.as_ref() {
                            remember_read(w);
                        }
                        let silent = cached.as_ref().map(|w| w.silent());
                        if silent != last_silent {
                            last_silent = silent;
                            if silent.is_some() {
                                crate::ui_sound::recheck_mute();
                            }
                        }
                        last_poll = now;
                        next_poll = now + if now < active_until { ACTIVE_POLL } else { POLL };
                        feed_bar(&mut bar, now < active_until, cached.as_ref());
                    }
                    // After the poll: sleep's own mute, seen by it, must arrive as a repair, never as a new wish.
                    let repair = REPAIR.load(Ordering::Relaxed);
                    session.force |= repaired != repair;
                    repaired = repair;
                    session.game = GAME.load(Ordering::Relaxed);
                    session.pcm_open = pcm_open();
                    if let Some(wish) = cached.as_mut() {
                        session.update_at(&mut io, wish.clone(), revision, now);
                        if let Err(error) = session.save_migration(&marker) {
                            if !migration_warned {
                                eprintln!("h700 volume: could not remember 0.4.1 correction: {error}");
                                migration_warned = true;
                            }
                        }
                        if std::mem::take(&mut session.lifted) {
                            wish.muted = false;
                            remember_read(wish);
                        }
                        if std::mem::take(&mut session.route_repaired) {
                            session.force = true;
                            next_poll = Instant::now();
                        }
                        CLOCKED.store(session.clocked, Ordering::Relaxed);
                        if let Some(route) = session.route {
                            LIVE_ROUTE.store(encode_route(route), Ordering::Relaxed);
                            if !crate::volume_steps::allow_subfloor_night_steps(crate::device::current().model, route)
                                && crate::audio::night_step() > 0
                            {
                                crate::audio::set_night_step(0);
                                let night_dir = crate::volume_steps::night_volume_dir(&data_dir);
                                crate::volume_steps::save_night_step(&night_dir, 0);
                                let _ = crate::control::pocket_core("night-volume 0");
                            }
                        }
                    }
                    let deadline = if session.pending {
                        next_poll.min(Instant::now() + RAMP_STEP)
                    } else {
                        next_poll
                    };
                    match rx.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
                        Ok(Message::Stop) | Err(RecvTimeoutError::Disconnected) => stop = true,
                        Ok(Message::Wake) => {
                            active_until = Instant::now() + Duration::from_secs(1);
                            next_poll = next_poll.min((last_poll + ACTIVE_POLL).max(Instant::now()));
                        }
                        _ => {}
                    }
                    // Coalesce held-key notifications; never queue old percentages or one helper per message.
                    for message in rx.try_iter() {
                        match message {
                            Message::Stop => stop = true,
                            Message::Wake => {
                                active_until = Instant::now() + Duration::from_secs(1);
                                next_poll = next_poll.min((last_poll + ACTIVE_POLL).max(Instant::now()));
                            }
                            Message::Start => {}
                        }
                    }
                }
                POLLING.store(false, Ordering::Relaxed);
                LIVE_ROUTE.store(0, Ordering::Relaxed);
                STATUS.store(Status::Ended as u8, Ordering::Relaxed);
                forget_read();
                feed_bar(&mut bar, false, None);
                // The UI ends: whatever runs next (ROCKNIX's own frontend and the games it starts) may wait on the
                // clock, so zero volume is handed over clocked. With no stream open DAPM keeps the amplifier off.
                // Honor `worker_stop` on the final pactl probe so exit never blocks on a hung PipeWire daemon,
                // falling back to the last cached wish to hand off the codec via native ALSA.
                session.game = true;
                if wish_failures == 0 {
                    if let Some(wish) = wish_until(&worker_stop).or(cached) {
                        session.update_at(&mut io, wish, REVISION.load(Ordering::Relaxed), Instant::now());
                        session.restore(&mut io);
                    }
                }
            })
            .ok()?;
        *WAKE.lock().unwrap_or_else(|e| e.into_inner()) = Some(tx.clone());
        Some(Self { tx, stop: stop_flag, worker: Some(worker) })
    }
}
impl Drop for Keeper {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        WAKE.lock().unwrap_or_else(|e| e.into_inner()).take();
        let _ = self.tx.send(Message::Stop);
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A volume key over a pocket-core game: the level the worker reads after it reaches the game's bar at once, each
    /// change follows while the keys are in use, and nothing more once they rest (`key_activity_shown`).
    #[test]
    fn the_level_read_after_a_volume_key_reaches_the_game_bar() {
        let slot: Mutex<Option<Bar>> = Mutex::new(None);
        let fresh = AtomicBool::new(false);
        let shown = std::sync::Arc::new(Mutex::new(Vec::new()));
        let at = |percent, muted| Some(Wish { sink: SPEAKER.into(), percent, muted });
        let mut feed = BarFeed::default();
        let s = shown.clone();
        *slot.lock().unwrap() = Some(Box::new(move |pct| s.lock().unwrap().push(pct)));
        fresh.store(true, Ordering::Relaxed);
        // At 100 % a Vol+ changes nothing: the bar still shows the level once.
        for (percent, muted) in [(100, false), (100, false), (95, false), (95, false), (40, true)] {
            feed_bar_in(&slot, &fresh, &mut feed, true, at(percent, muted).as_ref());
        }
        feed_bar_in(&slot, &fresh, &mut feed, true, None);
        assert_eq!(*shown.lock().unwrap(), [100, 95, 0], "first read, then changes; muted reads 0");
        // The keys rest: the bar is let go, a later read (a standalone game's key) shows nothing.
        feed_bar_in(&slot, &fresh, &mut feed, false, at(50, false).as_ref());
        assert!(slot.lock().unwrap().is_none());
        feed_bar_in(&slot, &fresh, &mut feed, true, at(60, false).as_ref());
        assert_eq!(shown.lock().unwrap().len(), 3);
        // Without a running worker nobody would read the level: the caller is told so and reads it itself.
        assert!(!key_activity_shown(|_| {}));
    }
    const SPEAKER: &str = "alsa_output._sys_devices_platform_soc_5096000.codec_sound_card0.HiFi__Speaker__sink";
    const HEADPHONES: &str = "alsa_output._sys_devices_platform_soc_5096000.codec_sound_card0.HiFi__Headphones__sink";
    const CAPTURE: &str = include_str!("../testdata/audio/h616-muted-amixer.txt");
    const TOPOLOGY: &str = include_str!("../testdata/audio/h616-speaker-topology.txt");

    struct Fake {
        mixer: Mixer,
        writes: Vec<(Control, Raw)>,
        fail: Option<Control>,
        ignored: Option<Control>,
        readable: bool,
        now: Instant,
        /// PipeWire's mute of the codec sinks: both UCM devices use "Line Out" as PlaybackMixerElem, so ACP follows
        /// its switch, and WirePlumber stores what it shows (it survives a restart).
        sink_muted: bool,
        unmutes: usize,
        route_repairs: usize,
        repair_succeeds: bool,
    }
    impl Fake {
        fn playing() -> Self {
            Self {
                mixer: Mixer {
                    values: [[1; 2], [63; 2], [1; 2], [20; 2], [1; 2]],
                    jack: false,
                },
                writes: vec![],
                fail: None,
                ignored: None,
                readable: true,
                now: Instant::now(),
                sink_muted: false,
                unmutes: 0,
                route_repairs: 0,
                repair_succeeds: true,
            }
        }
        fn value(&self, c: Control) -> Raw {
            self.mixer.values[c.index()]
        }
        fn set(&mut self, c: Control, v: u8) {
            self.mixer.values[c.index()] = [v; 2];
        }
        fn audible(&self) -> bool {
            self.value(Control::Speaker) == [1; 2] && self.value(Control::DacOn).contains(&1)
                && self.value(Control::LineOn).contains(&1) && self.value(Control::Line)[0] >= 2
        }
    }
    impl Alsa for Fake {
        fn read(&mut self) -> Option<Mixer> {
            self.readable.then(|| self.mixer.clone())
        }
        fn write(&mut self, c: Control, value: Raw) -> bool {
            self.writes.push((c, value));
            if self.fail == Some(c) {
                return false;
            }
            if self.ignored != Some(c) {
                self.mixer.values[c.index()] = value;
                if c == Control::LineOn {
                    self.sink_muted = value == [0; 2];
                }
            }
            // Device DAPM connects Speaker to LINEOUT: both hardware gains are in the signal path.
            // fake_speaker_wiring_matches_the_device_capture binds this to the recorded amixer/DAPM fixture.
            true
        }
        fn unmute(&mut self, _: &str) -> bool {
            self.unmutes += 1;
            self.sink_muted = false;
            self.mixer.values[Control::LineOn.index()] = [1; 2];
            true
        }
        fn repair_speaker_route(&mut self) -> bool {
            self.route_repairs += 1;
            self.repair_succeeds
        }
    }
    fn apply(session: &mut Session, fake: &mut Fake, wish: Wish, revision: u64) {
        for _ in 0..=64 {
            fake.now += RAMP_STEP;
            let now = fake.now;
            session.update_at(fake, wish.clone(), revision, now);
            if !session.pending || fake.fail.is_some() || fake.ignored.is_some() || !fake.readable {
                break;
            }
        }
    }

    /// Like `apply`, with the wish's mute read from the fake PipeWire each tick, as the worker's poll does.
    fn apply_pw(session: &mut Session, fake: &mut Fake, sink: &str, percent: u8, revision: u64) {
        for _ in 0..=64 {
            fake.now += RAMP_STEP;
            let (now, muted) = (fake.now, fake.sink_muted);
            session.update_at(fake, Wish { sink: sink.into(), percent, muted }, revision, now);
            if !session.pending {
                break;
            }
        }
    }

    fn volume(p: u8) -> Wish {
        Wish {
            sink: SPEAKER.into(),
            percent: p,
            muted: false,
        }
    }

    #[test]
    fn speaker_applies_only_pipewires_curve_at_every_nonzero_level() {
        let (mut s, mut f) = (Session::default(), Fake::playing());
        // Device DAPM: Speaker <- LINEOUT. PipeWire already applies the cubic volume
        // through Line Out plus its software residual, upstream of the speaker.
        f.set(Control::Line, 31);
        apply(&mut s, &mut f, volume(100), 0);
        assert_eq!(f.value(Control::Dac), [63; 2]);
        for (percent, line_raw) in [(10, 2), (20, 4), (30, 11), (40, 16), (50, 19),
            (60, 23), (70, 25), (80, 28), (90, 30), (100, 31)] {
            // These Line Out readbacks are from the RG35XX Plus. The residual
            // completes PipeWire's requested gain between/below hardware steps.
            f.set(Control::Line, line_raw);
            apply(&mut s, &mut f, volume(percent), 0);
            let system_db = 60.0 * (f64::from(percent) / 100.0).log10();
            let line_db = -46.5 + f64::from(line_raw) * 1.5;
            let soft_db = system_db - line_db;
            let total_db = -73.08 + f64::from(f.value(Control::Dac)[0]) * 1.16 + line_db + soft_db;
            assert!((total_db - system_db).abs() < 0.001,
                "{percent}% must apply the system attenuation once: {total_db} dB");
            assert!(f.audible());
        }
        assert!(!f.writes.iter().any(|(c, _)| matches!(c, Control::Line | Control::LineOn)),
            "PipeWire keeps both Line Out controls");
        apply(&mut s, &mut f, volume(0), 1);
        assert!(!f.audible(), "zero still uses hardware mute");
    }

    /// On the Plus, turning either codec switch off stalls the PCM clock. RetroArch's blocking audio
    /// queue then stops Mario 64 immediately after "Init new dynarec", even with plenty of free RAM.
    #[test]
    fn zero_volume_keeps_n64_audio_clock_running_behind_line_out_mute() {
        let (mut s, mut f) = (Session { game: true, ..Session::default() }, Fake::playing());
        f.set(Control::Line, 0); // PipeWire's observed zero-volume hardware mute, before any power-on.
        apply(&mut s, &mut f, volume(0), 0);
        assert!(!f.audible(), "Line Out at zero still silences the serial speaker path");
        assert_eq!(f.value(Control::Dac), [0; 2], "keep the extra DAC attenuation");
        assert_eq!(f.value(Control::DacOn), [1; 2], "RetroArch must still drain its audio queue");
        assert_eq!(f.value(Control::Speaker), [1; 2], "the H700 PCM clock needs the speaker route");
        assert_eq!(f.value(Control::Line), [0; 2], "never raise PipeWire's mute");
        s.restore(&mut f);
        assert!(!f.audible(), "exit cannot undo zero volume");
    }

    /// Reported on an RG40XX V: "static noise even when volume is set to zero and moving around the menu with dpad
    /// produces faint ticks". Measured on the RG35XX Plus: the amplifier's enable (`allwinner,pa`) follows the DAPM
    /// Speaker widget, so with Speaker Switch on every open stream powers it, also at 0 %. With Speaker Switch off no
    /// endpoint is left: DAPM drops DAC Enable and the PCM stalls (aplay: write error, hw_ptr stuck). So the clock is
    /// a game's need only: on the shelf zero volume powers the whole route off, and a game turns it back on.
    #[test]
    fn zero_volume_on_the_shelf_powers_the_speaker_route_off_and_a_game_clocks_it() {
        let (mut s, mut f) = (Session::default(), Fake::playing());
        f.set(Control::Line, 0); // PipeWire's zero-volume Line Out mute, read back.
        apply(&mut s, &mut f, volume(0), 0);
        assert_eq!(f.value(Control::Speaker), [0; 2], "no stream on the shelf may power the amplifier at 0 %");
        assert_eq!(f.value(Control::DacOn), [0; 2]);
        assert_eq!(f.value(Control::Dac), [0; 2]);
        assert_eq!(f.value(Control::Line), [0; 2], "never raise PipeWire's mute");
        // A game starts at 0 %, with no new volume wish: its blocking audio queue needs the clock.
        s.game = true;
        apply(&mut s, &mut f, volume(0), 0);
        assert_eq!(f.value(Control::Speaker), [1; 2], "the H700 PCM clock needs the speaker route in a game");
        assert_eq!(f.value(Control::DacOn), [1; 2]);
        assert_eq!(f.value(Control::Dac), [0; 2], "with the extra DAC attenuation");
        assert!(!f.audible());
        // Back on the shelf, still no new wish: off again.
        s.game = false;
        apply(&mut s, &mut f, volume(0), 0);
        assert_eq!(f.value(Control::Speaker), [0; 2], "the shelf powers the route off again");
        assert_eq!(f.value(Control::DacOn), [0; 2]);
        // Volume up on the shelf: sound again, at PipeWire's curve.
        f.set(Control::Line, 19);
        apply(&mut s, &mut f, volume(50), 1);
        assert!(f.audible(), "a deliberate volume step brings the speaker back");
        assert_eq!(f.value(Control::Dac), [SPEAKER_MAX_RAW; 2]);
        // And down to 0 % again on the shelf: off, not merely attenuated.
        f.set(Control::Line, 0);
        apply(&mut s, &mut f, volume(0), 2);
        assert_eq!(f.value(Control::Speaker), [0; 2]);
        assert_eq!(f.value(Control::DacOn), [0; 2]);
        s.restore(&mut f);
        assert_eq!(f.value(Control::Speaker), [0; 2], "exit cannot undo zero volume");
    }

    /// RG40XX V, static at 0 %: with the route already off on the shelf, any stream opening later (a menu sound on a
    /// guess, another program) powered Speaker Switch and DAC Playback Switch back on, and with them the amplifier,
    /// for as long as PipeWire kept the PCM open. An open stream now only holds a route that is still on.
    #[test]
    fn a_stream_opening_after_zero_switched_the_route_off_does_not_power_it_back_on() {
        let (mut s, mut f) = (Session::default(), Fake::playing());
        f.set(Control::Line, 0);
        apply(&mut s, &mut f, volume(0), 0);
        assert_eq!(f.value(Control::Speaker), [0; 2]);
        s.pcm_open = true;
        for _ in 0..3 {
            apply(&mut s, &mut f, volume(0), 0);
        }
        assert_eq!(f.value(Control::Speaker), [0; 2], "a later stream on the shelf does not wake the amplifier");
        assert_eq!(f.value(Control::DacOn), [0; 2]);
        // A game still gets its clock, and the stream it leaves open holds it after it ends until the PCM closes.
        s.game = true;
        apply(&mut s, &mut f, volume(0), 0);
        assert_eq!((f.value(Control::Speaker), f.value(Control::DacOn)), ([1; 2], [1; 2]));
        s.game = false;
        apply(&mut s, &mut f, volume(0), 0);
        assert_eq!(f.value(Control::Speaker), [1; 2], "the game's stream is still open: held");
        s.pcm_open = false;
        apply(&mut s, &mut f, volume(0), 0);
        assert_eq!((f.value(Control::Speaker), f.value(Control::DacOn)), ([0; 2], [0; 2]), "closed: off");
    }

    /// RG40XX V, static at 0 %: with the route off and the wish unchanged, a UCM device enable (port or profile change,
    /// PipeWire restart) put Speaker Switch on and DAC 63 back, and the worker returned before looking at the mixer,
    /// every poll, for as long as the wish stayed the same. It is switched off again on the next poll, with no new
    /// wish; a game's clocked route and a nonzero volume are left as they are.
    #[test]
    fn zero_volume_on_the_shelf_switches_a_route_turned_back_on_from_outside_off_again() {
        let (mut s, mut f) = (Session::default(), Fake::playing());
        f.set(Control::Line, 0);
        apply(&mut s, &mut f, volume(0), 0);
        assert_eq!(f.value(Control::Speaker), [0; 2]);
        for (speaker, dac_on, dac) in [(1, 0, 63), (1, 1, 63), (0, 1, 0), (0, 0, 63)] {
            // UCM's Speaker EnableSequence: DAC 63, Speaker Switch on (and DAC Playback Switch from the boot sequence).
            f.set(Control::Speaker, speaker);
            f.set(Control::DacOn, dac_on);
            f.set(Control::Dac, dac);
            apply(&mut s, &mut f, volume(0), 0);
            assert_eq!(
                [f.value(Control::Speaker), f.value(Control::DacOn), f.value(Control::Dac)],
                [[0; 2]; 3],
                "same wish, route back on from outside ({speaker}, {dac_on}, {dac}): off again on the next poll"
            );
        }
        // Nothing to do once it is off: no write per poll.
        f.writes.clear();
        for _ in 0..5 {
            apply(&mut s, &mut f, volume(0), 0);
        }
        assert!(f.writes.is_empty(), "no writes while the route stays off: {:?}", f.writes);
        // A game's clock is not fought: it needs Speaker and DAC Playback Switch on at 0 %.
        s.game = true;
        apply(&mut s, &mut f, volume(0), 0);
        assert_eq!(f.value(Control::Speaker), [1; 2]);
        f.writes.clear();
        apply(&mut s, &mut f, volume(0), 0);
        assert!(f.writes.is_empty(), "the clocked route stays as it is");
        // And at a nonzero volume an outside edit stays the user's (`external_edits_are_left_alone_until_...`).
        s.game = false;
        f.set(Control::Line, 19);
        apply(&mut s, &mut f, volume(50), 1);
        f.set(Control::Speaker, 0);
        f.writes.clear();
        apply(&mut s, &mut f, volume(50), 1);
        assert!(f.writes.is_empty());
    }

    /// The report's streams: a stream's own name can be a game title or a user's word ("Ys", a network name), short
    /// enough to pass every later filter. Only the kind is reported.
    #[test]
    fn report_names_streams_only_by_kind() {
        for (binary, application, kind) in [
            (Some("pocket-ui"), None, "pocket-ui"),
            (None, Some("pocket-ui"), "pocket-ui"),
            (Some("pocket-core"), Some("Ys"), "pocket-core"),
            (Some("/usr/bin/retroarch"), None, "retroarch"),
            (Some("PPSSPPSDL"), None, "standalone"),
            (Some("dolphin-emu-nogui"), None, "standalone"),
            (None, Some("Ys"), "other-stream"),
            (Some("alice-laptop"), None, "other-stream"),
            (Some("pocket-uix"), None, "other-stream"),
            (None, None, "other-stream"),
        ] {
            assert_eq!(stream_kind(binary, application), kind, "{binary:?} {application:?}");
        }
        assert_eq!(counted(&[]), "none");
        assert_eq!(counted(&["other-stream", "pocket-ui", "pocket-ui"]), "3 (pocket-ui 2, other-stream 1)");
        assert_eq!(counted(&["other-file", "10-rg556-quantum.conf"]), "2 (10-rg556-quantum.conf 1, other-file 1)");
    }

    /// The UI sound's fallback for an unanswered `pactl`: only the worker's read of the codec's own sink. A read of a
    /// Bluetooth sink, or an audible one older than `READ_FRESH` (the player may have switched outputs or levels
    /// since), left a stream closed at a level that was audible, or opened one at 0 % on the codec.
    #[test]
    fn the_mute_fallback_is_a_fresh_read_of_the_codec_sink_only() {
        let now = Instant::now();
        let read = |internal, silent, age_ms| Some(LastRead { at: now - Duration::from_millis(age_ms), internal, silent });
        assert_eq!(read_fallback(read(true, true, 0), true, now), Some(true), "codec at 0 %, just read: silent");
        assert_eq!(read_fallback(read(true, false, 400), true, now), Some(false), "codec audible, just read");
        assert_eq!(read_fallback(read(true, true, READ_FRESH.as_millis() as u64), true, now), Some(true));
        assert_eq!(read_fallback(read(true, false, READ_FRESH.as_millis() as u64 + 1), true, now), None, "stale audible: unknown");
        assert_eq!(read_fallback(read(false, true, 0), true, now), None, "a Bluetooth sink's level says nothing");
        assert_eq!(read_fallback(read(false, false, 0), true, now), None);
        assert_eq!(read_fallback(read(true, true, 0), false, now), None, "no worker running");
        assert_eq!(read_fallback(None, true, now), None);
        let at = |sink: &str| Wish { sink: sink.into(), percent: 0, muted: false }.internal();
        assert!(at(SPEAKER) && at(HEADPHONES) && !at("bluez_output.AC_80_0A_12_34_56.1"));
    }

    /// RG40XX V at 0 % with `pactl` gone for longer (a PipeWire restart): the worker's own reads failed too, its last
    /// silent read aged out after 1.5 s, every D-pad press counted as audible again and opened the codec's PCM, and
    /// each stream powered a route a UCM enable had switched back on (hiss for as long as the presses went on). A
    /// silent read of the codec stands until the worker reads again or a volume key or sleep forgets it.
    #[test]
    fn a_silent_codec_read_stands_through_a_long_pactl_outage() {
        let now = Instant::now();
        let read = |internal, silent, age_ms| Some(LastRead { at: now - Duration::from_millis(age_ms), internal, silent });
        for age_ms in [READ_FRESH.as_millis() as u64 + 1, 10_000, 600_000] {
            assert_eq!(read_fallback(read(true, true, age_ms), true, now), Some(true), "0 % read {age_ms} ms ago: silent");
            assert!(!crate::ui_sound::audible_or_last_read(None, read_fallback(read(true, true, age_ms), true, now)), "no stream at 0 %");
            // Normal sound is untouched: an old audible read stays unknown (audible), a Bluetooth read says nothing.
            assert_eq!(read_fallback(read(true, false, age_ms), true, now), None);
            assert!(crate::ui_sound::audible_or_last_read(None, read_fallback(read(true, false, age_ms), true, now)));
            assert_eq!(read_fallback(read(false, true, age_ms), true, now), None);
        }
        assert_eq!(read_fallback(read(true, true, 600_000), false, now), None, "no worker: unknown stays audible");
        // A real answer always wins over the fallback.
        assert!(crate::ui_sound::audible_or_last_read(Some((40, false)), Some(true)));
    }

    /// A UCM device enable (Speaker Switch on, DAC 63) in the same poll as a game starting at 0 %: the outside edit
    /// was taken as the user's, the silent branch powered the route off and the update still recorded it as clocked,
    /// so every later poll skipped it and the game's blocking audio queue waited on a stopped clock (N64 hangs). The
    /// game gets its clock, and clocked is only ever recorded for a mixer that really is.
    #[test]
    fn a_ucm_reset_in_the_poll_a_game_starts_at_zero_still_clocks_the_route() {
        let clock = |f: &Fake| [f.value(Control::Speaker), f.value(Control::DacOn), f.value(Control::Dac)];
        let (mut s, mut f) = (Session::default(), Fake::playing());
        f.set(Control::Line, 0);
        apply(&mut s, &mut f, volume(0), 0);
        assert_eq!(clock(&f), [[0; 2]; 3], "off on the shelf");
        f.set(Control::Speaker, 1);
        f.set(Control::DacOn, 1);
        f.set(Control::Dac, 63);
        s.game = true;
        s.pcm_open = true;
        apply(&mut s, &mut f, volume(0), 0);
        assert_eq!(clock(&f), [[1; 2], [1; 2], [0; 2]], "the game's clock, with the DAC at its mute");
        assert!(s.clocked && !s.yielded);
        for _ in 0..5 {
            apply(&mut s, &mut f, volume(0), 0);
            assert_eq!(clock(&f), [[1; 2], [1; 2], [0; 2]], "later polls keep it");
        }
        // The other way round under a running game, same wish: a UCM disable (or a reset that leaves the route off).
        for (speaker, dac_on) in [(0, 0), (0, 1), (1, 0)] {
            f.set(Control::Speaker, speaker);
            f.set(Control::DacOn, dac_on);
            apply(&mut s, &mut f, volume(0), 0);
            assert_eq!(clock(&f), [[1; 2], [1; 2], [0; 2]], "route off under a game ({speaker}, {dac_on}): clocked again");
        }
        // A write that does not take: never recorded as clocked, retried on the next tick.
        f.set(Control::DacOn, 0);
        f.fail = Some(Control::DacOn);
        let now = f.now + RAMP_STEP;
        s.update_at(&mut f, volume(0), 0, now);
        assert!(!s.clocked && s.pending, "a failed clock write is not clocked");
        f.fail = None;
        apply(&mut s, &mut f, volume(0), 0);
        assert!(s.clocked);
        assert_eq!(clock(&f), [[1; 2], [1; 2], [0; 2]]);
        // Headphones in: their route clocks the game without the speaker.
        f.mixer.jack = true;
        apply(&mut s, &mut f, volume(0), 0);
        assert_eq!(clock(&f), [[0; 2], [1; 2], [0; 2]]);
        assert!(s.clocked);
        f.set(Control::DacOn, 0);
        apply(&mut s, &mut f, volume(0), 0);
        assert_eq!(f.value(Control::DacOn), [1; 2], "headphone clock lost under the game: back on");
    }

    /// RG40XX V at 0 % on the shelf, route off: a UCM device enable (Speaker Switch and DAC Playback Switch on, DAC
    /// 63) while a stream had the PCM open was taken for a route still on and held, and once held it stayed clocked,
    /// with the amplifier powered and no game, for as long as streams kept opening. Only a route the worker clocked
    /// itself or one an audible wish left on is held; a stray one is switched off with the stream open.
    #[test]
    fn a_ucm_enable_under_an_open_stream_at_zero_is_switched_off_not_held() {
        let route = |f: &Fake| [f.value(Control::Speaker), f.value(Control::DacOn), f.value(Control::Dac)];
        let (mut s, mut f) = (Session::default(), Fake::playing());
        f.set(Control::Line, 0);
        apply(&mut s, &mut f, volume(0), 0);
        assert_eq!(route(&f), [[0; 2]; 3], "off on the shelf");
        s.pcm_open = true;
        for _ in 0..3 {
            f.set(Control::Speaker, 1);
            f.set(Control::DacOn, 1);
            f.set(Control::Dac, 63);
            apply(&mut s, &mut f, volume(0), 0);
            assert_eq!(route(&f), [[0; 2]; 3], "stray route under an open stream: off again, not held");
            assert!(!s.clocked, "nothing holds it");
        }
        // The held cases stay: an audible wish that left the route on, turned down to 0 % with a stream open ...
        let (mut s, mut f) = (Session::default(), Fake::playing());
        f.set(Control::Line, 19);
        apply(&mut s, &mut f, volume(50), 0);
        s.pcm_open = true;
        f.set(Control::Line, 0);
        apply(&mut s, &mut f, volume(0), 1);
        assert_eq!(route(&f), [[1; 2], [1; 2], [0; 2]], "turned down under an open stream: held, inaudibly");
        s.pcm_open = false;
        apply(&mut s, &mut f, volume(0), 1);
        assert_eq!(route(&f), [[0; 2]; 3], "closed: off");
        // ... and a game's clock with the stream it leaves open (`a_stream_opening_after_zero_...`).
    }

    /// N64 at 0 %, after a wake: sleep sends no volume kick at 0 % on the H700 (it would read as a wish for sound), and
    /// the codec reset left Line Out above zero. The worker took that for "PipeWire has not muted yet" and powered the
    /// route off under the running game: its blocking audio queue lost the clock. Now it mutes Line Out's volume itself
    /// and keeps the route clocked, inaudibly; the same after a reset under a game already clocked, same wish.
    #[test]
    fn a_wake_that_leaves_line_out_up_at_zero_keeps_the_game_clocked_and_mutes_line_out() {
        let clock = |f: &Fake| [f.value(Control::Line), f.value(Control::Speaker), f.value(Control::DacOn), f.value(Control::Dac)];
        let (mut s, mut f) = (Session { game: true, ..Session::default() }, Fake::playing());
        f.set(Control::Line, 0);
        apply(&mut s, &mut f, volume(0), 0);
        assert!(s.clocked);
        // The wake: the codec comes back with its defaults, sleep's repair forces an update with the same wish.
        f.set(Control::Line, 31);
        f.set(Control::Speaker, 1);
        f.set(Control::DacOn, 1);
        f.set(Control::Dac, 63);
        s.force = true;
        apply(&mut s, &mut f, volume(0), 0);
        assert_eq!(clock(&f), [[0; 2], [1; 2], [1; 2], [0; 2]], "clocked, Line Out and DAC at their mute");
        assert!(s.clocked && !f.audible());
        let line_at = f.writes.iter().position(|w| *w == (Control::Line, [0; 2])).expect("Line Out muted");
        assert!(f.writes[line_at + 1..].iter().all(|(c, _)| *c != Control::Line), "Line Out written once: {:?}", f.writes);
        assert!(s.owned[Control::Line.index()].is_none(), "PipeWire's level, not the worker's");
        // A reset under the game with no repair at all (same wish, no force): noticed on the next poll.
        for (line, speaker, dac_on) in [(31, 1, 1), (20, 0, 0), (2, 1, 0)] {
            f.set(Control::Line, line);
            f.set(Control::Speaker, speaker);
            f.set(Control::DacOn, dac_on);
            apply(&mut s, &mut f, volume(0), 0);
            assert_eq!(clock(&f), [[0; 2], [1; 2], [1; 2], [0; 2]], "reset ({line}, {speaker}, {dac_on}): clocked again");
        }
        // Speaker silent before it is powered: Line Out comes first when the route was off.
        let (mut s, mut f) = (Session { game: true, ..Session::default() }, Fake::playing());
        f.set(Control::Line, 31);
        f.set(Control::Speaker, 0);
        f.set(Control::DacOn, 0);
        apply(&mut s, &mut f, volume(0), 0);
        let first = |c: Control, v: u8| f.writes.iter().position(|w| *w == (c, [v; 2])).unwrap();
        assert!(first(Control::Line, 0) < first(Control::Speaker, 1) && first(Control::Line, 0) < first(Control::DacOn, 1));
        // A PipeWire level later (the player turns it up in the game) is a wish, never an edit the worker fights.
        f.set(Control::Line, 19);
        apply(&mut s, &mut f, volume(50), 1);
        assert!(!s.yielded && f.audible() && f.value(Control::Line) == [19; 2]);
        // On the shelf nothing changes: without a game Line Out is PipeWire's to mute, the route goes off.
        let (mut s, mut f) = (Session::default(), Fake::playing());
        f.set(Control::Line, 31);
        apply(&mut s, &mut f, volume(0), 0);
        assert_eq!(clock(&f), [[31; 2], [0; 2], [0; 2], [0; 2]]);
    }

    /// Volume down to 0 % on the shelf while a UI stream is still open: powering the route off now would stall it
    /// (measured: hw_ptr stops). The route stays clocked until the PCM is closed, then goes off.
    #[test]
    fn zero_volume_on_the_shelf_waits_for_an_open_stream_to_close_before_powering_off() {
        let (mut s, mut f) = (Session { pcm_open: true, ..Session::default() }, Fake::playing());
        f.set(Control::Line, 0);
        apply(&mut s, &mut f, volume(0), 0);
        assert_eq!(f.value(Control::Speaker), [1; 2], "an open stream keeps its clock");
        assert_eq!(f.value(Control::DacOn), [1; 2]);
        assert_eq!(f.value(Control::Dac), [0; 2]);
        s.pcm_open = false;
        apply(&mut s, &mut f, volume(0), 0);
        assert_eq!(f.value(Control::Speaker), [0; 2], "nothing plays: off");
        assert_eq!(f.value(Control::DacOn), [0; 2]);
    }

    #[test]
    fn zero_volume_mutes_line_out_before_enabling_clock() {
        let (mut s, mut f) = (Session { game: true, ..Session::default() }, Fake::playing());
        // The sink wish can arrive before PipeWire has written Line Out: the game's clock waits on no one, Line Out is
        // muted first.
        apply(&mut s, &mut f, volume(0), 0);
        assert_eq!(f.value(Control::Line), [0; 2]);
        assert_eq!(f.value(Control::DacOn), [1; 2]);
        assert_eq!(f.value(Control::Speaker), [1; 2]);
        assert!(!f.audible());
        // A Line Out write that does not take: nothing is powered, retried on the next tick.
        let (mut s, mut f) = (Session { game: true, ..Session::default() }, Fake::playing());
        f.set(Control::DacOn, 0);
        f.set(Control::Speaker, 0);
        f.fail = Some(Control::Line);
        apply(&mut s, &mut f, volume(0), 0);
        assert!(!s.clocked && !f.audible());
        assert_eq!((f.value(Control::Speaker), f.value(Control::DacOn)), ([0; 2], [0; 2]));
        f.fail = None;
        apply(&mut s, &mut f, volume(0), 0); // Same wish: retried.
        assert_eq!((f.value(Control::Line), f.value(Control::Speaker), f.value(Control::DacOn)), ([0; 2], [1; 2], [1; 2]));
        assert!(s.clocked && !f.audible());
        // A later power-off from outside under the running game (a UCM device disable, an amixer edit) would stop the
        // clock its audio queue waits on: at 0 % the route is clocked again, inaudibly (Line Out muted, DAC at 0).
        f.set(Control::Speaker, 0);
        f.set(Control::DacOn, 0);
        apply(&mut s, &mut f, volume(0), 0);
        assert_eq!((f.value(Control::Speaker), f.value(Control::DacOn), f.value(Control::Dac)), ([1; 2], [1; 2], [0; 2]));
        assert!(!f.audible());
        // Once clocked, nothing is written per poll.
        f.writes.clear();
        apply(&mut s, &mut f, volume(0), 0);
        assert!(f.writes.is_empty(), "no writes while the clock stands: {:?}", f.writes);
    }

    #[test]
    fn zero_volume_clock_turns_the_speaker_off_first_with_headphones_even_when_the_dac_write_fails() {
        let (mut s, mut f) = (Session { game: true, ..Session::default() }, Fake::playing());
        f.set(Control::Line, 0);
        f.mixer.jack = true;
        f.fail = Some(Control::Dac);
        apply(&mut s, &mut f, Wish { sink: HEADPHONES.into(), percent: 0, muted: false }, 0);
        assert_eq!(f.value(Control::Speaker), [0; 2], "the speaker is off before any gain write can fail");
    }

    #[test]
    fn zero_volume_keeps_headphones_silent_and_a_sleep_mute_powers_down() {
        let (mut s, mut f) = (Session { game: true, ..Session::default() }, Fake::playing());
        f.set(Control::Line, 0);
        f.mixer.jack = true;
        let mut wish = volume(0);
        wish.sink = HEADPHONES.into();
        apply(&mut s, &mut f, wish.clone(), 0);
        assert_eq!(f.value(Control::Speaker), [0; 2]);
        assert_eq!(f.value(Control::DacOn), [1; 2]);
        assert!(!f.audible());
        // Sleep's brief sink mute must retain the existing power-down behavior.
        wish.muted = true;
        s.force = true;
        apply(&mut s, &mut f, wish, 0);
        assert_eq!(f.value(Control::DacOn), [0; 2]);
        assert_eq!(f.value(Control::Speaker), [0; 2]);
    }

    #[test]
    fn silent_lab_ceiling_cannot_be_raised_by_volume_keys_or_exceed_the_production_limit() {
        assert_eq!(diagnostic_ceiling(Some("1")), Some(1));
        assert_eq!(diagnostic_ceiling(Some(&(SPEAKER_MAX_RAW + 1).to_string())), None);
        for invalid in ["0", "255", "invalid"] {
            assert_eq!(diagnostic_ceiling(Some(invalid)), None);
        }
        let (mut s, mut f) = (Session { max_raw: Some(1), ..Session::default() }, Fake::playing());
        for (revision, percent) in [35, 40, 55, 100, 5].into_iter().enumerate() {
            apply(&mut s, &mut f, volume(percent), revision as u64);
            assert_eq!(f.value(Control::Dac), [1; 2]);
            assert!(f.audible(), "enabled PCM path with silent digital source is a lab responsibility");
        }
    }

    #[test]
    fn volume_keys_and_quick_settings_leave_system_gain_to_pipewire() {
        let (mut s, mut f) = (Session::default(), Fake::playing());
        apply(&mut s, &mut f, volume(100), 0);
        assert_eq!(f.value(Control::Dac), [63; 2]);
        assert_eq!(f.value(Control::Line), [20; 2]); // PipeWire's attenuation is retained.
        let line = f.value(Control::Line);
        f.writes.clear();
        apply(&mut s, &mut f, volume(50), 0); // ROCKNIX volume key: observed sink changed.
        assert_eq!(f.value(Control::Dac), [63; 2]);
        apply(&mut s, &mut f, volume(10), 1); // Quick settings: explicit request.
        assert_eq!(f.value(Control::Dac), [63; 2]);
        assert!(f.writes.is_empty(), "volume changes leave the DAC at unity");
        assert_eq!(f.value(Control::Line), line);
        assert!(f.audible());
        let original = f.value(Control::Dac);
        s.restore(&mut f);
        assert_eq!(f.value(Control::Dac), original, "exit cannot undo volume-down");
    }

    #[test]
    fn zero_and_mute_silence_the_speaker_without_persisting_a_sink_mute() {
        for muted in [false, true] {
            let (mut s, mut f) = (Session::default(), Fake::playing());
            let mut w = volume(if muted { 60 } else { 0 });
            if muted {
                // The only sink mute pocket-ui makes on H700: sleep's, for a game's last moment before a power off.
                apply(&mut s, &mut f, volume(60), 0);
                w.muted = true;
                s.force = true;
            }
            apply(&mut s, &mut f, w, 0);
            assert!(!f.audible());
            assert_eq!(f.value(Control::Dac), [0; 2]);
            assert_eq!(f.value(Control::DacOn), [0; 2]);
            assert_eq!(f.value(Control::LineOn), [1; 2], "Line Out's switch is PipeWire's sink mute: never ours");
            s.restore(&mut f);
            assert!(!f.audible(), "exit must stay silent");
            apply(&mut s, &mut f, volume(15), 1);
            assert!(f.audible(), "deliberate volume/unmute can restore sound");
            assert_eq!(f.value(Control::Dac)[0], 63);
            assert!(!f.writes.iter().any(|(c, _)| *c == Control::LineOn));
        }
    }

    #[test]
    fn attaching_to_existing_hardware_mute_never_turns_it_on() {
        let (mut s, mut f) = (Session::default(), Fake::playing());
        f.set(Control::Speaker, 0);
        f.set(Control::DacOn, 0);
        f.set(Control::Dac, 0);
        apply(&mut s, &mut f, volume(60), 0);
        assert!(f.writes.is_empty());
        apply(&mut s, &mut f, volume(60), 0);
        assert!(!f.audible());
        apply(&mut s, &mut f, volume(65), 0);
        assert!(f.audible());
    }

    #[test]
    fn jack_insertion_silences_speaker_before_headphone_gain_and_unplug_caps_ucm_reset() {
        let (mut s, mut f) = (Session { max_raw: Some(48), ..Session::default() }, Fake::playing());
        apply(&mut s, &mut f, volume(40), 0);
        f.writes.clear();
        f.mixer.jack = true; // Physical jack arrives before PipeWire changes the default sink.
        apply(&mut s, &mut f, volume(40), 0);
        assert!(!f.audible());
        assert_eq!(f.writes[0], (Control::Speaker, [0; 2]));
        assert_eq!(f.value(Control::Dac), [63; 2]);
        assert_eq!(f.value(Control::Line), [20; 2]);
        let mut hp = volume(40);
        hp.sink = HEADPHONES.into();
        apply(&mut s, &mut f, hp.clone(), 0);
        // With no UCM reset, lower our headphone gain in one write BEFORE re-enabling the speaker.
        f.mixer.jack = false;
        f.writes.clear();
        f.now += Duration::from_secs(3);
        let now = f.now;
        s.update_at(&mut f, volume(40), 0, now);
        assert_eq!(f.writes[0], (Control::Dac, [48; 2]));
        assert!(f.audible());
        f.mixer.jack = true;
        apply(&mut s, &mut f, hp.clone(), 0);
        // UCM reenables Speaker and resets DAC to 63 when unplugging. Limit it even though UCM changed ownership.
        f.mixer.jack = false;
        f.set(Control::Speaker, 1);
        f.set(Control::Dac, 63);
        apply(&mut s, &mut f, volume(40), 0);
        assert_eq!(f.value(Control::Dac)[0], 48);
        assert!(f.audible());
    }

    #[test]
    fn mute_survives_jack_route_changes_in_both_orders() {
        let (mut s, mut f) = (Session::default(), Fake::playing());
        apply(&mut s, &mut f, volume(0), 0);
        for (jack, sink) in [(false, HEADPHONES), (true, HEADPHONES), (false, HEADPHONES), (false, SPEAKER)] {
            f.mixer.jack = jack;
            f.set(Control::Dac, 63);
            f.set(Control::Speaker, 1);
            f.set(Control::DacOn, 1);
            let mut w = volume(0);
            w.sink = sink.into();
            apply(&mut s, &mut f, w, 0);
            assert!(!f.audible());
            assert_eq!(f.value(Control::DacOn), [0; 2]);
        }
    }

    #[test]
    fn external_edits_are_left_alone_until_a_new_volume_request() {
        let (mut s, mut f) = (Session::default(), Fake::playing());
        apply(&mut s, &mut f, volume(70), 0);
        f.set(Control::Dac, 4);
        f.set(Control::Speaker, 0);
        f.writes.clear();
        for _ in 0..10 {
            apply(&mut s, &mut f, volume(70), 0);
        }
        s.restore(&mut f);
        assert!(f.writes.is_empty(), "no watchdog or stale restore against the user's amixer");
        apply(&mut s, &mut f, volume(75), 0);
        assert!(f.audible());
        assert_eq!(f.value(Control::Dac), [speaker_dac(75); 2]);
    }

    #[test]
    fn other_outputs_never_borrow_their_volume_for_the_codec() {
        for sink in [
            "bluez_output.example.1",
            "alsa_output.usb-Test",
            "alsa_output.hdmi",
            "",
            "alsa_output.unknown.HiFi__Speaker__sink",
        ] {
            let (mut s, mut f) = (Session::default(), Fake::playing());
            let mut w = volume(100);
            w.sink = sink.into();
            apply(&mut s, &mut f, w.clone(), 0);
            assert!(f.writes.is_empty());
            apply(&mut s, &mut f, volume(20), 0);
            apply(&mut s, &mut f, w, 1);
            assert!(!f.audible());
            f.writes.clear();
            s.restore(&mut f);
            assert!(f.writes.is_empty());
        }
    }

    #[test]
    fn restore_is_conditional_and_restores_only_successful_writes() {
        let (mut s, mut f) = (Session { max_raw: Some(50), ..Session::default() }, Fake::playing());
        f.set(Control::Dac, 52);
        let original = f.mixer.clone();
        apply(&mut s, &mut f, volume(50), 0);
        s.restore(&mut f);
        assert_eq!(f.mixer, original);
        for ignored in [false, true] {
            let (mut s, mut f) = (Session { max_raw: Some(50), ..Session::default() }, Fake::playing());
            if ignored {
                f.ignored = Some(Control::Dac);
            } else {
                f.fail = Some(Control::Dac);
            }
            apply(&mut s, &mut f, volume(50), 0);
            f.writes.clear();
            s.restore(&mut f);
            assert!(f.writes.is_empty());
        }
    }

    #[test]
    fn wake_preserves_an_external_dac_reduction_after_starting_at_unity() {
        let (mut s, mut f) = (Session::default(), Fake::playing());
        apply(&mut s, &mut f, volume(50), 0);
        assert!(f.writes.is_empty(), "a startup at unity leaves DAC ownership alone");
        f.set(Control::Dac, 40);
        s.force = true;
        apply(&mut s, &mut f, volume(50), 0);
        assert_eq!(f.value(Control::Dac), [40; 2]);
        assert!(f.writes.is_empty(), "wake preserves the external level");
        apply(&mut s, &mut f, volume(55), 1);
        assert_eq!(f.value(Control::Dac), [63; 2], "a deliberate volume change still uses the new curve");
    }

    #[test]
    fn unreadable_controls_never_guess_and_wake_reapplies_the_users_volume() {
        let (mut s, mut f) = (Session::default(), Fake::playing());
        f.readable = false;
        apply(&mut s, &mut f, volume(50), 0);
        assert!(f.writes.is_empty());
        f.readable = true;
        apply(&mut s, &mut f, volume(50), 0);
        f.set(Control::Dac, 44); // An older mixer setting came back.
        apply(&mut s, &mut f, volume(50), 1);
        assert_eq!(f.value(Control::Dac), [speaker_dac(50); 2]);
    }

    #[test]
    fn captured_amixer_data_is_parsed_without_percent_or_card_number_guesses() {
        let mixer = parse_mixer(CAPTURE).unwrap();
        assert!(!mixer.jack);
        assert_eq!(mixer.values, [[0; 2], [0; 2], [1; 2], [0; 2], [0; 2]]);
        for text in [
            CAPTURE.replace("max=63", "max=255"),
            CAPTURE.replace("step=1.16dB", "step=1.00dB"),
            CAPTURE.replace("rangemin=0,,rangemax=1", "rangemin=1,,rangemax=2"),
            CAPTURE.replace("dBscale-min=-99999.99dB,step=0.00dB,mute=1", "dBscale-min=-46.50dB,step=1.50dB,mute=0"),
            CAPTURE.replace(": values=on,on", ": values=on"),
            CAPTURE.replace("name='Headphone Jack'", "name='Other Jack'"),
        ] {
            assert!(parse_mixer(&text).is_none());
        }
    }

    #[test]
    fn failed_speaker_switch_still_mutes_dac_and_failed_dac_switch_still_mutes_speaker() {
        for failed in [Control::Speaker, Control::DacOn, Control::Dac] {
            let (mut s, mut f) = (Session::default(), Fake::playing());
            f.fail = Some(failed);
            apply(&mut s, &mut f, volume(0), 0);
            assert!(!f.audible(), "one failed control must not skip other mute mechanisms: {failed:?}");
        }
    }

    #[test]
    fn headphone_unplug_and_return_from_bluetooth_restore_only_our_switches() {
        for external_mute in [false, true] {
            let (mut s, mut f) = (Session::default(), Fake::playing());
            apply(&mut s, &mut f, volume(40), 0);
            f.mixer.jack = true;
            apply(&mut s, &mut f, volume(40), 0);
            assert!(!f.audible());
            if external_mute {
                f.set(Control::DacOn, 0);
            }
            f.mixer.jack = false;
            apply(&mut s, &mut f, volume(40), 0);
            assert_eq!(f.audible(), !external_mute);
            if !external_mute {
                let mut bt = volume(40);
                bt.sink = "bluez_output.example.1".into();
                apply(&mut s, &mut f, bt, 0);
                assert!(!f.audible());
                apply(&mut s, &mut f, volume(40), 0);
                assert!(f.audible());
                assert_eq!(f.value(Control::Dac), [speaker_dac(40); 2]);
            }
        }
    }

    #[test]
    fn an_old_quiet_dac_is_corrected_on_the_next_deliberate_volume_request() {
        let (mut s, mut f) = (Session { migration: Migration::Off, ..Session::default() }, Fake::playing());
        f.set(Control::Dac, 31); // 0.4.0 at 50%.
        apply(&mut s, &mut f, volume(50), 0);
        assert_eq!(f.value(Control::Dac), [31; 2], "attach never raises an existing hardware level");
        apply(&mut s, &mut f, volume(55), 1);
        assert_eq!(f.value(Control::Dac), [63; 2]);
    }

    #[test]
    fn first_start_automatically_corrects_only_an_enabled_040_speaker_level() {
        for (raw, expected) in [(29, 29), (30, 63), (31, 63), (32, 63), (33, 33)] {
            let (mut s, mut f) = (Session::default(), Fake::playing());
            f.set(Control::Dac, raw); // The old 50% target was 31, with one step of tolerance.
            apply(&mut s, &mut f, volume(50), 0);
            assert_eq!(f.value(Control::Dac), [expected; 2], "first start at raw {raw}");
            s.restore(&mut f);
            assert_eq!(f.value(Control::Dac), [expected; 2], "exit must not reintroduce the old curve");
        }
        for off in [Control::Speaker, Control::DacOn] {
            let (mut s, mut f) = (Session::default(), Fake::playing());
            f.set(Control::Dac, 31);
            f.set(off, 0);
            apply(&mut s, &mut f, volume(50), 0);
            assert_eq!(f.value(Control::Dac), [31; 2]);
            assert!(!f.audible(), "migration must preserve a hardware mute");
        }
        let (mut s, mut f) = (Session::default(), Fake::playing());
        f.set(Control::Dac, 31);
        f.mixer.jack = true;
        let mut hp = volume(50);
        hp.sink = HEADPHONES.into();
        apply(&mut s, &mut f, hp, 0);
        assert_eq!(f.value(Control::Dac), [31; 2], "headphone attach gain stays unchanged");
    }

    #[test]
    fn fake_speaker_wiring_matches_the_device_capture() {
        // Review a changed hardware topology before changing this fake: the old unverified bypass
        // assumption made thousands of passing tests unable to detect double attenuation.
        assert!(TOPOLOGY.contains("Speaker: Off  in 0 out 1\n widget-type spk\n in  \"static\" \"LINEOUT\""));
        assert!(TOPOLOGY.contains("in  \"static\" \"Line Out Ramp Controller\" \"5096000.codec\""));
        let captured = parse_mixer(TOPOLOGY).expect("real codec ranges/TLV and controls");
        assert_eq!(captured.values[Control::Line.index()], [24; 2]);
        let mut f = Fake::playing();
        assert!(f.audible());
        for raw in [0, 1] {
            f.set(Control::Line, raw);
            assert!(!f.audible(), "LINEOUT's finite hardware mute must also silence Speaker");
        }
        f.set(Control::Line, 2);
        assert!(f.audible());
        f.set(Control::LineOn, 0);
        assert!(!f.audible(), "the captured serial path includes the Line Out switch");
    }

    #[test]
    fn inherited_correction_is_remembered_and_not_repeated_on_a_later_start() {
        let dir = crate::testutil::TestDir::new("h700-volume-041");
        let marker = dir.join("h700-volume-041");
        let mut s = Session::start(None, &marker);
        let mut f = Fake::playing();
        f.set(Control::Dac, 31);
        apply(&mut s, &mut f, volume(50), 0);
        assert_eq!(f.value(Control::Dac), [63; 2]);
        s.save_migration(&marker).unwrap();
        assert!(marker.exists());
        // A later manual edit happens to match the old curve: the completed migration must not touch it.
        let mut next = Session::start(None, &marker);
        f.set(Control::Dac, 31);
        f.writes.clear();
        apply(&mut next, &mut f, volume(50), 0);
        assert_eq!(f.value(Control::Dac), [31; 2]);
        assert!(f.writes.is_empty());
    }

    #[test]
    fn startup_ramps_saved_attenuation_and_leaves_rocknix_unity_alone() {
        let dir = crate::testutil::TestDir::new("h700-volume-saved");
        let marker = dir.join("h700-volume-041");
        for (before, first, percent, target, migrated) in [
            (63, 63, 100, 63, false), (44, 45, 75, 63, false),
            (50, 51, 50, 63, true), (63, 63, 50, 63, true),
        ] {
            if migrated {
                std::fs::write(&marker, b"done\n").unwrap();
            }
            let (mut s, mut f) = (Session::start(None, &marker), Fake::playing());
            f.set(Control::Dac, before);
            let start = f.now;
            s.update_at(&mut f, volume(percent), 0, start);
            assert_eq!(f.value(Control::Dac), [first; 2]);
            s.update_at(&mut f, volume(percent), 0, start + RAMP_STEP / 2);
            assert_eq!(f.value(Control::Dac), [first; 2]);
            apply(&mut s, &mut f, volume(percent), 0);
            assert_eq!(f.value(Control::Dac), [target; 2]);
            let expected = (first..=target).filter(|raw| *raw != before).map(|raw| (Control::Dac, [raw; 2])).collect::<Vec<_>>();
            assert_eq!(f.writes, expected, "ramp changes only the DAC, at the saved percentage");
            s.restore(&mut f);
            assert_eq!(f.value(Control::Dac), [target; 2]);
        }
    }

    #[test]
    fn the_speaker_curve_does_not_change_headphone_gain() {
        let (mut s, mut f) = (Session::default(), Fake::playing());
        f.mixer.jack = true;
        for (revision, percent) in [25, 50, 75, 100].into_iter().enumerate() {
            let wish = Wish { sink: HEADPHONES.into(), ..volume(percent) };
            apply(&mut s, &mut f, wish, revision as u64);
            assert_eq!(f.value(Control::Dac), [63; 2]);
            assert_eq!(f.value(Control::Speaker), [0; 2]);
        }
    }

    #[test]
    fn wake_repair_keeps_external_hardware_mute_but_restores_our_temporary_mute() {
        let (mut s, mut f) = (Session::default(), Fake::playing());
        f.set(Control::DacOn, 0);
        f.set(Control::Speaker, 0);
        apply(&mut s, &mut f, volume(50), 0);
        s.force = true;
        apply(&mut s, &mut f, volume(50), 0);
        assert!(!f.audible(), "wake is not a volume-up request");
        let mut temporary_mute = volume(50);
        temporary_mute.muted = true;
        s.force = true;
        apply(&mut s, &mut f, temporary_mute, 0);
        s.force = true;
        apply(&mut s, &mut f, volume(50), 0);
        assert!(!f.audible(), "temporary sleep mute/unmute must preserve the initial hardware mute");
        apply(&mut s, &mut f, volume(55), 1);
        assert!(f.audible());
        let mut muted = volume(55);
        muted.muted = true;
        s.force = true;
        apply(&mut s, &mut f, muted, 1);
        assert!(!f.audible());
        s.force = true;
        apply(&mut s, &mut f, volume(55), 1);
        assert!(f.audible(), "restore a temporary mute after the player explicitly enabled sound");
    }

    #[test]
    fn exit_does_not_restore_a_speaker_after_sink_change_even_before_the_jack_event() {
        let (mut s, mut f) = (Session::default(), Fake::playing());
        apply(&mut s, &mut f, volume(40), 0);
        let mut hp = volume(40);
        hp.sink = HEADPHONES.into();
        apply(&mut s, &mut f, hp.clone(), 0);
        assert!(!f.audible());
        f.writes.clear();
        s.restore(&mut f);
        assert!(f.writes.is_empty());
        assert!(!f.audible());
    }

    #[test]
    fn exit_does_not_undo_a_partially_failed_final_mute() {
        let (mut s, mut f) = (Session::default(), Fake::playing());
        apply(&mut s, &mut f, volume(40), 0);
        f.fail = Some(Control::Dac);
        apply(&mut s, &mut f, volume(0), 1);
        assert!(!f.audible());
        f.writes.clear();
        s.restore(&mut f);
        assert!(f.writes.is_empty(), "failed final mute is not permission to restore the previous unmuted wish");
        assert!(!f.audible());
    }

    #[test]
    fn restoring_sound_ramps_one_dac_step_without_route_flicker() {
        let (mut s, mut f) = (Session::default(), Fake::playing());
        apply(&mut s, &mut f, volume(100), 0);
        apply(&mut s, &mut f, volume(0), 1);
        f.writes.clear();
        let target = speaker_dac(20);
        let mut previous = f.value(Control::Dac)[0];
        for _ in 0..64 {
            f.now += RAMP_STEP;
            let now = f.now;
            s.update_at(&mut f, volume(20), 2, now);
            let raw = f.value(Control::Dac)[0];
            assert!(previous.abs_diff(raw) <= 1);
            assert!(f.audible());
            previous = raw;
            if !s.pending {
                break;
            }
        }
        assert_eq!(previous, target);
        assert!(
            f.writes.iter().filter(|(control, _)| *control != Control::Dac).count() == 2,
            "restore enables DAC/speaker once; the remaining writes only ramp DAC"
        );
    }

    #[test]
    fn repeated_notifications_are_rate_limited_and_new_targets_replace_old_targets() {
        let (mut s, mut f) = (Session::default(), Fake::playing());
        apply(&mut s, &mut f, volume(100), 0);
        apply(&mut s, &mut f, volume(0), 1);
        f.now += RAMP_STEP;
        let now = f.now;
        s.update_at(&mut f, volume(20), 2, now);
        f.writes.clear();
        for millisecond in 1..20 {
            s.update_at(&mut f, volume(10), 3, now + Duration::from_millis(millisecond));
        }
        assert!(f.writes.is_empty(), "a repeat burst cannot bypass the DAC rate limit");
        apply(&mut s, &mut f, volume(80), 4);
        assert_eq!(
            f.value(Control::Dac),
            [speaker_dac(80); 2],
            "the newest wish wins, without replaying old key levels"
        );
    }

    #[test]
    fn mute_preempts_a_ramp_and_external_mixer_edits_cancel_it() {
        let (mut s, mut f) = (Session::default(), Fake::playing());
        apply(&mut s, &mut f, volume(100), 0);
        apply(&mut s, &mut f, volume(0), 1);
        f.now += RAMP_STEP;
        let now = f.now;
        s.update_at(&mut f, volume(10), 2, now);
        assert!(s.pending);
        s.update_at(&mut f, volume(0), 3, now); // No waiting for the ramp timer.
        assert!(!f.audible());
        assert_eq!(f.value(Control::DacOn), [0; 2]);
        // Resume only one step, then let an outside edit cancel that pending ramp.
        f.now += RAMP_STEP;
        let now = f.now;
        s.update_at(&mut f, volume(80), 4, now);
        assert!(s.pending);
        f.set(Control::Dac, 2);
        f.writes.clear();
        s.update_at(&mut f, volume(80), 4, now + RAMP_STEP);
        assert!(f.writes.is_empty(), "a user ALSA edit cancels our pending ramp");
        assert!(!s.pending);
    }

    #[test]
    fn json_volume_and_mute_are_read_from_the_named_sink_and_loudest_channel() {
        let json = r#"[{"name":"other","mute":false,"volume":{"front-left":{"value_percent":"100%"}}},{"name":"codec","mute":true,"volume":{"front-left":{"value_percent":"0%"},"front-right":{"value_percent":"35%"}}}]"#;
        assert_eq!(
            parse_wish("codec", json),
            Some(Wish {
                sink: "codec".into(),
                percent: 35,
                muted: true
            })
        );
        assert!(parse_wish("missing", json).is_none());
    }

    #[test]
    fn volume_down_to_zero_and_up_again_never_leaves_a_stored_sink_mute() {
        // Issue #3 (RG35XX SP): headphones fine, after unplugging the speaker silent and Quick settings said muted,
        // even after a restart.
        let (mut s, mut f) = (Session::default(), Fake::playing());
        apply_pw(&mut s, &mut f, SPEAKER, 40, 0);
        f.mixer.jack = true;
        apply_pw(&mut s, &mut f, HEADPHONES, 40, 0);
        apply_pw(&mut s, &mut f, HEADPHONES, 0, 0);
        assert!(!f.audible());
        apply_pw(&mut s, &mut f, HEADPHONES, 30, 0);
        assert!(!f.sink_muted, "0 % is a level, not a mute PipeWire and WirePlumber should keep");
        assert_eq!(f.value(Control::DacOn), [1; 2], "headphones play again at 30 %");
        // Unplug: UCM's Speaker enable sequence turns the amplifier on at DAC 63.
        f.mixer.jack = false;
        f.set(Control::Speaker, 1);
        f.set(Control::Dac, 63);
        apply_pw(&mut s, &mut f, SPEAKER, 30, 0);
        assert!(f.audible());
        assert!(!f.sink_muted);
        assert_eq!(f.value(Control::Dac), [speaker_dac(30); 2]);
        assert_eq!(f.unmutes, 0, "nothing to lift when nothing muted it");
    }

    #[test]
    fn a_stored_mute_nobody_chose_is_lifted_on_the_first_start() {
        // The state an earlier version leaves behind: everything off and the sink muted in WirePlumber's state.
        for jack in [false, true] {
            let (mut s, mut f) = (Session::default(), Fake::playing());
            for c in [Control::Speaker, Control::DacOn, Control::Dac, Control::LineOn] {
                f.set(c, 0);
            }
            f.sink_muted = true;
            f.mixer.jack = jack;
            apply_pw(&mut s, &mut f, if jack { HEADPHONES } else { SPEAKER }, 40, 0);
            assert!(!f.sink_muted, "jack {jack}");
            assert_eq!(f.unmutes, 1);
            assert_eq!(f.value(Control::DacOn), [1; 2]);
            if jack {
                assert_eq!(f.value(Control::Speaker), [0; 2], "the speaker stays off with headphones in");
                assert_eq!(f.value(Control::Dac), [63; 2]);
            } else {
                assert!(f.audible());
                assert_eq!(f.value(Control::Dac), [speaker_dac(40); 2]);
            }
        }
    }

    #[test]
    fn a_mute_appearing_on_a_route_change_or_from_outside_is_lifted_but_not_sleeps_short_mute() {
        let (mut s, mut f) = (Session::default(), Fake::playing());
        apply_pw(&mut s, &mut f, SPEAKER, 40, 0);
        // Whatever mutes the codec sink while headphones come or go (WirePlumber's stored route, the shared switch).
        f.mixer.jack = true;
        f.sink_muted = true;
        apply_pw(&mut s, &mut f, HEADPHONES, 40, 0);
        assert!(!f.sink_muted);
        assert_eq!(f.value(Control::DacOn), [1; 2]);
        f.mixer.jack = false;
        f.sink_muted = true;
        apply_pw(&mut s, &mut f, SPEAKER, 40, 0);
        assert!(f.audible() && !f.sink_muted);
        // A mute from outside on the same route (no key, no wake).
        f.sink_muted = true;
        apply_pw(&mut s, &mut f, SPEAKER, 40, 0);
        assert!(f.audible() && !f.sink_muted);
        let lifted = f.unmutes;
        // Power off from a bag: sleep mutes the sink for the game's last moment and says so (`repair`).
        f.sink_muted = true;
        s.force = true;
        apply_pw(&mut s, &mut f, SPEAKER, 40, 0);
        assert!(!f.audible());
        assert_eq!(f.unmutes, lifted, "sleep's own short mute stays");
    }

    #[test]
    fn corrected_ucm_does_not_activate_the_workaround() {
        let broken = "SectionDevice.\"Speaker\" { PlaybackMixerElem \"Line Out\" cset \"name='DAC Playback Volume' 63\" cset \"name='Speaker Switch' on\" }";
        assert!(affected_ucm(broken));
        assert!(!affected_ucm(&broken.replace("PlaybackMixerElem \"Line Out\"", "PlaybackMixerElem \"DAC\"")));
    }
    #[test]
    fn file_source_rule_h700_ucm() {
        let d = tempfile::tempdir().unwrap(); let file = d.path().join("HiFi.conf");
        let seed = b"SectionDevice.\"Speaker\" { PlaybackMixerElem \"Line Out\" cset \"name='DAC Playback Volume' 63\" cset \"name='Speaker Switch' on\" }";
        for (label, bytes) in crate::file_faults::faults(seed) {
            let _ = std::fs::remove_file(&file);
            if let Some(bytes) = bytes { std::fs::write(&file, bytes).unwrap(); }
            let affected = affected_ucm_file(&file);
            if label == "valid" { assert!(affected); }
            if label == "missing" { assert!(!affected); }
        }
    }

    #[test]
    fn consecutive_pactl_failures_trigger_throttled_recovery_and_repoll() {
        use std::cell::Cell;
        let mut failures = 0u32;
        let pulse_dead = Cell::new(true);
        let recoveries = Cell::new(0usize);
        let healthy = Cell::new(0usize);
        let stop = AtomicBool::new(false);
        let sample = Wish { sink: SPEAKER.into(), percent: 60, muted: false };

        // First two failures do not poke systemd yet (tolerates transient hiccups).
        for i in 1..WISH_RECOVERY_STREAK {
            let (w, rec) = poll_wish_with_recovery(
                || (!pulse_dead.get()).then(|| sample.clone()),
                || { recoveries.set(recoveries.get() + 1); pulse_dead.set(false); true },
                || healthy.set(healthy.get() + 1),
                &stop,
                &mut failures,
            );
            assert!(w.is_none() && !rec && recoveries.get() == 0 && healthy.get() == 0 && failures == i);
        }
        // Third consecutive failure triggers recovery, re-polls, and notifies healthy on success.
        let (w, rec) = poll_wish_with_recovery(
            || (!pulse_dead.get()).then(|| sample.clone()),
            || { recoveries.set(recoveries.get() + 1); pulse_dead.set(false); true },
            || healthy.set(healthy.get() + 1),
            &stop,
            &mut failures,
        );
        assert_eq!(w, Some(sample));
        assert!(rec && recoveries.get() == 1 && healthy.get() == 1 && failures == 0);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn h700_volume_recovery_exits_promptly_when_stop_flag_is_set() {
        use crate::audio_route::{
            RecoveryGate, SystemdControl, PW_CHECK_COOLDOWN, PW_MAX_CONSECUTIVE_RESTARTS,
            PW_RESTART_COOLDOWN,
        };
        use std::os::unix::fs::PermissionsExt;

        // 1. Pre-set stop flag prevents starting recovery at all (0 calls).
        let mut failures = WISH_RECOVERY_STREAK - 1;
        let stop_already = AtomicBool::new(true);
        let mut called = 0usize;
        let (w, rec) = poll_wish_with_recovery(
            || None,
            || { called += 1; true },
            || {},
            &stop_already,
            &mut failures,
        );
        assert!(w.is_none() && !rec && called == 0, "stop flag set before poll must skip recovery");

        // 2. Setting stop while recovery is running against a hanging systemctl aborts promptly so
        //    Keeper::drop's worker.join() never stalls exit.
        let dir = crate::testutil::TestDir::new("h700-vol-stop");
        let hang_systemctl = dir.join("systemctl");
        std::fs::write(&hang_systemctl, "#!/bin/sh\nexec sleep 30\n").unwrap();
        std::fs::set_permissions(&hang_systemctl, std::fs::Permissions::from_mode(0o755)).unwrap();

        let stop = Arc::new(AtomicBool::new(false));
        let stop_bg = stop.clone();
        let state_path = dir.join("pw.state");
        let worker = std::thread::spawn(move || {
            let mut f = WISH_RECOVERY_STREAK - 1;
            let ctl = SystemdControl::with_timeouts(&hang_systemctl, Duration::from_secs(10), Duration::from_secs(10));
            let gate = RecoveryGate::new(state_path, PW_CHECK_COOLDOWN, PW_RESTART_COOLDOWN, PW_MAX_CONSECUTIVE_RESTARTS);
            poll_wish_with_recovery(
                || None,
                || gate.recover_at(&ctl, 10_000, "h700-volume-pactl", Duration::from_secs(10), Some(&stop_bg)),
                || {},
                &stop_bg,
                &mut f,
            )
        });
        std::thread::sleep(Duration::from_millis(80));
        let join_t0 = Instant::now();
        stop.store(true, Ordering::Release);
        let (w, rec) = worker.join().unwrap();
        assert!(w.is_none() && !rec);
        assert!(
            join_t0.elapsed() < Duration::from_secs(1),
            "h700_volume worker recovery must exit promptly on stop: {:?}",
            join_t0.elapsed()
        );

        // 3. Final shutdown helper calls (`output`) skip spawning when stop is already set
        //    and abort a hanging `pactl` immediately if stop is raised mid-call.
        let hang_pactl = dir.join("pactl");
        std::fs::write(&hang_pactl, "#!/bin/sh\nexec sleep 30\n").unwrap();
        std::fs::set_permissions(&hang_pactl, std::fs::Permissions::from_mode(0o755)).unwrap();
        let hang_cmd = hang_pactl.to_string_lossy().into_owned();

        let already_stopped = AtomicBool::new(true);
        let t_pre = Instant::now();
        assert!(output(&hang_cmd, &["get-default-sink"], &already_stopped).is_none());
        assert!(t_pre.elapsed() < Duration::from_millis(200), "pre-set stop must skip hanging pactl");

        let mid_stop = Arc::new(AtomicBool::new(false));
        let mid_stop_bg = mid_stop.clone();
        let hang_cmd_bg = hang_cmd.clone();
        let h = std::thread::spawn(move || output(&hang_cmd_bg, &["get-default-sink"], &mid_stop_bg));
        std::thread::sleep(Duration::from_millis(60));
        let t_mid = Instant::now();
        mid_stop.store(true, Ordering::Release);
        assert!(h.join().unwrap().is_none());
        assert!(
            t_mid.elapsed() < Duration::from_millis(500),
            "raising stop must abort hanging final pactl promptly: {:?}",
            t_mid.elapsed()
        );
    }

    #[test]
    fn h700_hdmi_unplug_stuck_codec_headphones_heals_speaker_and_respects_jack_bt_and_zero() {
        // 1. Exact RG35XX SP HDMI-unplug scenario: 55 %, Speaker Switch = off, DAC = 63, DAC Switch = on,
        //    Line Out = 19 / on, Headphone Jack = out, default_sink = codec headphones.
        //    Also exercise prior owned Speaker = [1; 2] (from 0 % -> 55 %) so UCM's Speaker Switch = off
        //    on route change is never mistaken for a manual user amixer edit (`self.yielded`).
        let (mut s, mut f) = (Session::default(), Fake::playing());
        f.set(Control::Line, 0);
        apply(&mut s, &mut f, volume(0), 0);
        f.set(Control::Line, 19);
        apply(&mut s, &mut f, volume(55), 1);
        assert!(f.audible());

        // ROCKNIX output_monitor forces HiFi (Headphones) on HDMI unplug -> UCM turns Speaker Switch off.
        f.set(Control::Speaker, 0);
        f.set(Control::Dac, 63);
        f.set(Control::DacOn, 1);
        f.mixer.jack = false;
        let hp55 = Wish { sink: HEADPHONES.into(), percent: 55, muted: false };
        let t0 = f.now + Duration::from_millis(500);
        s.update_at(&mut f, hp55.clone(), 1, t0);
        assert_eq!(f.route_repairs, 0, "brief mismatch waits for STUCK_HEADPHONES_SETTLE");
        assert!(!s.yielded, "UCM Speaker Switch off on headphone route change is not a manual edit");

        // Still before settle: no premature repair.
        s.update_at(&mut f, hp55.clone(), 1, t0 + Duration::from_millis(500));
        assert_eq!(f.route_repairs, 0);

        // At STUCK_HEADPHONES_SETTLE: worker repairs the stuck headphones route back to Speaker.
        s.update_at(&mut f, hp55, 1, t0 + STUCK_HEADPHONES_SETTLE);
        assert_eq!(f.route_repairs, 1, "sustained Headphones sink with Headphone Jack = out must repair");
        assert!(s.route_repaired, "worker requests an immediate PipeWire re-poll");

        // PipeWire now reports Speaker sink; even if Speaker Switch is still off, Session restores it.
        s.route_repaired = false;
        f.now = t0 + STUCK_HEADPHONES_SETTLE + Duration::from_millis(50);
        apply(&mut s, &mut f, volume(55), 1);
        assert!(f.audible(), "speaker must play again after HDMI unplug route repair");
        assert_eq!(f.value(Control::Speaker), [1; 2]);
        assert_eq!(f.value(Control::Dac), [63; 2]);
        assert_eq!(f.value(Control::DacOn), [1; 2]);

        // 2. Starting pocket-ui while WirePlumber is already stuck on HiFi (Headphones) with jack out.
        let (mut s, mut f) = (Session::default(), Fake::playing());
        f.set(Control::Speaker, 0);
        f.set(Control::Line, 19);
        f.mixer.jack = false;
        let hp55 = Wish { sink: HEADPHONES.into(), percent: 55, muted: false };
        let t0 = f.now;
        s.update_at(&mut f, hp55.clone(), 0, t0);
        assert_eq!(f.route_repairs, 0);
        s.update_at(&mut f, hp55, 0, t0 + STUCK_HEADPHONES_SETTLE);
        assert_eq!(f.route_repairs, 1);
        f.now = t0 + STUCK_HEADPHONES_SETTLE + Duration::from_millis(50);
        apply(&mut s, &mut f, volume(55), 0);
        assert!(f.audible() && f.value(Control::Speaker) == [1; 2], "startup stuck-headphones must heal to speaker");

        // 3. Counter-probe: real wired headphones plugged in (Headphone Jack = in) -> NEVER repairs, Speaker stays OFF.
        let (mut s, mut f) = (Session::default(), Fake::playing());
        f.set(Control::Speaker, 0);
        f.mixer.jack = true;
        let hp55 = Wish { sink: HEADPHONES.into(), percent: 55, muted: false };
        let t0 = f.now;
        s.update_at(&mut f, hp55.clone(), 0, t0);
        s.update_at(&mut f, hp55.clone(), 0, t0 + STUCK_HEADPHONES_SETTLE * 10);
        assert_eq!(f.route_repairs, 0, "plugged headphones must never be switched to speaker");
        assert_eq!(f.value(Control::Speaker), [0; 2]);
        assert!(!f.audible());

        // 4. Counter-probe: Bluetooth audio active -> NEVER repairs, codec stays muted.
        let (mut s, mut f) = (Session::default(), Fake::playing());
        apply(&mut s, &mut f, volume(55), 0);
        let bt = Wish { sink: "bluez_output.AC_80_0A_12_34_56.1".into(), percent: 55, muted: false };
        let t0 = f.now;
        s.update_at(&mut f, bt.clone(), 0, t0);
        s.update_at(&mut f, bt, 0, t0 + STUCK_HEADPHONES_SETTLE * 10);
        assert_eq!(f.route_repairs, 0, "Bluetooth audio must stay untouched");
        assert_eq!(f.value(Control::Speaker), [0; 2]);
        assert_eq!(f.value(Control::DacOn), [0; 2]);

        // 5. Counter-probe: 0 % on the shelf -> repairs route to Speaker, then immediately silences Speaker/DAC!
        let (mut s, mut f) = (Session::default(), Fake::playing());
        f.set(Control::Line, 0);
        apply(&mut s, &mut f, volume(0), 0);
        let hp0 = Wish { sink: HEADPHONES.into(), percent: 0, muted: false };
        let t0 = f.now;
        s.update_at(&mut f, hp0.clone(), 0, t0);
        s.update_at(&mut f, hp0, 0, t0 + STUCK_HEADPHONES_SETTLE);
        assert_eq!(f.route_repairs, 1);
        // Simulate UCM's Speaker EnableSequence turning Speaker on and DAC to 63 on profile switch.
        f.set(Control::Speaker, 1);
        f.set(Control::Dac, 63);
        f.set(Control::DacOn, 1);
        f.now = t0 + STUCK_HEADPHONES_SETTLE + Duration::from_millis(50);
        apply(&mut s, &mut f, volume(0), 0);
        assert_eq!(
            [f.value(Control::Speaker), f.value(Control::DacOn), f.value(Control::Dac)],
            [[0; 2]; 3],
            "0 % on the shelf must keep speaker amp and DAC off after route repair"
        );
        assert!(!f.audible());

        // 6. Counter-probe: 0 % while a game is running -> keeps Speaker route clocked behind Line Out mute.
        let (mut s, mut f) = (Session { game: true, ..Session::default() }, Fake::playing());
        f.set(Control::Line, 0);
        apply(&mut s, &mut f, volume(0), 0);
        let hp0 = Wish { sink: HEADPHONES.into(), percent: 0, muted: false };
        let t0 = f.now;
        s.update_at(&mut f, hp0.clone(), 0, t0);
        s.update_at(&mut f, hp0, 0, t0 + STUCK_HEADPHONES_SETTLE);
        assert_eq!(f.route_repairs, 1);
        f.set(Control::Speaker, 1);
        f.set(Control::Dac, 63);
        f.set(Control::DacOn, 1);
        f.now = t0 + STUCK_HEADPHONES_SETTLE + Duration::from_millis(50);
        apply(&mut s, &mut f, volume(0), 0);
        assert_eq!(f.value(Control::Line), [0; 2]);
        assert_eq!(f.value(Control::Dac), [0; 2]);
        assert_eq!(f.value(Control::DacOn), [1; 2]);
        assert_eq!(f.value(Control::Speaker), [1; 2]);
        assert!(!f.audible());

        // 7. Counter-probe: Night volume (5 % hardware floor) heals back to speaker without altering Line Out.
        let (mut s, mut f) = (Session::default(), Fake::playing());
        f.set(Control::Line, 2);
        apply(&mut s, &mut f, volume(5), 0);
        f.set(Control::Speaker, 0);
        let hp5 = Wish { sink: HEADPHONES.into(), percent: 5, muted: false };
        let t0 = f.now;
        s.update_at(&mut f, hp5.clone(), 0, t0);
        s.update_at(&mut f, hp5, 0, t0 + STUCK_HEADPHONES_SETTLE);
        assert_eq!(f.route_repairs, 1);
        f.now = t0 + STUCK_HEADPHONES_SETTLE + Duration::from_millis(50);
        apply(&mut s, &mut f, volume(5), 0);
        assert!(f.audible());
        assert_eq!(f.value(Control::Speaker), [1; 2]);
        assert_eq!(f.value(Control::Line), [2; 2], "night floor Line Out level stays untouched");
    }

    #[test]
    fn session_route_tracks_effective_output_across_speaker_headphones_and_external_sinks() {
        use crate::audio_route::RouteKind;
        let (mut s, mut f) = (Session::default(), Fake::playing());

        // Built-in speaker with jack unplugged -> Speaker.
        apply(&mut s, &mut f, volume(20), 0);
        assert_eq!(s.route, Some(RouteKind::Speaker));

        // Stuck Headphones sink while ALSA jack reads unplugged -> Speaker (never allows night steps).
        let hp_wish = Wish { sink: HEADPHONES.into(), percent: 5, muted: false };
        let now = f.now;
        s.update_at(&mut f, hp_wish.clone(), 0, now);
        assert_eq!(s.route, Some(RouteKind::Speaker));

        // Wired headphones plugged in -> WiredHeadphones.
        f.mixer.jack = true;
        apply(&mut s, &mut f, hp_wish, 0);
        assert_eq!(s.route, Some(RouteKind::WiredHeadphones));

        // Bluetooth, USB and HDMI sinks resolve to their own non-speaker routes even with jack unplugged.
        f.mixer.jack = false;
        for (sink, expected) in [
            ("bluez_output.AA_BB_CC_DD_EE_FF.1", RouteKind::BluetoothHeadphones),
            ("alsa_output.usb-Audio_DAC-00.analog-stereo", RouteKind::UsbHeadphones),
            ("alsa_output.platform-hdmi-sound.stereo-fallback", RouteKind::ExternalDisplay),
        ] {
            apply(&mut s, &mut f, Wish { sink: sink.into(), percent: 15, muted: false }, 0);
            assert_eq!(s.route, Some(expected), "sink {sink}");
        }

        // Returning to built-in speaker switches live route back to Speaker.
        apply(&mut s, &mut f, volume(5), 0);
        assert_eq!(s.route, Some(RouteKind::Speaker));
    }

}
