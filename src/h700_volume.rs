//! Speaker gain curve and persisted-mute repair for ROCKNIX 20261001's H616 UCM.
//! All helpers run on one worker. No mixer watchdog: unchanged wishes never overwrite an external ALSA edit.
//! See docs/H700-VOLUME.md for the dB curve, ownership, handover and hardware-test limits.

use std::process::Command;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// ROCKNIX's speaker-route DAC gain (0 dB).
pub const SPEAKER_MAX_RAW: u8 = 63;
const LEGACY_SPEAKER_RAW: u8 = 44;

const POLL: Duration = Duration::from_millis(500);
const RAMP_STEP: Duration = Duration::from_millis(20);
const ACTIVE_POLL: Duration = Duration::from_millis(100);
static REVISION: AtomicU64 = AtomicU64::new(0);
static REPAIR: AtomicU64 = AtomicU64::new(0);
static WAKE: Mutex<Option<Sender<Message>>> = Mutex::new(None);

/// A deliberate volume write. No helper I/O here.
pub fn key_activity() {
    *BAR.lock().unwrap_or_else(|e| e.into_inner()) = None;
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
    notify();
}

/// Recheck after sleep hooks without treating the repair as permission to undo a hardware mute.
pub fn repair() {
    REPAIR.fetch_add(1, Ordering::Relaxed);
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
    /// The observed Line Out zero-volume mute may arrive after the sink wish.
    zero_line_muted: bool,
    owned: [Option<Raw>; 5],
    last: Option<(Wish, bool, u64)>,
    /// An external mixer edit gives up ownership until the next deliberate wish.
    yielded: bool,
    force: bool,
    authorized_sound: bool,
    next_gain: Option<Instant>,
    /// The sink's mute was lifted this tick: the worker's cached wish says unmuted until its next poll.
    lifted: bool,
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
        if !wish.internal() {
            // Keep the inactive codec quiet; never copy a Bluetooth/HDMI volume into its DAC.
            if self.original.is_some() && self.last.as_ref().is_some_and(|(w, _, _)| w.internal()) {
                let speaker = self.put(io, &mut mixer, Control::Speaker, [0; 2]);
                let dac = self.put(io, &mut mixer, Control::DacOn, [0; 2]);
                if !speaker || !dac {
                    return;
                }
            }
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
        // Both raw 0 and 1 are hardware mute in the validated Line Out TLV. Use the exact zero-volume
        // readback here; never power a route on from the sink wish alone, before PipeWire has silenced it.
        let zero_line_muted = wish.percent == 0 && !wish.muted
            && mixer.values[Control::Line.index()] == [0; 2]
            && mixer.values[Control::LineOn.index()] == [1; 2];
        if self.last.as_ref() == Some(&(wish.clone(), mixer.jack, revision)) && !self.force && !was_pending
            && self.zero_line_muted == zero_line_muted {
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
        // A raw amixer edit is not a request for us to turn anything back on. Route changes alone cannot take it back.
        let external = self.owned.iter().enumerate().any(|(i, v)| v.is_some_and(|v| v != mixer.values[i]));
        self.yielded |= external && !deliberate;
        if deliberate {
            self.yielded = false;
        }
        let headphones = mixer.jack || wish.headphones();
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
        if silent && zero_line_muted && !self.yielded {
            // Powering down this codec stops its PCM clock: RetroArch's blocking audio queue then hangs N64
            // after "Init new dynarec". Line Out is already physically muted at zero (read back above), so keep
            // the selected route clocked with extra DAC attenuation. PipeWire alone still owns Line Out.
            if !self.put(io, &mut mixer, Control::Dac, [0; 2])
                || !self.put(io, &mut mixer, Control::DacOn, [1; 2])
                || !self.put(io, &mut mixer, Control::Speaker, [u8::from(!headphones); 2]) {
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
            let restore_speaker = ours_off(Control::Speaker);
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
        self.zero_line_muted = zero_line_muted;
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
}
impl Real {
    fn open() -> Option<Self> {
        // Validate the known control ABI/TLV once; no subprocesses on the DAC ramp path.
        parse_mixer(&output("amixer", &["-c", "Codec", "contents"])?)?;
        Some(Self {
            native: native::Controls::open()?,
            unavailable: false,
        })
    }
}
fn output(program: &str, args: &[&str]) -> Option<String> {
    let out = crate::proc::run_with_timeout(Command::new(program).args(args).env("LC_ALL", "C"), crate::proc::HELPER).ok()?;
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
        output("pactl", &["set-sink-mute", sink, "0"]).is_some()
    }
}
fn wish() -> Option<Wish> {
    let sink = output("pactl", &["get-default-sink"])?;
    parse_wish(sink.trim(), &output("pactl", &["-f", "json", "list", "sinks"])?)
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

enum Message {
    Start,
    Wake,
    Stop,
}
/// One UI lifetime, including games and standalones. Stop explicitly before process::exit.
pub struct Keeper {
    tx: Sender<Message>,
    worker: Option<std::thread::JoinHandle<()>>,
}
impl Keeper {
    pub fn start() -> Option<Self> {
        if std::env::var_os("POCKETUI_MOCK").is_some() || !crate::device::current().model.is_some_and(|m| m.is_h700()) {
            return None;
        }
        let (tx, rx) = mpsc::channel();
        let start = tx.clone();
        crate::startup::after_first_frame("h700-volume-start", move || {
            let _ = start.send(Message::Start);
        });
        let worker = std::thread::Builder::new()
            .name("h700-volume".into())
            .spawn(move || {
                loop {
                    match rx.recv() {
                        Ok(Message::Start) => break,
                        Ok(Message::Wake) => {}
                        _ => return,
                    }
                }
                let path = "/usr/share/alsa/ucm2/Allwinner/sun4i-h616/HiFi.conf";
                if !affected_ucm_file(std::path::Path::new(path)) {
                    return;
                }
                let mut warned = false;
                let mut io = loop {
                    if let Some(io) = Real::open() {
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
                let marker = std::path::PathBuf::from(std::env::var_os("POCKETUI_DATA")
                    .unwrap_or_else(|| "/storage/.config/pocket-ui".into())).join("h700-volume-041");
                let mut session = Session::start(max_raw, &marker);
                let mut migration_warned = false;
                let mut repaired = REPAIR.load(Ordering::Relaxed);
                let mut cached = None;
                let mut next_poll = Instant::now();
                let mut last_poll = next_poll;
                let mut active_until = next_poll;
                let mut stop = false;
                let mut bar = BarFeed::default();
                POLLING.store(true, Ordering::Relaxed);
                while !stop {
                    let now = Instant::now();
                    let revision = REVISION.load(Ordering::Relaxed);
                    if now >= next_poll {
                        cached = wish();
                        last_poll = now;
                        next_poll = now + if now < active_until { ACTIVE_POLL } else { POLL };
                        feed_bar(&mut bar, now < active_until, cached.as_ref());
                    }
                    // After the poll: sleep's own mute, seen by it, must arrive as a repair, never as a new wish.
                    let repair = REPAIR.load(Ordering::Relaxed);
                    session.force |= repaired != repair;
                    repaired = repair;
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
                feed_bar(&mut bar, false, None);
                if let Some(wish) = wish() {
                    session.update_at(&mut io, wish, REVISION.load(Ordering::Relaxed), Instant::now());
                    session.restore(&mut io);
                }
            })
            .ok()?;
        *WAKE.lock().unwrap_or_else(|e| e.into_inner()) = Some(tx.clone());
        Some(Self { tx, worker: Some(worker) })
    }
}
impl Drop for Keeper {
    fn drop(&mut self) {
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
        let (mut s, mut f) = (Session::default(), Fake::playing());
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

    #[test]
    fn zero_volume_waits_for_pipewire_mute_before_enabling_clock() {
        let (mut s, mut f) = (Session::default(), Fake::playing());
        apply(&mut s, &mut f, volume(0), 0); // The sink wish can arrive before the mixer catches up.
        assert!(!f.audible());
        assert_eq!(f.value(Control::DacOn), [0; 2]);
        f.set(Control::Line, 0);
        apply(&mut s, &mut f, volume(0), 0); // Same wish: the observed mute must still be noticed.
        assert_eq!(f.value(Control::DacOn), [1; 2]);
        assert_eq!(f.value(Control::Speaker), [1; 2]);
        assert!(!f.audible());
        f.set(Control::Speaker, 0); // A subsequent external power-off stays the user's.
        f.set(Control::DacOn, 0);
        f.writes.clear();
        apply(&mut s, &mut f, volume(0), 0);
        assert!(f.writes.is_empty(), "no watchdog fighting an external codec edit");
    }

    #[test]
    fn zero_volume_keeps_headphones_silent_and_a_sleep_mute_powers_down() {
        let (mut s, mut f) = (Session::default(), Fake::playing());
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

}
