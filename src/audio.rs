//! Audio out to PipeWire, loaded with dlopen so nothing is linked at build time. Two ways in:
//! - ALSA's `pipewire` device (default): a native PipeWire stream. ROCKNIX's pulse layer keeps every
//!   pulse client at a quantum of at least 1024 frames and about 90 ms of buffering; this way skips it.
//! - PulseAudio's simple API, as before (POCKET_CORE_AUDIO=pulse, or when ALSA can't be opened).
//!
//! The core's samples are resampled to 48 kHz (windowed sinc, `resample`;
//! `POCKET_CORE_RESAMPLER=linear` is the old linear interpolation). The ratio is nudged by up to ±0.5 % depending on how
//! full the buffer is, averaged over about a second (dynamic rate control, as RetroArch does), so audio follows the
//! 60 Hz video without crackles or growing latency even though a Game Boy runs at 59.73 Hz.
//!
//! The ALSA buffer is sized for the graph's cycle (`Ring`): 10 ms at quantum 256, 32 ms at the larger
//! Bluetooth cycle, 64 ms on H700. scripts/audio-bench measures the whole path off the device (docs/HOST.md "Bluetooth audio").

use std::collections::VecDeque;
#[cfg(test)]
use std::ffi::{c_int,c_long,c_ulong,c_void};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicU8, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex};

static MONO: AtomicBool = AtomicBool::new(false);
/// Sub-floor night volume software gain (f32 bits, 0.0..=1.0), shared by game PCM (`Audio`) and UI sounds (`ui_sound`).
/// Applies to pocket-ui's own player and UI mixer; external standalone emulators control their own mixers.
#[cfg(not(test))]
static SOFTWARE_GAIN: AtomicU32 = AtomicU32::new(1.0_f32.to_bits());
#[cfg(not(test))]
static NIGHT_STEP: AtomicU8 = AtomicU8::new(0);
/// Immediate safety mute latched when headphones disconnect while a game plays; cleared when playback resumes.
#[cfg(not(test))]
static DISCONNECT_MUTE: AtomicBool = AtomicBool::new(false);
/// Settings › Screen & sound › Headphone pause: mute and pause at once when headphones disconnect (On by default).
#[cfg(not(test))]
static HEADPHONE_PAUSE: AtomicBool = AtomicBool::new(true);

#[cfg(test)]
pub(crate) struct TestGainState {
    software_gain: AtomicU32,
    night_step: AtomicU8,
    disconnect_mute: AtomicBool,
    headphone_pause: AtomicBool,
}

#[cfg(test)]
impl Default for TestGainState {
    fn default() -> Self {
        Self {
            software_gain: AtomicU32::new(1.0_f32.to_bits()),
            night_step: AtomicU8::new(0),
            disconnect_mute: AtomicBool::new(false),
            headphone_pause: AtomicBool::new(true),
        }
    }
}

#[cfg(test)]
thread_local! {
    static TEST_GAIN_STATE: std::cell::RefCell<Arc<TestGainState>> =
        std::cell::RefCell::new(Arc::new(TestGainState::default()));
}

#[cfg(test)]
pub(crate) fn current_test_gain_state() -> Arc<TestGainState> {
    TEST_GAIN_STATE.with(|cell| cell.borrow().clone())
}

#[cfg(test)]
pub(crate) struct TestGainScope {
    prev: Arc<TestGainState>,
}

#[cfg(test)]
impl Drop for TestGainScope {
    fn drop(&mut self) {
        TEST_GAIN_STATE.with(|cell| {
            *cell.borrow_mut() = self.prev.clone();
        });
    }
}

/// Binds `state` as this thread's audio gain/mute/pause state until the returned scope drops.
/// Worker threads spawned by `Audio`, `Quick`, `ui_sound`, and `audio_route` inherit their parent test's state so
/// parallel unit tests never interfere with each other through process-wide atomics.
#[cfg(test)]
pub(crate) fn bind_test_gain_state(state: Arc<TestGainState>) -> TestGainScope {
    let prev = TEST_GAIN_STATE.with(|cell| cell.replace(state));
    TestGainScope { prev }
}

/// Quiet pause notice shown after headphones or Bluetooth audio disconnect during play.
pub const HEADPHONES_DISCONNECTED_MSG: &str = "Headphones disconnected. Game paused.";

/// Settings › Screen & sound › Mono audio: mix left and right channels into one mono signal on both outputs.
pub fn mono() -> bool {
    MONO.load(Ordering::Relaxed)
}

pub fn set_mono(on: bool) {
    MONO.store(on, Ordering::Relaxed);
}

/// Active sub-floor night volume software gain (0.0..=1.0) applied to both game PCM and UI sounds.
pub fn software_gain() -> f32 {
    #[cfg(not(test))]
    let bits = SOFTWARE_GAIN.load(Ordering::Relaxed);
    #[cfg(test)]
    let bits = TEST_GAIN_STATE.with(|cell| cell.borrow().software_gain.load(Ordering::Relaxed));
    f32::from_bits(bits).clamp(0.0, 1.0)
}

/// Active sub-floor night volume step (`0..=volume_steps::NIGHT_STEPS`, 0 = full hardware step).
pub fn night_step() -> u8 {
    #[cfg(not(test))]
    { NIGHT_STEP.load(Ordering::Relaxed) }
    #[cfg(test)]
    { TEST_GAIN_STATE.with(|cell| cell.borrow().night_step.load(Ordering::Relaxed)) }
}

/// Sets the active sub-floor night volume step and updates the synchronized software gain for game PCM and UI sounds.
pub fn set_night_step(step: u8) {
    let clamped = step.min(crate::volume_steps::NIGHT_STEPS);
    let gain_bits = crate::volume_steps::night_gain(clamped).to_bits();
    #[cfg(not(test))]
    {
        NIGHT_STEP.store(clamped, Ordering::Relaxed);
        SOFTWARE_GAIN.store(gain_bits, Ordering::Relaxed);
    }
    #[cfg(test)]
    TEST_GAIN_STATE.with(|cell| {
        let st = cell.borrow();
        st.night_step.store(clamped, Ordering::Relaxed);
        st.software_gain.store(gain_bits, Ordering::Relaxed);
    });
}

/// Latches or clears the immediate game-audio mute triggered on headphone disconnect.
pub fn set_disconnect_mute(muted: bool) {
    #[cfg(not(test))]
    DISCONNECT_MUTE.store(muted, Ordering::Release);
    #[cfg(test)]
    TEST_GAIN_STATE.with(|cell| cell.borrow().disconnect_mute.store(muted, Ordering::Release));
}

pub fn disconnect_muted() -> bool {
    #[cfg(not(test))]
    { DISCONNECT_MUTE.load(Ordering::Acquire) }
    #[cfg(test)]
    { TEST_GAIN_STATE.with(|cell| cell.borrow().disconnect_mute.load(Ordering::Acquire)) }
}

/// Settings › Screen & sound › Headphone pause (On unless switched off).
pub fn headphone_pause() -> bool {
    #[cfg(not(test))]
    { HEADPHONE_PAUSE.load(Ordering::Relaxed) }
    #[cfg(test)]
    { TEST_GAIN_STATE.with(|cell| cell.borrow().headphone_pause.load(Ordering::Relaxed)) }
}

pub fn set_headphone_pause(on: bool) {
    #[cfg(not(test))]
    HEADPHONE_PAUSE.store(on, Ordering::Relaxed);
    #[cfg(test)]
    TEST_GAIN_STATE.with(|cell| cell.borrow().headphone_pause.store(on, Ordering::Relaxed));
    if !on {
        set_disconnect_mute(false);
    }
}

/// What the samples themselves are scaled by, for game PCM and UI sounds alike: the night steps ([`software_gain`]), and on
/// BaseOS's TV/USB outputs and PaperPlane's TV output their volume, mute, and mixer-init guard (`audio_route::digital_route_gain`).
pub fn output_gain() -> f32 {
    #[cfg(feature = "brick")]
    { software_gain() * crate::audio_route::digital_route_gain() }
    #[cfg(not(feature = "brick"))]
    { software_gain() }
}

/// Same as [`output_gain`], bound to the stream's actually opened target when known.
#[cfg(feature = "brick")]
pub fn output_gain_for(opened: Option<&crate::audio_target::AudioTarget>) -> f32 {
    software_gain() * crate::audio_route::digital_route_gain_for(opened)
}

/// Effective linear gain for game PCM output: 0.0 while disconnect-muted, otherwise [`output_gain`].
pub fn effective_gain() -> f32 {
    if disconnect_muted() { 0.0 } else { output_gain() }
}

/// Same as [`effective_gain`], bound to the stream's actually opened target when known.
#[cfg(feature = "brick")]
pub fn effective_gain_for(opened: Option<&crate::audio_target::AudioTarget>) -> f32 {
    if disconnect_muted() { 0.0 } else { output_gain_for(opened) }
}

/// Bounded retry policy when a busy or missing output (a USB-C DAC, PaperPlane's loopback or HDMI) forced a temporary
/// fallback open on `pipewire` (`Codec`).
#[cfg(feature = "brick")]
const ROUTE_FALLBACK_MAX_RETRIES: u32 = 8;
#[cfg(feature = "brick")]
const ROUTE_FALLBACK_RETRY_WAIT: std::time::Duration = std::time::Duration::from_millis(500);

/// Tracks actual backend-opened target separately from desired route on Brick, BaseOS and PaperPlane, handles bounded
/// fallback retries for temporarily busy outputs, and enforces one shared disconnect-mute decision
/// across both polling (`fit`) and write-error (`-ENODEV`) recovery paths before speaker playback opens.
#[cfg(feature = "brick")]
pub(crate) struct RouteState {
    /// The backend names the target it opened (BaseOS, PaperPlane); the others only know headphones or not (`on_bt`).
    pub(crate) tracked: bool,
    pub(crate) on_bt: bool,
    pub(crate) opened_target: Option<crate::audio_target::AudioTarget>,
    pub(crate) desired_target: Option<crate::audio_target::AudioTarget>,
    pub(crate) fallback_retries: u32,
    pub(crate) next_try: std::time::Instant,
    pub(crate) reopen_now: bool,
    pub(crate) bt_drop_latched: bool,
}

#[cfg(feature = "brick")]
impl RouteState {
    pub(crate) fn new(
        tracked: bool,
        on_bt: bool,
        opened_target: Option<crate::audio_target::AudioTarget>,
        desired_target: Option<crate::audio_target::AudioTarget>,
        now: std::time::Instant,
    ) -> Self {
        let mut s = Self {
            tracked,
            on_bt,
            opened_target,
            desired_target,
            fallback_retries: 0,
            next_try: now,
            reopen_now: false,
            bt_drop_latched: false,
        };
        if s.tracked && s.opened_target != s.desired_target {
            s.fallback_retries = 1;
            s.next_try = now + ROUTE_FALLBACK_RETRY_WAIT;
        }
        s
    }

    /// Shared Headphone-pause disconnect-mute decision used by BOTH polling (`fit`) and write-error
    /// (`-ENODEV`) recovery before reopening (and again if fallback lands on `Codec` while sysfs lags).
    pub(crate) fn maybe_latch_disconnect_mute(
        &mut self,
        prev: Option<&crate::audio_target::AudioTarget>,
        next: Option<&crate::audio_target::AudioTarget>,
        bt_now: bool,
        before_queue: bool,
        hp_pause: bool,
        paused: bool,
    ) -> bool {
        let dropped_to_speaker = if self.tracked {
            matches!(
                (prev, next),
                (
                    Some(crate::audio_target::AudioTarget::Bluetooth(_) | crate::audio_target::AudioTarget::Usb { .. }),
                    Some(crate::audio_target::AudioTarget::Codec)
                )
            ) || (self.on_bt && !bt_now && next.is_none())
        } else {
            self.on_bt && !bt_now
        };
        if dropped_to_speaker && !self.bt_drop_latched && !before_queue && hp_pause && !paused {
            set_disconnect_mute(true);
            self.bt_drop_latched = true;
            return true;
        }
        false
    }

    /// Evaluates whether the stream should reopen now (`should_reopen`, `moved`, `volume_sync`).
    pub(crate) fn plan_reopen(
        &mut self,
        ring_mismatch: bool,
        next_target: Option<&crate::audio_target::AudioTarget>,
        bt_now: bool,
        now: std::time::Instant,
    ) -> (bool, bool, bool) {
        let mut desired_changed = false;
        let mut volume_sync = false;
        if self.tracked {
            if let Some(next) = next_target {
                if self.desired_target.as_ref() != Some(next) {
                    desired_changed = true;
                    volume_sync = self.desired_target.as_ref().is_some_and(|t| t.needs_volume_sync()) || next.needs_volume_sync();
                    self.desired_target = Some(next.clone());
                    self.fallback_retries = 0;
                    self.next_try = now;
                }
            }
        }
        let desired_ref = next_target.or(self.desired_target.as_ref());
        let actual_mismatch = self.tracked
            && matches!((&self.opened_target, desired_ref), (Some(a), Some(b)) if a != b);
        let bt_changed = bt_now != self.on_bt;
        let moved = if self.tracked { actual_mismatch || bt_changed } else { bt_changed };
        let retry_fallback = actual_mismatch && !desired_changed && !bt_changed && !ring_mismatch && !self.reopen_now;
        let should_reopen = if retry_fallback {
            self.fallback_retries < ROUTE_FALLBACK_MAX_RETRIES && now >= self.next_try
        } else {
            (ring_mismatch || moved || self.reopen_now) && now >= self.next_try
        };
        (should_reopen, moved, volume_sync)
    }

    /// Runs the shared disconnect-mute check BEFORE reopening after a write failure (e.g. USB `-ENODEV`).
    pub(crate) fn prepare_write_error_reopen(
        &mut self,
        next_target: Option<&crate::audio_target::AudioTarget>,
        bt_now: bool,
        hp_pause: bool,
        paused: bool,
    ) -> bool {
        let prev = self.opened_target.clone();
        let muted = self.maybe_latch_disconnect_mute(prev.as_ref(), next_target, bt_now, false, hp_pause, paused);
        if self.tracked {
            if let Some(next) = next_target {
                if self.desired_target.as_ref() != Some(next) {
                    self.desired_target = Some(next.clone());
                    self.fallback_retries = 0;
                }
            }
            crate::audio_route::invalidate_digital_route_gain_cache();
        }
        muted
    }

    /// Records the backend's actually opened target (which may be `Codec` after a fallback).
    /// Also catches slow-sysfs `-ENODEV` where desired still read `Usb` but backend fell back to `Codec`.
    pub(crate) fn record_opened(
        &mut self,
        actual: Option<crate::audio_target::AudioTarget>,
        desired: Option<crate::audio_target::AudioTarget>,
        bt_now: bool,
        before_queue: bool,
        hp_pause: bool,
        paused: bool,
        now: std::time::Instant,
    ) -> bool {
        let prev = self.opened_target.clone();
        let muted = self.maybe_latch_disconnect_mute(prev.as_ref(), actual.as_ref(), bt_now, before_queue, hp_pause, paused);
        self.reopen_now = false;
        if let Some(ref d) = desired {
            self.desired_target = Some(d.clone());
        }
        if let Some(t) = actual {
            self.on_bt = t.is_bluetooth();
            let matched = self.desired_target.as_ref() == Some(&t);
            self.opened_target = Some(t.clone());
            if matched {
                self.fallback_retries = 0;
                self.bt_drop_latched = false;
            } else {
                self.fallback_retries = self.fallback_retries.saturating_add(1);
                self.next_try = now + ROUTE_FALLBACK_RETRY_WAIT;
                if matches!(t, crate::audio_target::AudioTarget::Codec) {
                    self.bt_drop_latched = false;
                }
            }
        } else {
            self.on_bt = bt_now;
            self.bt_drop_latched = false;
        }
        crate::audio_route::invalidate_digital_route_gain_cache();
        muted
    }
}

/// RAII scope giving the current test thread (and any worker threads it spawns) an isolated, clean-default
/// audio attenuation state, restoring the thread's previous state on drop.
#[cfg(test)]
pub(crate) struct GainTestGuard {
    _scope: TestGainScope,
}

#[cfg(test)]
impl GainTestGuard {
    pub(crate) fn lock() -> Self {
        Self { _scope: bind_test_gain_state(Arc::new(TestGainState::default())) }
    }
}

/// Applies `target_gain` to the next PCM block and updates `current_gain`.
/// Drops straight to exact digital zeros on the very first block whenever `target_gain` reaches silence
/// (external mute, 0%, disconnect-mute, or uninitialized USB DAC), while preserving smooth click-free
/// ramps between non-zero levels.
pub(crate) fn apply_block_gain(samples: &mut [i16], current_gain: &mut f32, target_gain: f32) {
    let start = if target_gain <= 0.0001 { 0.0 } else { *current_gain };
    apply_gain(samples, start, target_gain);
    *current_gain = target_gain;
}

/// Scales interleaved stereo `i16` frames in place from linear gain `from` to `to` with a smooth per-frame ramp
/// to avoid clicks when stepping night volume or muting on headphone disconnect.
pub fn apply_gain(samples: &mut [i16], from: f32, to: f32) {
    let (from, to) = (from.clamp(0.0, 1.0), to.clamp(0.0, 1.0));
    if from >= 0.9999 && to >= 0.9999 {
        return;
    }
    if from <= 0.0001 && to <= 0.0001 {
        samples.fill(0);
        return;
    }
    let frames = samples.len() / 2;
    if frames == 0 {
        return;
    }
    let constant = (to - from).abs() < 1e-6 || frames == 1;
    let inv = if frames > 1 { 1.0 / (frames - 1) as f32 } else { 0.0 };
    for (i, frame) in samples.chunks_exact_mut(2).enumerate() {
        let g = if constant { to } else { from + (to - from) * (i as f32 * inv) };
        frame[0] = (frame[0] as f32 * g).round().clamp(i16::MIN as f32, i16::MAX as f32) as i16;
        frame[1] = (frame[1] as f32 * g).round().clamp(i16::MIN as f32, i16::MAX as f32) as i16;
    }
}

/// Downmixes interleaved stereo `i16` frames in place to dual-mono (`(L + R) / 2` on both channels).
pub fn downmix_mono(samples: &mut [i16]) {
    for frame in samples.chunks_exact_mut(2) {
        let avg = ((frame[0] as i32 + frame[1] as i32) / 2) as i16;
        frame[0] = avg;
        frame[1] = avg;
    }
}

#[path = "audio_startup.rs"]
mod startup;
#[path = "audio_gaps.rs"]
mod gaps;

/// Default output rate before host-specific mixer selection.
pub const OUT_RATE: u32 = 48_000;
/// dArkOS and PaperPlane mix at 44.1 kHz. Match dmix so ALSA's plug
/// does not resample the player's output a second time.
pub const DARKOS_OUT_RATE: u32 = 44_100;

pub fn out_rate() -> u32 {
    static RATE: std::sync::OnceLock<u32> = std::sync::OnceLock::new();
    *RATE.get_or_init(|| {
        #[cfg(feature = "brick")]
        let cd_rate = crate::darkos::host() || crate::paperplane::host();
        #[cfg(not(feature = "brick"))]
        let cd_rate = false;
        out_rate_on(cd_rate)
    })
}

fn out_rate_on(cd_rate: bool) -> u32 {
    if cd_rate { DARKOS_OUT_RATE } else { OUT_RATE }
}

/// Buffered audio the rate control steers towards, in ms (POCKET_CORE_AUDIO_MS overrides it).
/// It only has to bridge the core's frame-sized bursts; the output keeps its own small buffer.
/// Measured on the Mini V2: through pulse (30 s each, mGBA and snes9x) 24 ms had no underruns,
/// 16 ms one for snes9x; on the native stream at quantum 256, 16, 20 and 24 ms had none in 60 s
/// of snes9x, and 16 ms once one. This is measured before a delivery; the writer's start reserve
/// includes that delivery (`restart_frames`) so the first rate-control reference is not a frame low.
///
/// Only while the graph runs at the small quantum this game set (`Ring::Short`); otherwise `CYCLE_TARGET_MS`.
const TARGET_MS: usize = 20;
/// The queue while the graph runs at ROCKNIX's 1024 (Bluetooth, or the speaker when the quantum couldn't be lowered):
/// the writer then takes a whole cycle (21 ms) out of it at once, so 20 ms ran dry. scripts/audio-bench: at 2048, a
/// 20 ms queue underran 4 times in 10 s; 48 ms holds a cycle plus a core frame with room to spare. On Bluetooth the
/// codec and the radio add 100-250 ms anyway (docs/HOST.md "Bluetooth audio").
const CYCLE_TARGET_MS: usize = 48;
/// The same for 3D and other heavy cores (`Audio::open`'s `heavy`): their frame times vary much more
/// (shader compiles, scene loads, threaded renderers). Mupen64Plus-Next, Mario Kart 64, 25 s driving:
/// 20 ms underran once per run and 15 times while a state loaded; 48 ms never, and twice.
const HEAVY_TARGET_MS: usize = 48;
/// Android's console identity chooses the reserve on first open and after audio focus returns.
pub fn needs_jitter_reserve(system: &str) -> bool {
    matches!(system, "n64" | "psp" | "nds" | "saturn" | "dreamcast")
}

const MAX_SKEW: f64 = 0.005;
/// Maximum slow steady-state drift trim on top of proportional rate control (±2.0 %).
/// Absorbs panels whose real swap interval differs from their reported refresh rate (for example
/// 59.52 Hz reported as 60.00 Hz) or DAC clock offsets without widening the proportional ceiling.
const MAX_DRIFT: f64 = 0.02;
/// Normalized fill-error deadband outside which the slow drift trim adapts (30 % of target).
/// Exact clocks and small skews stay inside this band so drift stays zero.
const DRIFT_DEADBAND: f64 = 0.30;
/// Maximum drift-trim slew per second at full error (0.15 %/s).
const DRIFT_SLEW_PER_SEC: f64 = 0.0015;
/// Minimum holdoff after a non-steady frame drop or pause before slow drift trim may resume adapting.
const DRIFT_HOLDOFF_S: f64 = 2.0;
/// Share of full proportional refill speed (`MAX_SKEW * out_rate`) that still counts as active queue
/// recovery after a drop, keeping drift integration locked while proportional skew refills the buffer.
const RECOVERY_MIN_SHARE: f64 = 0.20;
/// One step of [`Audio::grow_after_underruns`]: above the reserve the queue ran dry with, in ms.
const GROW_STEP_MS: usize = 16;
/// The grown reserve in frames, for the rest of the process: Android's player opens a new `Audio` after a suspend (another
/// app in front), and the same game on the same phone would run dry again with the short one.
static GROWN_FRAMES: AtomicUsize = AtomicUsize::new(0);
/// How much of each new fill reading the rate control takes (an average over about a second at 60 pushes a second).
/// The queue's fill saws up and down by a core frame (17 ms) and by a writer chunk or a whole graph cycle (5 or 21 ms)
/// at rates that beat against each other; steering on the raw reading turned that into a pitch wobble of ±2.4 cents
/// on the speaker and ±8 cents on Bluetooth (scripts/audio-bench, 1 kHz tone). The queue itself drifts over seconds
/// (the loop's time constant is target / (MAX_SKEW × 48000), 4 s at 20 ms), so the average is fast enough to follow it.
const FILL_SMOOTH: f64 = 1.0 / 64.0;
pub(crate) const CHUNK_FRAMES: usize = 256;
/// Set (any value): `Audio::open` samples PipeWire from the first moment (`Audio::observe_pipewire`), for the benches.
pub const PW_STATS_ENV: &str = "POCKET_CORE_AUDIO_PW";

pub(crate) use crate::platform::audio_backend::{Sink, Ring, force_quantum, game_quantum};
pub use crate::platform::audio_backend::restore_quantum;

/// How long the writer keeps trying to open a new stream after its stream failed, and how often.
#[cfg(not(feature = "brick"))]
const REOPEN_FOR: std::time::Duration = std::time::Duration::from_secs(5);
/// The Brick: a headset that goes away fails the stream before its Bluetooth service points ALSA back at the speaker (it looks
/// every 3 s, `brick-bluetooth`).
#[cfg(feature = "brick")]
const REOPEN_FOR: std::time::Duration = std::time::Duration::from_secs(12);
const REOPEN_EVERY: std::time::Duration = std::time::Duration::from_millis(200);

/// Hard total time budget for synchronous PipeWire recovery + socket-bind retries on stream open
/// so game launch (`Audio::open` / `resumed()`) and UI mixer open never stall on a wedged systemd.
#[cfg(target_os = "linux")]
const OPEN_RECOVERY_BUDGET: std::time::Duration = std::time::Duration::from_millis(2000);
/// Portion of `OPEN_RECOVERY_BUDGET` allowed for `systemctl` probes and restarts, leaving room for retries.
#[cfg(target_os = "linux")]
const OPEN_RECOVERY_SYSTEMD_BUDGET: std::time::Duration = std::time::Duration::from_millis(1400);
/// How long to wait between retry attempts after PipeWire recovery restarted a dead service.
#[cfg(target_os = "linux")]
const RECOVERY_RETRY_WAIT: std::time::Duration = std::time::Duration::from_millis(200);
/// Maximum retries after a PipeWire service restart while its sockets finish binding.
#[cfg(target_os = "linux")]
const RECOVERY_RETRY_ATTEMPTS: usize = 4;

#[cfg(target_os = "linux")]
fn sleep_until(wait: std::time::Duration, stop: Option<&std::sync::atomic::AtomicBool>) {
    let deadline = std::time::Instant::now() + wait;
    while std::time::Instant::now() < deadline {
        if stop.is_some_and(|s| s.load(Ordering::Relaxed)) {
            return;
        }
        let rem = deadline.saturating_duration_since(std::time::Instant::now());
        std::thread::sleep(rem.min(std::time::Duration::from_millis(20)));
    }
}

/// Opens an audio sink; on first failure, invokes throttled `recover` under a strict total `budget`
/// and optional `stop` flag, then retries up to `RECOVERY_RETRY_ATTEMPTS` times within the remaining
/// budget if recovery actually restarted a dead audio service. Calls `on_healthy` with the opened sink
/// whenever an open succeeds.
#[cfg(target_os = "linux")]
#[allow(clippy::too_many_arguments)]
fn open_with_recovery<O>(
    ring: Ring,
    mut try_open: impl FnMut(Ring) -> Option<O>,
    mut recover: impl FnMut(std::time::Duration, Option<&std::sync::atomic::AtomicBool>) -> bool,
    mut on_healthy: impl FnMut(&O),
    budget: std::time::Duration,
    systemd_budget: std::time::Duration,
    settle: std::time::Duration,
    stop: Option<&std::sync::atomic::AtomicBool>,
) -> Option<O> {
    if let Some(sink) = try_open(ring) {
        on_healthy(&sink);
        return Some(sink);
    }
    if budget.is_zero() || stop.is_some_and(|s| s.load(Ordering::Relaxed)) {
        return None;
    }
    let total = crate::proc::Budget::new(budget);
    let recover_cap = total.cap(systemd_budget);
    if recover_cap.is_zero() || !recover(recover_cap, stop) {
        return None;
    }
    for attempt in 0..RECOVERY_RETRY_ATTEMPTS {
        if stop.is_some_and(|s| s.load(Ordering::Relaxed)) {
            return None;
        }
        if attempt > 0 && !settle.is_zero() {
            let wait = total.cap(settle);
            if wait.is_zero() {
                break;
            }
            sleep_until(wait, stop);
            if stop.is_some_and(|s| s.load(Ordering::Relaxed)) {
                return None;
            }
        }
        if let Some(sink) = try_open(ring) {
            on_healthy(&sink);
            return Some(sink);
        }
        if total.left().is_zero() {
            break;
        }
    }
    None
}

/// Opens a playback sink (shared by game audio and the shelf UI mixer), attempting bounded PipeWire
/// service recovery once if the initial open fails on Linux.
pub(crate) fn open_sink(ring: Ring) -> Option<Sink> {
    open_sink_until(ring, None)
}

fn open_sink_until(ring: Ring, stop: Option<&std::sync::atomic::AtomicBool>) -> Option<Sink> {
    #[cfg(target_os = "linux")]
    {
        open_with_recovery(
            ring,
            Sink::open,
            |budget, flag| crate::audio_route::recover_pipewire_if_dead_within("audio-sink-open", budget, flag),
            |sink| {
                if let Some(scope) = sink.pipewire_health() {
                    crate::audio_route::note_pipewire_healthy_for(scope);
                }
            },
            OPEN_RECOVERY_BUDGET,
            OPEN_RECOVERY_SYSTEMD_BUDGET,
            RECOVERY_RETRY_WAIT,
            stop,
        )
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = stop;
        Sink::open(ring)
    }
}

/// The game's own stream, at its start and when it is opened again. On Android it also keeps its numbers for the
/// player's log line (`platform::android::audio_line`); on Linux it also attempts bounded PipeWire recovery.
fn open_game_until(ring: Ring, stop: Option<&std::sync::atomic::AtomicBool>) -> Option<Sink> {
    #[cfg(target_os = "linux")]
    #[allow(unused_mut)]
    let mut sink = wait_for_chip(|| open_sink_until(ring, stop), chip_wait(), CHIP_RETRY_EVERY, stop)?;
    #[cfg(not(target_os = "linux"))]
    #[allow(unused_mut)]
    let mut sink = open_sink_until(ring, stop)?;
    #[cfg(target_os = "android")]
    sink.report_as_game();
    Some(sink)
}
/// How long a game waits for the sound chip where one program at a time has it (`chip_wait`).
#[cfg(target_os = "linux")]
const CHIP_WAIT: std::time::Duration = std::time::Duration::from_millis(3000);
#[cfg(target_os = "linux")]
const CHIP_RETRY_EVERY: std::time::Duration = std::time::Duration::from_millis(50);

/// BaseOS on the H700: its kernel has no System V IPC, so ALSA cannot mix (no dmix) and pocket-ui's menu sounds and the
/// game take turns on the chip (`deploy/baseos/asoundrc`). The menu closes its stream as the game starts, but the launch
/// click may still be playing: the game waits for the chip a little instead of starting without sound. Elsewhere a
/// mixer or PipeWire shares the chip, and nothing waits.
#[cfg(target_os = "linux")]
fn chip_wait() -> std::time::Duration {
    chip_wait_on(crate::device::baseos_host())
}

#[cfg(target_os = "linux")]
fn chip_wait_on(baseos: bool) -> std::time::Duration {
    if baseos { CHIP_WAIT } else { std::time::Duration::ZERO }
}

/// `open` until it gives a stream, every `every` for at most `wait` (stopped early by `stop`); one try when `wait` is zero.
#[cfg(target_os = "linux")]
fn wait_for_chip<O>(
    mut open: impl FnMut() -> Option<O>,
    wait: std::time::Duration,
    every: std::time::Duration,
    stop: Option<&std::sync::atomic::AtomicBool>,
) -> Option<O> {
    let t0 = std::time::Instant::now();
    let mut tries = 0u32;
    loop {
        tries += 1;
        if let Some(sink) = open() {
            if tries > 1 {
                println!("audio: the sound chip was free after {} ms", t0.elapsed().as_millis());
            }
            return Some(sink);
        }
        if t0.elapsed() >= wait || stop.is_some_and(|s| s.load(Ordering::Relaxed)) {
            if !wait.is_zero() {
                eprintln!("audio: the sound chip stayed busy for {} ms; the game starts without sound", t0.elapsed().as_millis());
            }
            return None;
        }
        sleep_until(every.min(wait.saturating_sub(t0.elapsed())), stop);
    }
}

/// A new stream after the old one failed, tried for `REOPEN_FOR`; None when none comes or the audio is being closed.
fn reopen_stream(reopen: &impl Fn(Ring) -> Option<Sink>, ring: Ring, stopped: &impl Fn() -> bool) -> Option<Sink> {
    let t0 = std::time::Instant::now();
    eprintln!("audio: the stream failed; opening a new one");
    while !stopped() && t0.elapsed() < REOPEN_FOR {
        if let Some(s) = reopen(ring) {
            println!("audio: new stream ({}) after {} ms", s.name(), t0.elapsed().as_millis());
            crate::trace::step("audio: stream reopened");
            return Some(s);
        }
        std::thread::sleep(REOPEN_EVERY);
    }
    eprintln!("audio: no new stream; the game goes on without sound");
    None
}

/// The queue the rate control steers towards, in frames: `small` while the graph runs at the game's small quantum.
fn target_frames(heavy: bool, small: bool) -> usize {
    let base = if heavy { HEAVY_TARGET_MS } else { TARGET_MS };
    let ms = std::env::var("POCKET_CORE_AUDIO_MS").ok().and_then(|v| v.parse().ok()).unwrap_or(if small { base } else { base.max(CYCLE_TARGET_MS) });
    out_rate() as usize * ms.max(crate::platform::audio_backend::minimum_queue_ms() as usize).clamp(8, 200) / 1000
}

fn cadence_target_frames(core_fps: f64, display_hz: f64) -> usize {
    if (0.95..1.05).contains(&(display_hz / core_fps)) {
        return 0;
    }
    let ms = (2000.0 / core_fps.max(1.0)).ceil().clamp(CYCLE_TARGET_MS as f64, 200.0);
    out_rate() as usize * ms as usize / 1000
}

/// The regular delivery, never the sometimes very large first SPU buffer after loading a state.
fn delivery_frames(core_fps: f64, display_hz: f64) -> usize {
    // Match pocket-core's sync_audio_rate: near the display rate, run once per refresh.
    let fps = if (0.95..1.05).contains(&(display_hz / core_fps)) {
        display_hz
    } else {
        core_fps.min(display_hz)
    };
    (out_rate() as f64 / fps.max(1.0)).ceil() as usize
}

/// The writer tests the fill after a push, while rate control observes it before a push. Start
/// with that target plus one regular delivery; otherwise its one-second warmup adopts a
/// reference up to a source frame too low and takes over a minute to recover. This applies
/// to the 48 ms PAL/cycle target too, not only the short speaker queue.
fn restart_frames(target: usize, delivery: usize) -> usize {
    // The steady target is a before-push measurement; startup/resume is tested after a push.
    target.saturating_add(delivery)
}

/// How fast the rate control's reference moves to the target, as a share of the frames pushed: 0.02 % of the pitch
/// (0.35 cents) at most. A queue that starts a few ms off its target (the first graph cycles, a stream just linked)
/// is brought there over a minute instead of with a glide of 2-4 cents over ten seconds (scripts/audio-bench).
const REFERENCE_SLEW: f64 = 0.0002;
/// Seconds of playing at the core's own pitch before the control starts and takes the averaged fill as its reference.
/// About the average's time constant; longer let a clock far off (0.3 %) empty the 20 ms queue in the meantime.
const WARM_S: f64 = 1.0;

/// Dynamic rate control: how far to step through the core's samples per output sample, from the queue's fill.
#[derive(Default)]
struct RateControl {
    /// The fill averaged over about a second (`FILL_SMOOTH`); None before the first push.
    fill: Option<f64>,
    /// Second-stage smoothed fill for estimating recovery velocity without cycle sawtooth.
    fill_slow: Option<f64>,
    /// The fill the control holds: the average once the first `WARM_S` have played, moving to the target by
    /// `REFERENCE_SLEW`; None until then.
    reference: Option<f64>,
    /// Output frames pushed since the writer started, for `WARM_S`.
    warm: f64,
    /// The target last seen: a new one (the output moved to or from Bluetooth) is taken at once.
    target: usize,
    /// Slow steady-state clock-drift trim (clamped to ±`MAX_DRIFT`), preserved across pauses because
    /// the physical display and DAC clocks do not change across a menu pause.
    drift: f64,
    /// Active post-drop or post-pause recovery phase during which slow drift adaptation stays locked.
    recovering: bool,
    /// Remaining minimum holdoff time (seconds) before `recovering` may clear on stalled fill.
    drift_holdoff: f64,
    /// Re-anchor smoothed fills on the first steady frame after a non-steady drop so `fill_slow`
    /// starts from the post-drop level instead of lagging downward with a false negative velocity.
    reanchor_on_steady: bool,
}

impl RateControl {
    fn reset_drift(&mut self) {
        self.drift = 0.0;
    }

    /// `ratio` is the core's rate over the output's; `fill`, `target` and `pushed` (this push's output) in frames.
    /// `playing`: the writer has started; before that the queue only fills, and steering on it (towards more samples, a
    /// lower pitch) overfilled it and took seconds at full skew to drain: -8 then +9 cents after every start. For
    /// `WARM_S` after that the pitch stays at the learned drift baseline while the average settles.
    #[cfg(test)]
    fn step(&mut self, ratio: f64, fill: usize, target: usize, pushed: f64, playing: bool) -> f64 {
        self.step_with(ratio, fill, target, pushed, playing, true)
    }

    /// [`Self::step`] with `steady` indicating plain, un-stalled playback (false during CPU drops,
    /// catch-up bursts, fast-forward, rewind, or output stalls so transient starvation never winds up `drift`).
    fn step_with(&mut self, ratio: f64, fill: usize, target: usize, pushed: f64, playing: bool, steady: bool) -> f64 {
        if !playing {
            let had_played = self.reference.is_some() || self.warm > 0.0;
            self.fill = None;
            self.fill_slow = None;
            self.reference = None;
            self.warm = 0.0;
            self.target = 0;
            self.reanchor_on_steady = false;
            if had_played {
                self.recovering = true;
                self.drift_holdoff = DRIFT_HOLDOFF_S;
            }
            return ratio * (1.0 - self.drift);
        }
        let target_f = (target as f64).max(1.0);
        if !steady {
            // Freeze smoothed fill and drift trim across drops, bursts, stalls, fast-forward, or rewind,
            // and arm a recovery holdoff so refilling an emptied buffer cannot wind up a false drift trim.
            self.recovering = true;
            self.drift_holdoff = DRIFT_HOLDOFF_S;
            self.reanchor_on_steady = true;
            let clamped = match (self.reference, self.fill) {
                (Some(r), Some(avg)) => ((r - avg) / target_f).clamp(-1.0, 1.0),
                _ => 0.0,
            };
            let skew = (MAX_SKEW * clamped + self.drift).clamp(-(MAX_SKEW + MAX_DRIFT), MAX_SKEW + MAX_DRIFT);
            return ratio * (1.0 - skew);
        }
        let reanchored = std::mem::take(&mut self.reanchor_on_steady);
        let avg = if reanchored {
            fill as f64
        } else {
            match self.fill {
                Some(f) => f + (fill as f64 - f) * FILL_SMOOTH,
                None => fill as f64,
            }
        };
        let prev_slow = if reanchored { Some(avg) } else { self.fill_slow };
        let slow = match prev_slow {
            Some(s) if !reanchored => s + (avg - s) * FILL_SMOOTH,
            _ => avg,
        };
        self.fill = Some(avg);
        self.fill_slow = Some(slow);
        let target_changed = self.reference.is_some() && target != self.target;
        let reference = match self.reference {
            Some(_) if target != self.target => target as f64,
            Some(r) => r + (target as f64 - r).clamp(-pushed * REFERENCE_SLEW, pushed * REFERENCE_SLEW),
            None => {
                self.warm += pushed;
                if self.warm < out_rate() as f64 * WARM_S {
                    self.target = target;
                    return ratio * (1.0 - self.drift);
                }
                avg
            }
        };
        self.reference = Some(reference);
        self.target = target;
        let error = (reference - avg) / target_f;
        let clamped = error.clamp(-1.0, 1.0);
        if pushed > 0.0 && pushed <= target_f * 2.0 {
            let dt = pushed / out_rate() as f64;
            let v_max = MAX_SKEW * out_rate() as f64;
            let vel = prev_slow.map_or(0.0, |p| (slow - p) / dt);
            if self.recovering {
                self.drift_holdoff = (self.drift_holdoff - dt).max(0.0);
                if clamped.abs() <= DRIFT_DEADBAND {
                    self.recovering = false;
                } else if self.drift_holdoff <= 0.0 {
                    let recovery_vel = if clamped > 0.0 { vel } else { -vel };
                    if recovery_vel < RECOVERY_MIN_SHARE * v_max {
                        self.recovering = false;
                    }
                }
            }
            if !self.recovering && !target_changed && clamped.abs() > DRIFT_DEADBAND {
                // Scale velocity damping against proportional refill speed (`MAX_SKEW * out_rate`) so
                // damping stays consistent across 20 ms, 48 ms, and larger queue targets.
                let vel_share = vel / v_max;
                let excess = if clamped > 0.0 {
                    let eff = clamped - vel_share.max(0.0);
                    (eff - DRIFT_DEADBAND).max(0.0) / (1.0 - DRIFT_DEADBAND)
                } else {
                    let eff = clamped - vel_share.min(0.0);
                    (eff + DRIFT_DEADBAND).min(0.0) / (1.0 - DRIFT_DEADBAND)
                };
                self.drift = (self.drift + DRIFT_SLEW_PER_SEC * excess * dt).clamp(-MAX_DRIFT, MAX_DRIFT);
            }
        }
        // Running low -> produce slightly more output per input sample, and the other way round.
        let skew = (MAX_SKEW * clamped + self.drift).clamp(-(MAX_SKEW + MAX_DRIFT), MAX_SKEW + MAX_DRIFT);
        ratio * (1.0 - skew)
    }
}

/// The game's flags from `audio_route::Keeper` that the writer and the rate control go by.
#[derive(Clone)]
struct Route {
    small: Arc<std::sync::atomic::AtomicBool>,
    decided: Arc<std::sync::atomic::AtomicBool>,
    /// The Brick: headphones or the speaker (`Keeper::bluetooth_flag`).
    #[cfg(feature = "brick")]
    bluetooth: Arc<std::sync::atomic::AtomicBool>,
}

impl Route {
    /// No keeper (the tests): as the speaker at the small quantum.
    fn ring(route: &Option<Route>) -> Ring {
        match route {
            Some(r) if !r.small.load(Ordering::Relaxed) => Ring::Cycle,
            _ => Ring::Short,
        }
    }
}

/// How long the writer waits for the keeper's first look before it starts playing (it is a directory read, and a
/// `pw-metadata` of about 11 ms with a Bluetooth link).
const ROUTE_WAIT: std::time::Duration = std::time::Duration::from_millis(500);

pub struct Audio {
    queue: Arc<Mutex<VecDeque<i16>>>,
    in_rate: f64,
    /// The queue's target in frames at the small quantum and at a whole cycle (`target_frames`).
    targets: (usize, usize),
    /// Time-paced cores (e.g. PAL 50 Hz on a 60 Hz display) skip some display ticks. Their audio
    /// arrives less often than the writer's short reserve can bridge.
    cadence_target: Arc<AtomicUsize>,
    /// The reserve after the queue ran dry while playing ([`Audio::grow_after_underruns`]): 0 until then.
    grown: Arc<AtomicUsize>,
    grow: Arc<std::sync::atomic::AtomicBool>,
    startup_target: Arc<AtomicUsize>,
    startup_remaining: usize,
    startup_silent_trimmed: usize,
    startup_trim_peak: u16,
    startup_splice_step: u16,
    startup_return_frame: u64,
    delivery: Arc<AtomicUsize>,
    rate: RateControl,
    /// Whether the current frame is steady plain play (false on CPU drops, catch-up bursts, fast-forward or rewind).
    steady_pacing: bool,
    /// The writer plays (`RateControl::step`): false before it starts and during a pause.
    playing: Arc<std::sync::atomic::AtomicBool>,
    flags: Option<Route>,
    /// The producer hands over only after the chosen route has played and its smaller reserve fits.
    /// A first writer pop alone is too early: route selection can shrink 48 ms to 20 ms meanwhile.
    starting: bool,
    /// Core rate to 48 kHz (`resample`); `scratch` is its output before it goes into the queue.
    resampler: crate::resample::Resampler,
    scratch: Vec<i16>,
    pub underruns: Arc<Mutex<u64>>,
    /// Seconds after playback start of each underrun (first 1000).
    pub underrun_at: Arc<Mutex<Vec<f32>>>,
    /// What the server reports as still queued before the speaker, in µs (updated a few times a second).
    server_latency_us: Arc<AtomicU64>,
    paused: Arc<std::sync::atomic::AtomicBool>,
    /// The Brick's suspend: the writer closes the stream and waits (`hold`); `closed` is its answer.
    #[cfg(feature = "brick")]
    held: Arc<std::sync::atomic::AtomicBool>,
    #[cfg(feature = "brick")]
    closed: Arc<std::sync::atomic::AtomicBool>,
    pub backend: &'static str,
    /// Sets PipeWire's quantum for the output (speaker or Bluetooth) on a thread of its own, follows a change while
    /// the game plays and puts ROCKNIX's back when dropped (`audio_route::Keeper`). None in the tests.
    route: Option<crate::audio_route::Keeper>,
    /// Tells the writer thread to end (`Drop`), and hears when it has, with the stream closed.
    stop: Arc<std::sync::atomic::AtomicBool>,
    /// Wakes the writer thread immediately when `paused`, `held`, or `stop` changes.
    wake: Arc<(Mutex<()>, Condvar)>,
    ended: std::sync::mpsc::Receiver<()>,
    writer_finished: Arc<std::sync::atomic::AtomicBool>,
    diagnostics: Arc<crate::audio_diagnostics::Diagnostics>,
    queue_health: Arc<QueueHealth>,
    pw_stats: Option<crate::audio_pw_stats::Collector>,
}

/// How long a full queue at the start waits for an output that may stand.
const STANDING_CLOCK: std::time::Duration = std::time::Duration::from_millis(60);

fn codec_may_stand() -> bool {
    #[cfg(feature = "brick")]
    return crate::audio_target::codec_may_stand();
    #[cfg(not(feature = "brick"))]
    false
}

/// Queue observations are separate from device xruns. Startup/refill waits and intentional silence must stay
/// visible even when the old playing-only `underruns` counter is zero.
#[derive(Default)]
struct QueueHealth {
    gaps: gaps::Gaps,
    route_wait_polls: AtomicU64,
    prefill_waits: AtomicU64,
    prefill_missing_max: AtomicU64,
    prefill_silence_chunks: AtomicU64,
    paused_silence_chunks: AtomicU64,
    refill_silence_chunks: AtomicU64,
    playing_underruns: AtomicU64,
    playing_missing_frames: AtomicU64,
    input_frames: AtomicU64,
    resampled_frames: AtomicU64,
    dropped_frames: AtomicU64,
    preplay_dropped_frames: AtomicU64,
    startup_backpressure_us: AtomicU64,
    active_dropped_frames: AtomicU64,
    ever_played: std::sync::atomic::AtomicBool,
    /// Only a completed successful device write clears a startup timeout, never a queue pop.
    output_stalled: std::sync::atomic::AtomicBool,
    recovery_pending: std::sync::atomic::AtomicBool,
    output_stalls: AtomicU64,
    /// When the writer had its first samples and went to the output with them.
    first_write: std::sync::OnceLock<std::time::Instant>,
    /// Stored as fill + 1 so the default zero means there has not yet been a playing pop.
    min_playing_fill: AtomicU64,
    state: AtomicU64,
}

impl QueueHealth {
    /// Both pause fades emit real PCM too, including a pause entered during startup prefill.
    fn fade_chunk(&self, queue: &mut VecDeque<i16>, chunk: &mut [i16]) {
        self.ever_played.store(true, Ordering::Relaxed);
        self.gaps.break_gap();
        for sample in chunk { *sample = queue.pop_front().unwrap_or(0); }
    }

    fn enqueue(&self, queue: &mut VecDeque<i16>, samples: &[i16], target: usize, restart: usize) -> usize {
        // A repeated display picture (PAL on a 60 Hz screen) supplies nothing. Trimming here
        // threw away the resume reserve without replacing it, then starved the next real frame.
        if samples.is_empty() {
            return 0;
        }
        if self.output_stalled.load(Ordering::Relaxed) {
            let dropped = queue.len() / 2 + samples.len() / 2;
            queue.clear();
            self.record_drop(dropped, self.ever_played.load(Ordering::Relaxed));
            return dropped;
        }
        // A deliberately tiny bench target must still be able to reach its restart threshold.
        let limit = (target * 3).max(restart);
        let active = self.ever_played.load(Ordering::Relaxed);
        let fill = queue.len() / 2;
        let dropped = if active && fill > limit { fill - target } else { 0 };
        queue.drain(..dropped * 2);
        queue.extend(samples);
        self.record_drop(dropped, active);
        dropped
    }

    fn record_drop(&self, dropped: usize, active: bool) {
        self.dropped_frames.fetch_add(dropped as u64, Ordering::Relaxed);
        let counter = if active { &self.active_dropped_frames } else { &self.preplay_dropped_frames };
        counter.fetch_add(dropped as u64, Ordering::Relaxed);
    }

    /// Before the first sample, route selection/linking may take longer than the queue holds.
    /// Feed the complete first PCM in bounded pieces and let the writer make room. Cutting the
    /// prefix here skipped hundreds of milliseconds on a slow link; keeping an unbounded backlog
    /// instead would merely move that skip to the first active overflow check.
    /// `may_stand`: the output is silent and its clock may stand. Then a full queue is given up soon. A clock that
    /// runs makes room every few milliseconds and never gets there, so an outdated answer costs no sound. The time
    /// counts from the first write: a writer that still waits for this queue would never write again if it were emptied.
    fn enqueue_startup(&self, queue: &Mutex<VecDeque<i16>>, samples: &[i16], target: usize, restart: usize, may_stand: impl Fn() -> bool) -> usize {
        let mut remaining = samples;
        let mut progress = std::time::Instant::now();
        while !remaining.is_empty() {
            {
                let mut q = queue.lock().unwrap();
                if self.output_stalled.load(Ordering::Relaxed) {
                    return self.enqueue(&mut q, remaining, target, restart);
                }
                let room = (restart * 2).saturating_sub(q.len());
                let count = remaining.len().min(room) / 2 * 2;
                if count > 0 {
                    self.enqueue(&mut q, &remaining[..count], target, restart);
                    remaining = &remaining[count..];
                    progress = std::time::Instant::now();
                    continue;
                }
            }
            // A broken/closed output must not trap the emulation loop. Keep the loss visible,
            // as with the active overflow counter, rather than claim an intact PCM stream.
            let waited = progress.elapsed();
            if self.state.load(Ordering::Relaxed) == 4 || waited >= std::time::Duration::from_secs(2)
                || waited >= STANDING_CLOCK && self.first_write.get().is_some_and(|t| t.elapsed() >= STANDING_CLOCK) && may_stand() {
                // Serialize the timeout and write acknowledgement with queue access. Otherwise a
                // returning writer could clear the stall just before we retained stale muted PCM.
                let mut q = queue.lock().unwrap();
                self.output_stalled.store(true, Ordering::Relaxed);
                self.output_stalls.fetch_add(1, Ordering::Relaxed);
                let dropped = self.enqueue(&mut q, remaining, target, restart);
                eprintln!("audio: output stalled; discarding PCM until a write completes ({dropped} frames lost)");
                return dropped;
            }
            let t = std::time::Instant::now();
            std::thread::sleep(std::time::Duration::from_millis(1));
            self.startup_backpressure_us.fetch_add(t.elapsed().as_micros() as u64, Ordering::Relaxed);
        }
        0
    }

    /// Called after successful writes, including silence priming and pause writes. While the
    /// device clock stands, queue activity is not evidence that sound can leave the device.
    fn writer_progress(&self, queue: &Mutex<VecDeque<i16>>) {
        if self.output_stalled.load(Ordering::Relaxed) {
            let mut q = queue.lock().unwrap();
            self.record_drop(q.len() / 2, self.ever_played.load(Ordering::Relaxed));
            q.clear();
            self.recovery_pending.store(true, Ordering::Relaxed);
            self.output_stalled.store(false, Ordering::Relaxed);
        }
    }

    /// A late core frame must not throw away the audio already available. Like a threaded ALSA FIFO,
    /// consume the valid prefix and pad only the missing tail, keeping channel pairs in order.
    fn playing_chunk(&self, queue: &mut VecDeque<i16>, chunk: &mut [i16]) -> usize {
        self.ever_played.store(true, Ordering::Relaxed);
        let available = queue.len().min(chunk.len());
        for sample in &mut chunk[..available] {
            *sample = queue.pop_front().unwrap();
        }
        chunk[available..].fill(0);
        let missing = (chunk.len() - available) / 2;
        self.gaps.observe(chunk.len()/2,available/2);
        self.observe_fill(queue.len() / 2);
        if missing > 0 {
            self.playing_underruns.fetch_add(1, Ordering::Relaxed);
            self.playing_missing_frames.fetch_add(missing as u64, Ordering::Relaxed);
        }
        missing
    }

    fn observe_fill(&self, frames: usize) {
        let value = frames as u64 + 1;
        // Only the writer updates this minimum; diagnostic readers never reset it.
        let old = self.min_playing_fill.load(Ordering::Relaxed);
        self.min_playing_fill.store(if old == 0 { value } else { old.min(value) }, Ordering::Relaxed);
    }

    fn prefill_wait(&self, missing: usize) {
        self.prefill_waits.fetch_add(1, Ordering::Relaxed);
        self.prefill_missing_max.fetch_max(missing as u64, Ordering::Relaxed);
    }

    fn snapshot(&self) -> serde_json::Value {
        let read = |a: &AtomicU64| a.load(Ordering::Relaxed);
        serde_json::json!({
            "state": match read(&self.state) { 0 => "prefill", 1 => "playing", 2 => "paused", 3 => "refill", _ => "stopped" },
            "prefill_wait_polls": read(&self.prefill_waits),
            "route_wait_polls": read(&self.route_wait_polls),
            "prefill_missing_max_frames": read(&self.prefill_missing_max),
            "prefill_silence_chunks": read(&self.prefill_silence_chunks),
            "paused_silence_chunks": read(&self.paused_silence_chunks),
            "refill_silence_chunks": read(&self.refill_silence_chunks),
            "playing_underruns": read(&self.playing_underruns),
            "playing_silence_frames": read(&self.playing_missing_frames),
            "playing_missing_frames": read(&self.playing_missing_frames),
            "startup_missing_burst_max_frames": self.gaps.startup(),
            "startup_last_missing_frame": self.gaps.startup_last(),
            "steady_missing_burst_max_frames": self.gaps.steady(),
            "input_frames": read(&self.input_frames), "resampled_frames": read(&self.resampled_frames),
            "dropped_frames": read(&self.dropped_frames),
            "preplay_dropped_frames": read(&self.preplay_dropped_frames),
            "startup_backpressure_us": read(&self.startup_backpressure_us),
            "output_stalled": self.output_stalled.load(Ordering::Relaxed),
            "output_stalls": read(&self.output_stalls),
            "active_dropped_frames": read(&self.active_dropped_frames),
            "min_playing_fill_frames": read(&self.min_playing_fill).checked_sub(1)
        })
    }
}

/// How long `Audio::drop` waits for the writer thread to close the stream; a write blocks for one chunk at most
/// unless the server hangs, and then the thread is left to end on its own.
const STOP_WAIT: std::time::Duration = std::time::Duration::from_millis(300);

impl Drop for Audio {
    fn drop(&mut self) {
        // The writer thread used to outlive this: waiting forever for the prefill, or writing silence.
        self.stop.store(true, Ordering::SeqCst);
        {
            let _g = self.wake.0.lock().unwrap_or_else(|e| e.into_inner());
            self.wake.1.notify_all();
        }
        let _ = self.ended.recv_timeout(STOP_WAIT);
        let pw = self.pw_stats.as_mut().map(|s| s.finish());
        println!("audio session {}", self.diagnostics_value(pw));
        // After the stream has closed, as before: ROCKNIX's quantum back unless `keep_quantum` (the keeper waits).
        drop(self.route.take());
    }
}

impl Audio {
    /// Stop playback and report whether the writer actually dropped the sink. A timeout or a
    /// disconnected writer without that acknowledgement leaves the next player waiting for exit.
    pub fn close(self) -> bool {
        let finished = self.writer_finished.clone();
        drop(self);
        finished.load(Ordering::Acquire)
    }

    /// Leaves PipeWire's quantum as the game set it when the stream closes: the next pocket-core game, starting
    /// while this one ends (`fast_switch`), sets the same and must not have it put back under it.
    pub fn keep_quantum(&mut self) {
        if let Some(r) = &self.route {
            r.keep();
        }
    }

    /// The sound goes to a Bluetooth sink, as last seen (Pixel Path: its delay isn't the speaker's).
    pub fn bluetooth(&self) -> bool {
        self.route.as_ref().is_some_and(|r| r.bluetooth())
    }

    /// Opens a 48 kHz stereo stream; None when no audio server is available. `heavy` (3D cores) gets
    /// the longer queue, `HEAVY_TARGET_MS`.
    pub fn open(in_rate: f64, heavy: bool) -> Option<Audio> {
        Self::open_with_stop(in_rate, heavy, None)
    }

    /// Like [`Audio::open`], aborting any synchronous PipeWire recovery immediately if `stop` is raised
    /// (for example on SIGTERM during game startup).
    pub fn open_until(in_rate: f64, heavy: bool, stop: &'static std::sync::atomic::AtomicBool) -> Option<Audio> {
        Self::open_with_stop(in_rate, heavy, Some(stop))
    }

    fn open_with_stop(in_rate: f64, heavy: bool, stop: Option<&'static std::sync::atomic::AtomicBool>) -> Option<Audio> {
        // Fit a known large cycle at the first open. Opening a 10 ms ring under a configured 512/1024
        // quantum and then replacing it could xrun during startup, before a single core sample played.
        // Android keeps its own low-latency stream policy.
        let configured = game_quantum();
        #[cfg(target_os = "linux")]
        let ring = if !crate::audio_route::short_quantum(Some(configured)) { Ring::Cycle } else { Ring::Short };
        #[cfg(not(target_os = "linux"))]
        let ring = Ring::Short;
        let sink = open_game_until(ring, stop)?;
        // The pulse path can't go below 1024 per client anyway; only the native stream gains. The quantum is set on
        // the keeper's thread (it may ask PipeWire for the default sink first), not here: this only starts it.
        let frames = if sink.uses_graph() { configured } else { 0 };
        let route = Some(crate::audio_route::Keeper::spawn(frames));
        #[cfg(not(feature = "brick"))]
        let flags = route.as_ref().map(|k| Route { small: k.small_flag(), decided: k.decided_flag() });
        #[cfg(feature = "brick")]
        let flags = route.as_ref().map(|k| Route { small: k.small_flag(), decided: k.decided_flag(), bluetooth: k.bluetooth_flag() });
        let mut audio = Audio::start_inner(sink, in_rate, heavy, route, flags, |r, s| open_game_until(r, Some(s)));
        audio.opened(std::env::var_os(PW_STATS_ENV).is_some());
        Some(audio)
    }

    /// After `open`: the PipeWire sampler only for a bench that asks (`PW_STATS_ENV`, or `audio stats` later through
    /// `observe_pipewire`). In every game it ran `pw-dump` twice and `pw-top` every 2 s, about 7 processes a second
    /// beside the game (vdev, review 0.3), on the H700's A53 cores too.
    fn opened(&mut self, observe: bool) {
        if observe {
            self.observe_pipewire();
        }
    }

    /// Starts sampling PipeWire's per-node errors for `diagnostics` (`audio_pw_stats`), once; a no-op when running.
    pub fn observe_pipewire(&mut self) {
        if self.pw_stats.is_none() {
            self.pw_stats = Some(crate::audio_pw_stats::Collector::start());
        }
    }

    /// The writer thread for `sink`, and the queue it plays from. `reopen` opens a new stream when this one fails
    /// (`REOPEN_FOR`; the tests give one that can't).
    #[cfg(test)]
    fn start(sink: Sink, in_rate: f64, heavy: bool, route: Option<crate::audio_route::Keeper>, reopen: fn(Ring) -> Option<Sink>) -> Audio {
        #[cfg(not(feature = "brick"))]
        let flags = route.as_ref().map(|k| Route { small: k.small_flag(), decided: k.decided_flag() });
        #[cfg(feature = "brick")]
        let flags = route.as_ref().map(|k| Route { small: k.small_flag(), decided: k.decided_flag(), bluetooth: k.bluetooth_flag() });
        Self::start_with(sink, in_rate, heavy, route, flags, reopen)
    }

    /// `start` with the keeper's flags given apart (the tests give them without a keeper).
    #[cfg(test)]
    fn start_with(
        sink: Sink,
        in_rate: f64,
        heavy: bool,
        route: Option<crate::audio_route::Keeper>,
        flags: Option<Route>,
        reopen: fn(Ring) -> Option<Sink>,
    ) -> Audio {
        Self::start_inner(sink, in_rate, heavy, route, flags, move |r, _| reopen(r))
    }

    fn start_inner<R>(
        mut sink: Sink,
        in_rate: f64,
        heavy: bool,
        route: Option<crate::audio_route::Keeper>,
        flags: Option<Route>,
        reopen: R,
    ) -> Audio
    where
        R: Fn(Ring, &std::sync::atomic::AtomicBool) -> Option<Sink> + Send + 'static,
    {
        #[cfg(target_os = "linux")]
        let route_wake: Option<Box<dyn Fn() + Send>> =
            route.as_ref().map(|k| Box::new(k.waker()) as Box<dyn Fn() + Send>);
        let backend = sink.name();
        let diagnostics = Arc::new(crate::audio_diagnostics::Diagnostics::default());
        sink.observe(diagnostics.clone());
        let queue_health = Arc::new(QueueHealth::default());
        let health = queue_health.clone();
        let writer_diagnostics = diagnostics.clone();
        let queue = Arc::new(Mutex::new(VecDeque::with_capacity(out_rate() as usize)));
        let underruns = Arc::new(Mutex::new(0));
        let underrun_at = Arc::new(Mutex::new(Vec::new()));
        let server_latency_us = Arc::new(AtomicU64::new(0));
        let paused = Arc::new(std::sync::atomic::AtomicBool::new(false));
        #[cfg(feature = "brick")]
        let (held, closed) = (Arc::new(std::sync::atomic::AtomicBool::new(false)), Arc::new(std::sync::atomic::AtomicBool::new(false)));
        #[cfg(feature = "brick")]
        let (hold, closed_ack) = (held.clone(), closed.clone());
        let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let wake = Arc::new((Mutex::new(()), Condvar::new()));
        let writer_wake = wake.clone();
        let (ended_tx, ended) = std::sync::mpsc::channel();
        let playing = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let writer_finished = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let finished = writer_finished.clone();
        let (q, u, ua, lat, p, halt, fl, started) =
            (queue.clone(), underruns.clone(), underrun_at.clone(), server_latency_us.clone(), paused.clone(), stop.clone(), flags.clone(), playing.clone());
        let writer_stop = halt.clone();
        let stopped = move || halt.load(Ordering::Relaxed);
        // The queue's target for each `Ring` (read once: POCKET_CORE_AUDIO_MS).
        let targets = (target_frames(heavy, true), target_frames(heavy, false));
        let cadence_target = Arc::new(AtomicUsize::new(0));
        // Android: a phone whose queue ran dry once gets the heavy cores' reserve for the rest of the game.
        let grow_here = cfg!(target_os = "android");
        let grown = Arc::new(AtomicUsize::new(if grow_here { GROWN_FRAMES.load(Ordering::Relaxed) } else { 0 }));
        let grow = Arc::new(std::sync::atomic::AtomicBool::new(grow_here));
        let (writer_grown, writer_grow, target_grown) = (grown.clone(), grow.clone(), grown.clone());
        let startup_target = Arc::new(AtomicUsize::new(0));
        let startup_reserve = startup_target.clone();
        let first_queue = queue_health.clone();
        let delivery = Arc::new(AtomicUsize::new(out_rate() as usize / 60));
        let writer_delivery = delivery.clone();
        let cadence = cadence_target.clone();
        let target_for = move |ring: Ring| {
            let base = if ring == Ring::Short { targets.0 } else { targets.1 };
            startup::writer_target(base.max(cadence.load(Ordering::Relaxed)).max(target_grown.load(Ordering::Relaxed)),
                startup_reserve.load(Ordering::Relaxed), first_queue.ever_played.load(Ordering::Relaxed))
        };
        #[cfg(test)]
        let test_gain = current_test_gain_state();
        std::thread::spawn(move || {
            #[cfg(test)]
            let _test_gain = bind_test_gain_state(test_gain);
            // Runs until the stream fails or `Audio` is dropped; then the stream is closed and the drop hears of it.
            let mut play = || {
                let mut chunk = vec![0i16; CHUNK_FRAMES * 2];
                // The keeper's first look (speaker or Bluetooth, the quantum set) decides the buffer: waited for here,
                // beside the core's first frames, not in `open`.
                let t0 = std::time::Instant::now();
                while fl.as_ref().is_some_and(|f| !f.decided.load(Ordering::Relaxed)) && t0.elapsed() < ROUTE_WAIT {
                    health.route_wait_polls.fetch_add(1, Ordering::Relaxed);
                    if stopped() {
                        return;
                    }
                    let guard = writer_wake.0.lock().unwrap_or_else(|e| e.into_inner());
                    if !stopped() {
                        #[cfg(feature = "brick")]
                        let woke = hold.load(Ordering::Acquire);
                        #[cfg(not(feature = "brick"))]
                        let woke = false;
                        if !woke {
                            let _ = writer_wake.1.wait_timeout(guard, std::time::Duration::from_millis(2));
                        }
                    }
                }
                crate::trace::step("audio: route wait ended");
                // The server swallows data at wire speed until its own buffer is full (about 100 ms on this
                // PipeWire). Fill that with silence first; otherwise it empties our queue in one go
                // and the first seconds glitch. The first blocked write can still be stream linking:
                // a second paced write proves that the following fast buffer-fill has ended too.
                let silence = vec![0i16; CHUNK_FRAMES * 2];
                let prefill = |sink: &mut Sink| {
                    let mut paced = 0;
                    for _ in 0..200 {
                        if stopped() { break; }
                        let t = std::time::Instant::now();
                        health.prefill_silence_chunks.fetch_add(1, Ordering::Relaxed);
                        if sink.write(&silence) { health.writer_progress(&q); }
                        let elapsed = t.elapsed();
                        crate::mark!("audio-prime", "write_us={}", elapsed.as_micros());
                        if elapsed > std::time::Duration::from_millis(4) {
                            paced += 1;
                            if paced >= 2 { break; }
                        }
                    }
                };
                // A buffer for the cycle the graph runs at (`Ring`), before the first sample and whenever the output
                // or the quantum changes while the game plays (headphones connected or switched off).
                #[cfg(not(feature = "brick"))]
                let fit = |sink: &mut Sink, _before_queue: bool| {
                    let want = Route::ring(&fl);
                    if sink.ring().is_some_and(|r| r != want) {
                        if let Some(mut new) = reopen(want, &writer_stop) {
                            new.observe(writer_diagnostics.clone());
                            println!("audio: {want:?} buffer ({} ms)", want.us() / 1000);
                            *sink = new;
                            prefill(sink);
                        }
                    }
                };
                // The Brick also opens it again when the headphones came or went: ALSA's "pipewire" then names BlueALSA or the
                // chip (`audio_route::brick_route`). BaseOS and PaperPlane look for the wanted target every 250 ms
                // (`audio_target`) and keep the actual backend target separate from it for bounded retries.
                #[cfg(feature = "brick")]
                let tracked = sink.opened_target().is_some();
                // The keeper's flag comes up to `CHECK_EVERY` after the target. On PaperPlane the target alone counts:
                // the late flag would read as another change and open the new stream again and again until then.
                #[cfg(feature = "brick")]
                let flag_counts = !tracked || crate::baseos::host();
                #[cfg(feature = "brick")]
                let initial_desired = tracked.then(crate::audio_target::active_target).flatten();
                #[cfg(feature = "brick")]
                let initial_opened = if tracked {
                    sink.opened_target().or_else(|| initial_desired.clone())
                } else {
                    None
                };
                #[cfg(feature = "brick")]
                let bluetooth_flag = fl.clone();
                #[cfg(feature = "brick")]
                let bt_now = move |on_bt: bool| {
                    if flag_counts { bluetooth_flag.as_ref().is_some_and(|r| r.bluetooth.load(Ordering::Relaxed)) } else { on_bt }
                };
                #[cfg(feature = "brick")]
                let route_state = std::cell::RefCell::new(RouteState::new(
                    tracked,
                    bt_now(initial_opened.as_ref().is_some_and(|t| t.is_bluetooth())),
                    initial_opened,
                    initial_desired,
                    std::time::Instant::now(),
                ));
                #[cfg(feature = "brick")]
                let mut last_target_check = std::time::Instant::now();
                #[cfg(feature = "brick")]
                let mut fit = |sink: &mut Sink, before_queue: bool| -> bool {
                    let want = Route::ring(&fl);
                    let bt = bt_now(route_state.borrow().on_bt);
                    let now = std::time::Instant::now();
                    let check_now = {
                        let st = route_state.borrow();
                        tracked
                            && (before_queue
                                || st.reopen_now
                                || bt != st.on_bt
                                || last_target_check.elapsed() >= std::time::Duration::from_millis(250))
                    };
                    let next_target = if check_now {
                        last_target_check = now;
                        crate::audio_target::active_target()
                    } else {
                        None
                    };
                    let (should_reopen, moved, volume_sync) = route_state.borrow_mut().plan_reopen(
                        sink.ring().is_some_and(|r| r != want),
                        next_target.as_ref(),
                        bt,
                        now,
                    );
                    if volume_sync {
                        crate::audio_target::sync_volume_async();
                    } else if check_now {
                        // A USB card connected before the game's stream opened is no change: its mixer is asked for here.
                        crate::baseos::settle_volume();
                    }
                    if !should_reopen {
                        return false;
                    }
                    // A new buffer on the same device (or any move between tracked targets): close the old ALSA stream first so
                    // an exclusive PCM (BaseOS) never refuses the next open with EBUSY and a hotplugged speaker is silent first.
                    if (!moved || tracked) && (sink.is_native_brick_pcm() || (sink.is_alsa() && crate::audio_route::native_alsa_host())) {
                        sink.close();
                    }
                    // Headphones (Bluetooth or USB-C) dropping fall back to the built-in speaker: latch immediate
                    // silence before reopening on the speaker when Headphone pause is enabled.
                    {
                        let mut st = route_state.borrow_mut();
                        let prev = st.opened_target.clone();
                        let desired_for_mute = next_target.clone().or_else(|| st.desired_target.clone());
                        if moved {
                            st.maybe_latch_disconnect_mute(
                                prev.as_ref(),
                                desired_for_mute.as_ref(),
                                bt,
                                before_queue,
                                headphone_pause(),
                                p.load(Ordering::Relaxed),
                            );
                        }
                    }
                    if let Some(mut new) = reopen(want, &writer_stop) {
                        new.observe(writer_diagnostics.clone());
                        let desired = next_target.or_else(|| route_state.borrow().desired_target.clone());
                        let actual = if tracked {
                            new.opened_target().or_else(|| desired.clone())
                        } else {
                            None
                        };
                        let dest_note = if !moved {
                            ""
                        } else if let Some(ref t) = actual {
                            match t {
                                crate::audio_target::AudioTarget::Bluetooth(_) => ", to Bluetooth headphones",
                                crate::audio_target::AudioTarget::Usb { .. } => ", to USB audio",
                                crate::audio_target::AudioTarget::Hdmi => ", to HDMI",
                                crate::audio_target::AudioTarget::Codec => ", to the speaker",
                            }
                        } else if bt {
                            ", to the headphones"
                        } else {
                            ", to the speaker"
                        };
                        println!("audio: {want:?} buffer ({} ms){dest_note}", want.us() / 1000);
                        *sink = new;
                        route_state.borrow_mut().record_opened(
                            actual,
                            desired,
                            bt,
                            before_queue,
                            headphone_pause(),
                            p.load(Ordering::Relaxed),
                            std::time::Instant::now(),
                        );
                        // A native PCM starts its hardware clock on these
                        // writes. Leave it prepared across the startup queue
                        // wait or while still paused; prefill runs once play
                        // resumes. Pulse/BlueALSA still link right away.
                        let keep_prepared = sink.is_native_brick_pcm() && (before_queue || p.load(Ordering::Acquire));
                        if !keep_prepared {
                            prefill(sink);
                        }
                        true
                    } else {
                        route_state.borrow_mut().next_try = std::time::Instant::now() + std::time::Duration::from_millis(500);
                        false
                    }
                };
                // Opened again before the queue fills, not after: the silence in it blocks until WirePlumber has linked
                // the new stream, and the core's frames meanwhile overfilled the queue by up to 100 ms, which the rate
                // control then drained at +5 cents for ten seconds (scripts/audio-bench).
                fit(&mut sink, true);
                // Match the before-push rate-control reference, rather than starting a delivery low.
                loop {
                    let buffered = q.lock().unwrap().len() / 2;
                    let target = restart_frames(target_for(Route::ring(&fl)), writer_delivery.load(Ordering::Relaxed));
                    if buffered >= target { break; }
                    // Asleep before the first sample: the queue won't fill, the hold below closes the stream.
                    #[cfg(feature = "brick")]
                    if hold.load(Ordering::Acquire) { break; }
                    health.prefill_wait(target - buffered);
                    if stopped() {
                        return;
                    }
                    let guard = writer_wake.0.lock().unwrap_or_else(|e| e.into_inner());
                    if !stopped() {
                        #[cfg(feature = "brick")]
                        let woke = hold.load(Ordering::Acquire);
                        #[cfg(not(feature = "brick"))]
                        let woke = false;
                        if !woke {
                            let _ = writer_wake.1.wait_timeout(guard, std::time::Duration::from_millis(2));
                        }
                    }
                }
                let _ = health.first_write.set(std::time::Instant::now());
                // Prime immediately before consuming PCM: doing this before the queue waits
                // lets a newly running server drain its silence and burst-read the first PCM.
                // If sleep (`hold`) arrived before the first sample, skip priming so the stream closes at once.
                #[cfg(feature = "brick")]
                let held_before_start = hold.load(Ordering::Acquire);
                #[cfg(not(feature = "brick"))]
                let held_before_start = false;
                if !held_before_start {
                    prefill(&mut sink);
                    crate::trace::step("audio: stream primed");
                }
                started.store(true, Ordering::Relaxed);
                health.state.store(1, Ordering::Relaxed);
                let start = std::time::Instant::now();
                let mut written = 0u64;
                // Startup uses the same short fade-in as resume, including after streaming a large
                // restored SPU packet. A pause before the first sample stays silent too.
                let mut was_paused = true;
                // Track live gain across chunks so night-volume steps and disconnect mutes ramp without clicks.
                #[cfg(feature = "brick")]
                let mut current_gain = effective_gain_for(route_state.borrow().opened_target.as_ref());
                #[cfg(not(feature = "brick"))]
                let mut current_gain = effective_gain();
                // This game's queue grew once already (a later game in the same process may grow again).
                let mut grew = false;
                while !stopped() {
                    // The Brick goes to sleep (pocket-core `sleep`): the stream closes and nothing is written until `wake`.
                    // A PCM that is open across the kernel's suspend fails its first write after it (counted as an xrun).
                    #[cfg(feature = "brick")]
                    if hold.load(Ordering::Acquire) {
                        // The old stream cannot consume PCM while the next one opens.
                        // Resume feeds through the same bounded backpressure as startup.
                        started.store(false, Ordering::Relaxed);
                        sink.close();
                        closed_ack.store(true, Ordering::Release);
                        crate::trace::step("audio: closed for sleep");
                        {
                            let mut guard = writer_wake.0.lock().unwrap_or_else(|e| e.into_inner());
                            while hold.load(Ordering::Acquire) && !stopped() {
                                guard = writer_wake.1.wait(guard).unwrap_or_else(|e| e.into_inner());
                            }
                        }
                        closed_ack.store(false, Ordering::Release);
                        if stopped() {
                            break;
                        }
                        {
                            let mut st = route_state.borrow_mut();
                            st.reopen_now = true;
                            st.next_try = std::time::Instant::now();
                        }
                        if fit(&mut sink, false) {
                            current_gain = effective_gain_for(route_state.borrow().opened_target.as_ref());
                        }
                        was_paused = true;
                        crate::trace::step("audio: open again after sleep");
                        // A freshly reopened native Brick PCM is already prepared with its clock stopped:
                        // if the game woke into the pause menu, park immediately instead of starting and draining it.
                        if p.load(Ordering::Acquire) && sink.is_native_brick_pcm() {
                            health.state.store(2, Ordering::Relaxed);
                            let mut guard = writer_wake.0.lock().unwrap_or_else(|e| e.into_inner());
                            while p.load(Ordering::Acquire) && !hold.load(Ordering::Acquire) && !stopped() {
                                guard = writer_wake.1.wait(guard).unwrap_or_else(|e| e.into_inner());
                            }
                            if !hold.load(Ordering::Acquire) && !stopped() {
                                prefill(&mut sink);
                            }
                        }
                        // Paused still (or refilling): the loop goes on writing silence at once, so the new ring never runs dry.
                        continue;
                    }
                    let paused;
                    {
                        paused = p.load(std::sync::atomic::Ordering::Relaxed);
                        let mut q = q.lock().unwrap();
                        if health.recovery_pending.swap(false, Ordering::Relaxed) {
                            was_paused = true;
                            started.store(false, Ordering::Relaxed);
                        }
                        // Paused (pause menu): silence, entered and left with a short fade instead of a
                        // click. What is still queued plays on after the pause, where it belongs.
                        let ramp = |chunk: &mut [i16], out: bool| {
                            for (i, s) in chunk.iter_mut().enumerate() {
                                let g = (i / 2) as f32 / CHUNK_FRAMES as f32;
                                *s = (*s as f32 * if out { 1.0 - g } else { g }) as i16;
                            }
                        };
                        let target = target_for(Route::ring(&fl));
                        if paused {
                            health.state.store(2, Ordering::Relaxed);
                            if !was_paused && q.len() >= chunk.len() {
                                health.fade_chunk(&mut q, &mut chunk);
                                ramp(&mut chunk, true);
                            } else {
                                chunk.fill(0);
                                health.paused_silence_chunks.fetch_add(1, Ordering::Relaxed);
                            }
                            was_paused = true;
                            // The rate control starts afresh after the pause (`RateControl::step`): the queue comes
                            // back up to a core frame off where it was, and steering that back glided the pitch 2 cents.
                            started.store(false, Ordering::Relaxed);
                        } else if was_paused {
                            // Back from a pause: wait until the core has refilled the queue, then fade in.
                            if q.len() >= restart_frames(target, writer_delivery.load(Ordering::Relaxed)) * 2 {
                                health.fade_chunk(&mut q, &mut chunk);
                                health.observe_fill(q.len() / 2);
                                ramp(&mut chunk, false);
                                was_paused = false;
                                started.store(true, Ordering::Relaxed);
                                health.state.store(1, Ordering::Relaxed);
                                // After the pause menu or a wake (`latency.py measure --wake`: the sound is back).
                                crate::trace::step("audio: playing again");
                            } else {
                                chunk.fill(0);
                                health.state.store(3, Ordering::Relaxed);
                                health.refill_silence_chunks.fetch_add(1, Ordering::Relaxed);
                            }
                        } else if health.playing_chunk(&mut q, &mut chunk) != 0 {
                            crate::mark!("audio-underrun", "missing_total={}", health.playing_missing_frames.load(Ordering::Relaxed));
                            // Once a game: the heavy cores' reserve, or a step above the one it ran dry with (a 60 fps
                            // game on a 90 Hz screen already has 48 ms).
                            if writer_grow.load(Ordering::Relaxed) && !grew {
                                grew = true;
                                let grown_to = (out_rate() as usize * HEAVY_TARGET_MS / 1000).max(target + out_rate() as usize * GROW_STEP_MS / 1000);
                                writer_grown.fetch_max(grown_to, Ordering::Relaxed);
                                GROWN_FRAMES.fetch_max(grown_to, Ordering::Relaxed);
                                // Refill as after a pause: silence inside the dropout that happened anyway until the
                                // core has filled the new reserve, then a fade in (not seconds of pitch change).
                                was_paused = true;
                                started.store(false, Ordering::Relaxed);
                            }
                            *u.lock().unwrap() += 1;
                            let mut at = ua.lock().unwrap();
                            if at.len() < 1000 {
                                at.push(start.elapsed().as_secs_f32());
                            }
                        }
                    }
                    #[cfg(feature = "brick")]
                    let target_gain = effective_gain_for(route_state.borrow().opened_target.as_ref());
                    #[cfg(not(feature = "brick"))]
                    let target_gain = effective_gain();
                    apply_block_gain(&mut chunk, &mut current_gain, target_gain);
                    crate::mark!("audio-write", "queued={} state={}", q.lock().unwrap().len() / 2,
                        health.state.load(Ordering::Relaxed));
                    // Blocks until the server has room: this thread runs at the sound card's pace.
                    if !sink.write(&chunk) {
                        // The stream is gone (the sound server was restarted, say around a deep sleep, or a
                        // USB-C DAC unplugged with -ENODEV): close first, run the SAME disconnect-mute decision
                        // before reopening on the speaker, then reopen.
                        #[cfg(feature = "brick")]
                        let (err_bt, err_desired) = {
                            sink.close();
                            let bt_now = bt_now(route_state.borrow().on_bt);
                            let desired = tracked.then(crate::audio_target::active_target).flatten();
                            let muted = route_state.borrow_mut().prepare_write_error_reopen(
                                desired.as_ref(),
                                bt_now,
                                headphone_pause(),
                                p.load(Ordering::Relaxed),
                            );
                            if muted {
                                current_gain = 0.0;
                            }
                            if tracked {
                                crate::audio_target::sync_volume_async();
                            }
                            (bt_now, desired)
                        };
                        let reopen_now_fn = |r: Ring| reopen(r, &writer_stop);
                        match reopen_stream(&reopen_now_fn, Route::ring(&fl), &stopped) {
                            Some(mut new) => {
                                new.observe(writer_diagnostics.clone());
                                #[cfg(feature = "brick")]
                                let actual = if tracked {
                                    new.opened_target().or_else(|| err_desired.clone())
                                } else {
                                    None
                                };
                                sink = new;
                                #[cfg(feature = "brick")]
                                {
                                    route_state.borrow_mut().record_opened(
                                        actual,
                                        err_desired,
                                        err_bt,
                                        false,
                                        headphone_pause(),
                                        p.load(Ordering::Relaxed),
                                        std::time::Instant::now(),
                                    );
                                    // Snap gain to the new sink's target immediately (0.0 for disconnect-muted speaker
                                    // or uninitialized USB DAC) so no old 1.0 leaks across a first-chunk ramp.
                                    current_gain = effective_gain_for(route_state.borrow().opened_target.as_ref());
                                }
                                // Re-sync PipeWire quantum and `small` ring policy after a sound-server restart.
                                #[cfg(target_os = "linux")]
                                if let Some(wake) = route_wake.as_ref() {
                                    wake();
                                }
                                // Prime the fresh backend ring and refill/fade in cleanly so PipeWire/ALSA
                                // cannot drain the software queue at wire speed right after a suspend/restart.
                                was_paused = true;
                                started.store(false, Ordering::Relaxed);
                                #[cfg(feature = "brick")]
                                let skip_prefill = p.load(Ordering::Acquire) && sink.is_native_brick_pcm();
                                #[cfg(not(feature = "brick"))]
                                let skip_prefill = false;
                                if !skip_prefill {
                                    prefill(&mut sink);
                                }
                                health.writer_progress(&q);
                            }
                            None => return,
                        }
                    } else {
                        health.writer_progress(&q);
                    }
                    // Neither API is thread-safe, so the writer thread is the one that asks.
                    written += 1;
                    if written.is_multiple_of(32) {
                        lat.store(sink.latency_us(), Ordering::Relaxed);
                    }
                    #[cfg(feature = "brick")]
                    if fit(&mut sink, false) {
                        current_gain = effective_gain_for(route_state.borrow().opened_target.as_ref());
                    }
                    #[cfg(not(feature = "brick"))]
                    fit(&mut sink, false);
                    #[cfg(feature = "brick")]
                    if paused && sink.park_after_pause() {
                        crate::trace::step("audio: paused PCM prepared");
                        // No PCM clock runs while the menu does work. The stream
                        // stays open/prepared; resume uses the same small buffer
                        // and fade-in, and sleep/stop remain independently visible.
                        let mut guard = writer_wake.0.lock().unwrap_or_else(|e| e.into_inner());
                        while p.load(Ordering::Acquire) && !hold.load(Ordering::Acquire) && !stopped() {
                            guard = writer_wake.1.wait(guard).unwrap_or_else(|e| e.into_inner());
                        }
                    }
                }
            };
            play();
            started.store(false, Ordering::Relaxed);
            health.state.store(4, Ordering::Relaxed);
            drop(sink);
            // The queue loop can stop before a blocking close returns. Only the closed stream acknowledges
            // completion; otherwise a timed-out Drop must keep writer_finished=false in the session evidence.
            finished.store(true, Ordering::Release);
            let _ = ended_tx.send(());
        });
        let mut resampler = crate::resample::Resampler::from_env();
        resampler.prepare(in_rate / out_rate() as f64);
        Audio {
            queue,
            in_rate,
            targets,
            cadence_target,
            grown,
            grow,
            startup_target,
            startup_remaining: 0,
            startup_silent_trimmed: 0,
            startup_trim_peak: 0,
            startup_splice_step: 0,
            startup_return_frame: 0,
            delivery,
            rate: RateControl::default(),
            steady_pacing: true,
            playing,
            flags,
            starting: true,
            resampler,
            scratch: Vec::new(),
            underruns,
            underrun_at,
            server_latency_us,
            paused,
            #[cfg(feature = "brick")]
            held,
            #[cfg(feature = "brick")]
            closed,
            backend,
            route,
            stop,
            wake,
            ended,
            writer_finished,
            diagnostics,
            queue_health,
            pw_stats: None,
        }
    }

    fn diagnostics_value(&self, pw: Option<crate::audio_pw_stats::Snapshot>) -> serde_json::Value {
        // Observe completion before reading its counters, so the release after close publishes the final writes.
        let writer_finished = self.writer_finished.load(Ordering::Acquire);
        serde_json::json!({
            "schema": 1, "backend": self.diagnostics.snapshot(), "queue": self.queue_health.snapshot(),
            "pipewire": pw, "playing": self.playing.load(Ordering::Relaxed),
            "queued_frames": self.queue.lock().unwrap().len() / 2,
            "writer_finished": writer_finished,
            "startup_reserve_frames": self.startup_target.load(Ordering::Relaxed),
            "startup_silent_trimmed_frames": self.startup_silent_trimmed,
            "startup_trim_peak": self.startup_trim_peak,
            "startup_splice_step": self.startup_splice_step,
            "startup_return_frame": self.startup_return_frame,
        })
    }

    /// Live session counters for benches. Null PipeWire data means no collector, never zero client xruns.
    pub fn diagnostics(&self) -> serde_json::Value {
        self.diagnostics_value(self.pw_stats.as_ref().map(|s| s.snapshot()))
    }

    /// After the system woke from sleep: ROCKNIX's wake hook (sleep.d/post/003-audio) has put the
    /// quantum back to 1024, so a game playing on the native stream to the speaker lowers it again (on the
    /// keeper's thread, pw-metadata takes a few ms), and one that now plays to Bluetooth leaves it.
    pub fn reassert_quantum(&self) {
        if let Some(r) = &self.route {
            r.wake();
        }
    }

    /// Silences the output while the game is paused (pause menu); the stream itself keeps running.
    pub fn pause(&self, on: bool) {
        crate::mark!("audio-pause", "{on}");
        if !on {
            set_disconnect_mute(false);
        }
        self.paused.store(on, Ordering::SeqCst);
        let _g = self.wake.0.lock().unwrap_or_else(|e| e.into_inner());
        self.wake.1.notify_all();
    }

    /// The Brick before its suspend: the writer closes the stream (`on`; true once it has, within `STOP_WAIT`), and
    /// opens a new one when let go. Use with `pause(true)`: the new stream starts with silence until the pause ends.
    #[cfg(feature = "brick")]
    pub fn hold(&self, on: bool) -> bool {
        crate::mark!("audio-hold", "{on}");
        self.held.store(on, Ordering::SeqCst);
        {
            let _g = self.wake.0.lock().unwrap_or_else(|e| e.into_inner());
            self.wake.1.notify_all();
        }
        if !on {
            return true;
        }
        let t0 = std::time::Instant::now();
        while !self.closed.load(Ordering::Acquire) {
            if t0.elapsed() >= STOP_WAIT || self.writer_finished.load(Ordering::Acquire) {
                return self.writer_finished.load(Ordering::Acquire);
            }
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        true
    }

    /// The pause menu opens (`menu_open`) or closes. Where one stream holds the sound chip (`audio_route::exclusive_pcm_host`,
    /// BaseOS: no dmix) the game's stream closes for the menu, whose sounds could not open otherwise (EBUSY), and opens
    /// again after it; elsewhere it stays open and quiet (`pause`). True once closed (or nothing to do).
    #[cfg(feature = "brick")]
    pub fn release_for_menu(&self, menu_open: bool) -> bool {
        if !crate::audio_route::exclusive_pcm_host() {
            return true;
        }
        self.hold(menu_open)
    }

    /// The queue the rate control steers towards now, in frames (`target_frames`).
    fn steady_target(&self) -> usize {
        let base = if Route::ring(&self.flags) == Ring::Short {
            self.targets.0
        } else {
            self.targets.1
        };
        base.max(self.cadence_target.load(Ordering::Relaxed)).max(self.grown.load(Ordering::Relaxed))
    }

    /// Whether a queue that ran dry while playing grows to the heavy cores' reserve (`HEAVY_TARGET_MS`) for the rest of
    /// the game. On by itself on Android only: phones differ in their sound path and their CPUs far more than the
    /// handhelds whose reserves were measured, and a reserve too thin for one crackles all game long (SNES and GBA on a
    /// Galaxy A06, 0.8.1, Discord 02.12.2026). A phone that never runs dry keeps the short reserve and its latency.
    pub fn grow_after_underruns(&self, on: bool) {
        self.grow.store(on, Ordering::Relaxed);
    }

    fn target(&self) -> usize {
        self.steady_target().max(self.startup_target.load(Ordering::Relaxed))
    }

    /// Android cold starts only. Return the reserve through >=50 ms stereo intervals below
    /// -60 dBFS with a short crossfade; a continuous score otherwise drains at one cent.
    /// Ordinary pitch correction stays off until the extra queued PCM has returned.
    pub fn reserve_startup(&mut self, system: &str) {
        let target = startup::target_frames(system);
        self.startup_target.store(target, Ordering::Relaxed);
        self.startup_remaining = if target == 0 { 0 } else { out_rate() as usize * 15 };
    }

    fn release_startup(&mut self) {
        if self.startup_remaining != 0 { return; }
        let desired = restart_frames(self.steady_target(), self.delivery.load(Ordering::Relaxed));
        let mut queue = self.queue.lock().unwrap();
        let excess = (queue.len() / 2).saturating_sub(desired);
        let trim = if excess == 0 {
            startup::Trim { frames: 0, peak: 0, nonzero_samples: 0, splice_step: 0 }
        } else {
            let Some(trim) = startup::trim_silence(&mut queue, excess) else { return; };
            trim
        };
        self.startup_silent_trimmed += trim.frames;
        self.startup_trim_peak=self.startup_trim_peak.max(trim.peak);
        self.startup_splice_step=self.startup_splice_step.max(trim.splice_step);
        // A >=50 ms quiet interval may return only part of the reserve. Keep
        // ordinary pitch correction disabled until all extra queued PCM is gone.
        let finished = queue.len() / 2 <= desired;
        if finished {
            self.startup_return_frame=self.queue_health.gaps.played();
            self.startup_target.store(0, Ordering::Relaxed);
            self.rate = RateControl::default();
        }
        crate::mark!("audio-startup-trim", "trimmed_frames={} peak={} nonzero_samples={} queued={} target={}",
            trim.frames, trim.peak, trim.nonzero_samples, queue.len() / 2, self.steady_target());
    }

    /// Tells rate control whether the upcoming push is steady plain playback (false on missed refreshes,
    /// catch-up bursts, fast-forward, or rewind so transient CPU drops do not wind up the slow drift trim).
    pub fn set_steady_pacing(&mut self, steady: bool) {
        self.steady_pacing = steady;
    }

    /// Adds one video frame's worth of core samples (interleaved stereo).
    pub fn push(&mut self, samples: &[i16]) {
        crate::mark!("audio-input", "frames={} rate={:.1}", samples.len() / 2, self.in_rate);
        let target = self.target();
        let startup = self.startup_target.load(Ordering::Relaxed) != 0;
        let fill = self.queue.lock().unwrap().len() / 2;
        let ratio = self.in_rate / out_rate() as f64;
        let pushed = samples.len() as f64 / 2.0 / ratio;
        let steady = self.steady_pacing && !self.queue_health.output_stalled.load(Ordering::Relaxed);
        let step = if startup && self.startup_remaining == 0 && fill > self.steady_target() {
            startup::drain_step(ratio)
        } else {
            self.rate.step_with(ratio, fill, target, pushed, self.playing.load(Ordering::Relaxed) && !startup, steady)
        };
        // Converted before the queue is locked again: the writer thread must not wait for the filter.
        self.scratch.clear();
        self.resampler.process(samples, step, &mut self.scratch);
        if mono() {
            downmix_mono(&mut self.scratch);
        }
        if startup { self.startup_remaining = self.startup_remaining.saturating_sub(self.scratch.len() / 2); }
        crate::mark!("audio-resample", "input={} output={} target={target} step={step:.10} nominal={ratio:.10} startup={startup}", samples.len() / 2, self.scratch.len() / 2);
        self.queue_health.input_frames.fetch_add(samples.len() as u64 / 2, Ordering::Relaxed);
        self.queue_health.resampled_frames.fetch_add(self.scratch.len() as u64 / 2, Ordering::Relaxed);
        let restart = restart_frames(target, self.delivery.load(Ordering::Relaxed));
        let dropped = if self.starting || !self.playing.load(Ordering::Relaxed) {
            let dropped = self.queue_health.enqueue_startup(&self.queue, &self.scratch, target, restart, codec_may_stand);
            // Keep flow control through the first playing pop. The producer may have queued for
            // 48 ms before the keeper chose 20 ms; the next call must drain that valid prefix,
            // not feed it to the active overflow cap. Recheck the live target after the wait.
            if self.queue_health.ever_played.load(Ordering::Relaxed)
                && self.flags.as_ref().is_none_or(|f| f.decided.load(Ordering::Relaxed))
                && target == self.target()
                && self.queue.lock().unwrap().len() / 2 <= restart
            {
                self.starting = false;
            }
            dropped
        } else {
            // Keep the existing active latency cap if the core ran far ahead.
            self.queue_health.enqueue(&mut self.queue.lock().unwrap(), &self.scratch, target, restart)
        };
        if dropped > 0 {
            // The average would remember the overfull queue for a second.
            self.rate.fill = Some(target as f64);
            self.rate.fill_slow = Some(target as f64);
        }
        if startup { self.release_startup(); }
        crate::mark!("audio-push", "input={} output={} queued={} playing={}", samples.len() / 2,
            self.scratch.len() / 2, self.queue.lock().unwrap().len() / 2, self.playing.load(Ordering::Relaxed));
    }

    /// Effective rate of the samples pushed per second of real time.
    pub fn set_input_rate(&mut self, rate: f64) {
        if self.in_rate > 0.0 && (rate - self.in_rate).abs() > self.in_rate * 1e-4 {
            self.rate.reset_drift();
        }
        self.resampler.prepare(rate / out_rate() as f64);
        self.in_rate = rate;
    }

    /// Update the source format when a core changes its sound or picture timing.
    pub fn set_source_timing(&mut self, sample_rate: f64, core_fps: f64, display_hz: f64) {
        self.set_frame_timing(core_fps, display_hz);
        self.set_input_rate(sample_rate);
    }

    /// [`Audio::set_source_timing`] for a player that runs the core once per display refresh near the display's rate
    /// (`core_pacing`): the samples come at the display's pace, so the input rate is the core's times the skew, as
    /// pocket-core's `sync_audio_rate` does on Linux. Off the display's rate the core's own rate stays.
    pub fn set_paced_timing(&mut self, sample_rate: f64, core_fps: f64, display_hz: f64) {
        self.set_frame_timing(core_fps, display_hz);
        self.set_input_rate(sample_rate * crate::core_pacing::audio_skew(core_fps, display_hz));
    }

    /// Match the reserve to the producer's cadence, also when a core changes video mode. Near the
    /// display rate it supplies every tick; otherwise use the longer queue and at least two source
    /// frames. This is a queue minimum, like the backend's minimum, not a resampler ratio change.
    pub fn set_frame_timing(&self, core_fps: f64, display_hz: f64) {
        self.cadence_target.store(cadence_target_frames(core_fps, display_hz), Ordering::Relaxed);
        self.delivery.store(delivery_frames(core_fps, display_hz), Ordering::Relaxed);
    }

    /// The rate set by `set_input_rate` (Pixel Path's Audio stage).
    pub fn input_rate(&self) -> f64 {
        self.in_rate
    }

    /// The queue the rate control steers towards, in ms.
    pub fn target_ms(&self) -> f64 {
        self.target() as f64 / out_rate() as f64 * 1000.0
    }

    pub fn buffered_ms(&self) -> f64 {
        self.queue.lock().unwrap().len() as f64 / 2.0 / out_rate() as f64 * 1000.0
    }

    /// A software renderer may omit a picture before starving the PCM writer.
    /// Two source frames cover cores which latch their skip one frame ahead.
    pub fn buffer_status(&self) -> (bool, u32, bool) {
        let active = self.playing.load(Ordering::Relaxed) && !self.paused.load(Ordering::Relaxed);
        let frames = self.queue.lock().unwrap().len() / 2;
        let delivery = self.delivery.load(Ordering::Relaxed);
        let target = self.target();
        let capacity = target.saturating_add(delivery).max(1);
        // A short low-latency route may hold less than two source frames.
        // Its healthy target must never request permanent frame skipping.
        let warning = delivery.saturating_mul(2).saturating_add(CHUNK_FRAMES).min(target * 3 / 4);
        (active, (frames.saturating_mul(100) / capacity).min(100) as u32,
            active && frames < warning)
    }

    /// Audio still in the server (PipeWire and the sound card) at the last measurement.
    pub fn server_ms(&self) -> f64 {
        self.server_latency_us.load(Ordering::Relaxed) as f64 / 1000.0
    }
}

/// The sound of films and music (Pocket Media): one to one. Nothing is resampled, stretched or dropped to fit a queue, and the writer
/// keeps the time of the film (`pocket_media_host::clock`). A game's sound has none of this and goes its own way above.
///
/// One thread owns the output. It opens it, writes, throws away what is no longer wanted and closes it, so there is never a second
/// stream beside one that hangs in the driver. Every jump, change of track or other film has a new `gen`. The writer looks at it between
/// any two parts the driver takes, and `View::silent` says when nothing older can be heard any more.
#[cfg(any(target_os = "linux", test))]
pub mod media {
    use super::{apply_block_gain, apply_gain, CHUNK_FRAMES};
    use crate::pocket_media_host::clock::{frames_to_us, now_us, us_to_frames, AudioClock, Heard};
    use std::collections::VecDeque;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::sync::{mpsc, Arc, Condvar, Mutex, MutexGuard};
    use std::time::Duration;

    /// Sound kept ready for the writer.
    const STOCK_US: i64 = 200_000;
    /// As much must be ready before sound starts again after it ran out.
    const RESTART_US: i64 = 100_000;
    /// Sound comes and goes over this long instead of with a click.
    const FADE_US: i64 = 10_000;
    /// The driver is asked for its delay after this many writes, about every 43 ms.
    const ASK_EVERY: u32 = 8;
    /// An output that doesn't open or fails is tried this often, this far apart.
    const TRIES: u32 = 3;
    const TRY_EVERY: Duration = Duration::from_secs(1);
    /// How often an output that took something while its clock stands is offered more.
    const STANDING_POLL: Duration = Duration::from_millis(20);

    /// How a write ended.
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum Wrote {
        All,
        /// Its sound is no longer wanted; the rest was not written.
        Unwanted,
        /// The output has to be opened again.
        Failed,
    }

    /// Where the sound goes: stereo at the rate of `MediaAudio::rate`. Only the writer's thread uses it; dropping it closes it.
    pub trait Output {
        /// Writes and waits for room. Returns the frames taken; `wanted` is asked between any two parts.
        fn write(&mut self, samples: &[i16], wanted: &dyn Fn() -> bool) -> (usize, Wrote);
        /// What is written and not yet heard; None when the driver doesn't say.
        fn delay_us(&mut self) -> Option<u64>;
        /// Throws that away. False: not confirmed.
        fn discard(&mut self) -> bool;
        fn gain(&self) -> f32 {
            1.0
        }
    }

    #[cfg(target_os = "linux")]
    impl Output for super::Sink {
        fn write(&mut self, samples: &[i16], wanted: &dyn Fn() -> bool) -> (usize, Wrote) {
            self.write_while(samples, wanted)
        }

        fn delay_us(&mut self) -> Option<u64> {
            self.known_latency_us()
        }

        fn discard(&mut self) -> bool {
            super::Sink::discard(self)
        }

        #[cfg(feature = "brick")]
        fn gain(&self) -> f32 {
            super::effective_gain_for(self.opened_target().as_ref())
        }

        #[cfg(not(feature = "brick"))]
        fn gain(&self) -> f32 {
            super::effective_gain()
        }
    }

    struct State {
        queue: VecDeque<i16>,
        /// The film's time where this `gen`'s sound starts, and the frames taken out of the queue since.
        start_us: i64,
        taken: i64,
        /// Taken by the driver last, in case it closes before it was heard.
        last: VecDeque<i16>,
        clock: AudioClock,
        play: bool,
        /// Silent whatever the film wants ([`Hush`]).
        hushed: bool,
        /// The writer closes an output that is silent already ([`Hush::closed`]).
        closing: bool,
        /// No more sound comes in this `gen`.
        ended: bool,
        running: bool,
        /// Nothing older than this `gen` can be heard any more.
        silent: u64,
        open: bool,
        reopen: bool,
        fails: u32,
        stop: bool,
        /// The film runs by another clock until its first sound: where it was, and when.
        lead: Option<(i64, i64)>,
        /// No more can come before some of what waits is heard.
        go: bool,
        /// The writer is in the driver since then.
        inside: Option<i64>,
        /// The writer has something to write, and the driver took nothing since then.
        owed: Option<i64>,
        /// The driver took sound since then and hasn't said once what is heard.
        deaf: Option<i64>,
        /// The output's clock stands: the film goes by the system's meanwhile.
        stood: Option<Stood>,
    }

    #[derive(Clone, Copy)]
    struct Stood {
        /// Where the film was, and at which moment of the system's clock.
        pts_us: i64,
        at_us: i64,
        /// Since then the clock should run again, and the write isn't back.
        louder: Option<i64>,
    }

    impl State {
        fn plays(&self) -> bool {
            self.play && !self.hushed
        }

        /// Sound has to be written now: `restart` frames are enough to begin with, or all there are when no more can come.
        fn due(&self, restart: usize) -> bool {
            let ready = self.queue.len() / 2;
            let enough = self.running || ready >= restart || self.ended || self.go;
            self.plays() && self.fails < TRIES && (self.lead.is_some() || ready > 0 && enough)
        }

        /// Where the film is at `at_us` while the output's clock stands. Not past the sound there is: a film that doesn't keep
        /// up waits, as it does with sound.
        fn stood_pts(&self, stood: Stood, at_us: i64, rate: u32) -> i64 {
            let runs_us = if self.plays() { (at_us - stood.at_us).max(0) } else { 0 };
            let end_us = self.start_us + frames_to_us(self.taken + (self.queue.len() / 2) as i64, rate);
            (stood.pts_us + runs_us).min(end_us).max(stood.pts_us)
        }

        /// Silenced, and the writer is out of the driver and writes nothing more: how much of what it wrote is still to be heard. None:
        /// not yet, or nobody knows. `gen` is the one there is now.
        fn fades_us(&self, gen: u64, at_us: i64) -> Option<i64> {
            if self.hushed && self.closing {
                Some(0)
            } else if !self.hushed || self.running || self.inside.is_some() {
                None
            } else if !self.open {
                Some(0)
            } else if self.silent != gen {
                // The driver still has sound from before a jump.
                None
            } else if self.clock.is_empty() {
                Some(0)
            } else {
                self.clock.ahead_us(at_us)
            }
        }
    }

    struct Shared {
        rate: u32,
        /// Frames that must be ready before sound starts (again).
        restart: usize,
        gen: AtomicU64,
        state: Mutex<State>,
        wake: Condvar,
        /// Whether the output is silent in a way that may stop its clock (`codec_may_stand`).
        may_stand: Box<dyn Fn() -> bool + Send + Sync>,
    }

    impl Shared {
        fn lock(&self) -> MutexGuard<'_, State> {
            self.state.lock().unwrap_or_else(|e| e.into_inner())
        }

        /// After any change of what there is to write.
        fn changed(&self, s: &mut State) {
            s.owed = if s.due(self.restart) { s.owed.or_else(|| Some(now_us())) } else { None };
            self.wake.notify_all();
        }

        /// Whether the output's clock stands, as a silent codec's does: a write to it doesn't come back, which is no
        /// hang. From then until the write is back the film goes on by the system's clock.
        fn stands(&self, s: &mut State) -> bool {
            let now = now_us();
            if s.stood.is_none() {
                let waits = s.inside.is_some_and(|since| now - since >= super::STANDING_CLOCK.as_micros() as i64);
                if !waits || !(self.may_stand)() {
                    return false;
                }
                s.stood = Some(Stood { pts_us: s.clock.heard(now).pts_us, at_us: now, louder: None });
            }
            // A write that stays away once the clock should run is a hang after all.
            let waits = !(self.may_stand)() && s.inside.is_some() && s.plays();
            if let Some(stood) = &mut s.stood {
                stood.louder = if waits { stood.louder.or(Some(now)) } else { None };
            }
            self.advance(s);
            true
        }

        /// Brings the film up to now while the output's clock stands, and throws away the sound it passes, as a game's is.
        /// Only this moves it, and only by the system's clock: however often and for whatever moment the place is asked, a
        /// second stays a second. None: the clock doesn't stand, or the film still runs by itself up to its first sound.
        fn advance(&self, s: &mut State) -> Option<i64> {
            let mut stood = s.stood?;
            // Read under the lock, so that it never goes back.
            let now = now_us();
            if let Some((film_us, led_us)) = s.lead {
                let film_us = film_us + if s.plays() { (now - led_us).max(0) } else { 0 };
                if !s.plays() || s.queue.is_empty() || film_us < s.start_us {
                    s.stood = Some(Stood { pts_us: film_us, at_us: now, ..stood });
                    return None;
                }
                // Its sound is here: from now on the film goes by it.
                s.lead = None;
                (stood.pts_us, stood.at_us) = (s.start_us, now - (film_us - s.start_us));
            }
            let pts_us = s.stood_pts(stood, now, self.rate);
            let next_us = s.start_us + frames_to_us(s.taken, self.rate);
            let waiting = s.queue.len() / 2;
            let end_us = s.start_us + frames_to_us(s.taken + waiting as i64, self.rate);
            let passed = if pts_us >= end_us { waiting } else { (us_to_frames((pts_us - next_us).max(0), self.rate) as usize).min(waiting) };
            s.queue.drain(..passed * 2);
            s.taken += passed as i64;
            (stood.pts_us, stood.at_us) = (pts_us, now);
            s.stood = Some(stood);
            Some(pts_us)
        }
    }

    /// What the writer is up to.
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub struct View {
        pub heard: Heard,
        /// Frames waiting for the writer, and how many more it takes.
        pub queued: usize,
        pub room: usize,
        /// Sound is being written.
        pub running: bool,
        /// Nothing of an earlier `gen` can be heard any more: it was thrown away, or its output closed.
        pub silent: bool,
        /// The film's sound is heard, not silence before it.
        pub sounds: bool,
        /// It should play, and there is nothing to write, or too little to begin with.
        pub starved: bool,
        /// For so long the sound doesn't get on: the writer waits in the driver (which opens, writes, throws away or closes), has sound
        /// to write and the driver takes none, or the driver doesn't say what is heard.
        pub stuck_us: i64,
        /// The output didn't open or failed again and again; `play` tries anew.
        pub lost: bool,
    }

    pub struct MediaAudio {
        shared: Arc<Shared>,
        ended: mpsc::Receiver<()>,
    }

    /// Silences the output from another thread, whatever the film's own thread waits for.
    #[derive(Clone)]
    pub struct Hush(Arc<Shared>);

    impl Hush {
        /// On: a short fade, then nothing is written. Off: the sound goes on where it was, if the film plays.
        pub fn set(&self, on: bool) {
            let mut s = self.0.lock();
            self.0.advance(&mut s);
            s.hushed = on;
            self.0.changed(&mut s);
        }

        /// Waits until the writer is out of the driver, and says how long what it wrote is still heard: Bluetooth headphones are behind by
        /// hundreds of milliseconds. None: not `within` this time, or it was taken back. The output may hang in its driver.
        pub fn rest(&self, within: Duration) -> Option<Duration> {
            self.wait(within, |_| true)
        }

        /// Waits until the silence is certain. False: not `within` this time, or it was taken back. The output may hang in its driver,
        /// and then something may still be heard.
        pub fn proven(&self, within: Duration) -> bool {
            self.wait(within, |left| left.is_zero()).is_some()
        }

        /// Waits until the silenced output is closed, or somebody wants to hear it again. False: not `within` this time.
        pub fn closed(&self, within: Duration) -> bool {
            let done = |s: &mut State| s.hushed && s.open;
            let (_s, waited) = self.0.wake.wait_timeout_while(self.0.lock(), within, done).unwrap_or_else(|e| e.into_inner());
            !waited.timed_out()
        }

        fn wait(&self, within: Duration, is: impl Fn(Duration) -> bool) -> Option<Duration> {
            let until = now_us() + within.as_micros() as i64;
            loop {
                let now = now_us();
                let mut s = self.0.lock();
                if !s.hushed {
                    return None;
                }
                // Nothing is heard from an output whose clock stands.
                let left = if self.0.stands(&mut s) { Some(0) } else { s.fades_us(self.0.gen.load(Ordering::Acquire), now) };
                let left = left.map(|us| Duration::from_micros(us.max(0) as u64));
                if let Some(left) = left.filter(|left| is(*left)) {
                    return Some(left);
                }
                drop(s);
                if now >= until {
                    return None;
                }
                std::thread::sleep(Duration::from_millis(2));
            }
        }
    }

    impl MediaAudio {
        pub fn hush(&self) -> Hush {
            Hush(self.shared.clone())
        }

        /// The device's output, opened with the first sound.
        #[cfg(target_os = "linux")]
        pub fn open() -> MediaAudio {
            // The long buffer: a film needs no short way to the ear, only an even one.
            let open = || super::open_sink(super::Ring::Cycle).map(|sink| Box::new(sink) as Box<dyn Output>);
            MediaAudio::with_output(super::out_rate(), super::codec_may_stand, open)
        }

        /// `may_stand`: the output is silent and its clock may stand (`codec_may_stand`).
        pub fn with_output(rate: u32, may_stand: impl Fn() -> bool + Send + Sync + 'static, open: impl FnMut() -> Option<Box<dyn Output>> + Send + 'static) -> MediaAudio {
            let state = State {
                queue: VecDeque::new(), start_us: 0, taken: 0, last: VecDeque::new(), clock: AudioClock::new(rate), play: false, hushed: false, closing: false, ended: false,
                running: false, silent: 0, open: false, reopen: false, fails: 0, stop: false, lead: None, go: false,
                inside: None, owed: None, deaf: None, stood: None,
            };
            let restart = us_to_frames(RESTART_US, rate) as usize;
            let may_stand = Box::new(may_stand);
            let shared = Arc::new(Shared { rate, restart, gen: AtomicU64::new(0), state: Mutex::new(state), wake: Condvar::new(), may_stand });
            let (done, ended) = mpsc::channel();
            let theirs = shared.clone();
            std::thread::spawn(move || {
                Writer { shared: theirs, out: None, gen: 0, gain: 1.0, fade_in: true, writes: 0 }.run(open);
                let _ = done.send(());
            });
            MediaAudio { shared, ended }
        }

        pub fn rate(&self) -> u32 {
            self.shared.rate
        }

        /// Other sound from now on, starting at `start_us` in the film: what waits goes at once, what the driver has when the writer gets
        /// to it (`View::silent`). It plays only after the next `play`.
        pub fn flush(&self, gen: u64, start_us: i64) {
            let mut s = self.shared.lock();
            self.shared.gen.store(gen, Ordering::Release);
            s.queue.clear();
            s.last.clear();
            (s.start_us, s.taken, s.play, s.ended, s.running) = (start_us, 0, false, false, false);
            (s.lead, s.go, s.deaf, s.stood) = (None, false, None, None);
            s.clock.restart(start_us);
            if !s.open {
                s.silent = gen;
            }
            self.shared.changed(&mut s);
        }

        /// This `gen`'s first sound is still to come, and until it is heard the film runs by itself: it is at `film_us` at `at_us`. The
        /// output gets silence meanwhile, so that the first sound is heard at its own time (`starts_at`). Once that is written, this does
        /// nothing.
        pub fn lead(&self, film_us: i64, at_us: i64) {
            let mut s = self.shared.lock();
            if s.taken == 0 && !(s.ended && s.queue.is_empty()) {
                s.lead = Some((film_us, at_us));
                self.shared.changed(&mut s);
            }
        }

        /// The first sound of `gen` belongs to `pts_us`. Only before any of it was pushed.
        pub fn starts_at(&self, gen: u64, pts_us: i64) {
            let mut s = self.shared.lock();
            if self.shared.gen.load(Ordering::Acquire) == gen && s.taken == 0 && s.queue.is_empty() {
                s.start_us = pts_us;
            }
        }

        /// No more sound can come before some of what waits is heard: it starts with what there is.
        pub fn go(&self) {
            let mut s = self.shared.lock();
            if !s.go {
                s.go = true;
                self.shared.changed(&mut s);
            }
        }

        /// The next stereo samples of `gen`, right after the last ones. Returns the frames taken: the rest has to come again. Nothing is
        /// ever thrown away here, and nothing of another `gen` taken.
        pub fn push(&self, gen: u64, samples: &[i16]) -> usize {
            let mut s = self.shared.lock();
            if self.shared.gen.load(Ordering::Acquire) != gen {
                return 0;
            }
            self.shared.advance(&mut s);
            let frames = (samples.len() / 2).min(self.room(&s));
            s.queue.extend(&samples[..frames * 2]);
            self.shared.changed(&mut s);
            frames
        }

        fn room(&self, s: &State) -> usize {
            (us_to_frames(STOCK_US, self.shared.rate) as usize).saturating_sub(s.queue.len() / 2)
        }

        /// This `gen` has no more sound: the rest plays, however short.
        pub fn end(&self) {
            let mut s = self.shared.lock();
            s.ended = true;
            if s.taken == 0 && s.queue.is_empty() {
                s.lead = None;
            }
            self.shared.changed(&mut s);
        }

        /// Sound on, or off with a short fade. What waits stays where it is.
        pub fn play(&self, on: bool) {
            let mut s = self.shared.lock();
            if on && !s.play {
                (s.fails, s.deaf) = (0, None);
            }
            self.shared.advance(&mut s);
            s.play = on;
            self.shared.changed(&mut s);
        }

        /// Another output is the right one now (headphones, a TV): the old one is closed, then the sound goes on there from what was
        /// heard last.
        pub fn reopen(&self) {
            let mut s = self.shared.lock();
            (s.reopen, s.fails, s.owed, s.deaf) = (true, 0, None, None);
            self.shared.changed(&mut s);
        }

        pub fn view(&self, at_us: i64) -> View {
            let mut s = self.shared.lock();
            self.shared.stands(&mut s);
            // An output that fails is tried again after a while; that is no hang, and it ends as `lost`.
            let owed = s.owed.filter(|_| s.fails == 0);
            let stuck = [s.inside, owed, s.deaf.filter(|_| s.plays())].into_iter().flatten().min();
            let view = View {
                heard: s.clock.heard(at_us),
                queued: s.queue.len() / 2,
                room: self.room(&s),
                running: s.running,
                silent: s.silent == self.shared.gen.load(Ordering::Acquire),
                sounds: s.clock.sounds(at_us),
                starved: s.plays() && !s.running && s.fails == 0 && !s.due(self.shared.restart),
                stuck_us: stuck.map_or(0, |since| at_us - since),
                lost: s.fails >= TRIES,
            };
            let Some(stood) = s.stood else { return view };
            let stuck_us = stood.louder.map_or(0, |since| at_us - since);
            let view = View { running: s.plays(), silent: true, starved: false, stuck_us, ..view };
            // The film still runs by itself up to its first sound.
            if s.lead.is_some() {
                return view;
            }
            let pts_us = s.stood_pts(stood, at_us, self.shared.rate);
            View { heard: Heard { pts_us, all: s.ended && s.queue.is_empty(), sure: true }, sounds: true, ..view }
        }

        /// Ends the writer. True: the output is closed, or only waits for a clock that stands, which is no hang and ends
        /// with the process. False: it hangs in the driver, and only the end of this process closes it.
        pub fn close(self) -> bool {
            self.stop();
            // Its own statement: the writer needs the lock to end.
            let stands = self.shared.stands(&mut self.shared.lock());
            stands || self.ended.recv_timeout(super::STOP_WAIT).is_ok()
        }

        fn stop(&self) {
            self.shared.lock().stop = true;
            self.shared.wake.notify_all();
        }
    }

    impl Drop for MediaAudio {
        fn drop(&mut self) {
            self.stop();
        }
    }

    struct Writer {
        shared: Arc<Shared>,
        out: Option<Box<dyn Output>>,
        gen: u64,
        gain: f32,
        fade_in: bool,
        writes: u32,
    }

    impl Writer {
        /// A call that can hang in the driver, without the lock and with the time it began.
        fn inside<T>(&mut self, mut s: MutexGuard<'_, State>, call: impl FnOnce(&mut Writer) -> T) -> T {
            s.inside = Some(now_us());
            drop(s);
            let got = call(self);
            self.shared.lock().inside = None;
            got
        }

        /// Closes the output. What it had and nobody heard goes back into the queue, unless its `gen` is over.
        fn close(&mut self, mut s: MutexGuard<'_, State>) {
            if self.shared.gen.load(Ordering::Acquire) == self.gen && s.open {
                let at = now_us();
                let heard = s.clock.heard(at).pts_us;
                let back = (s.clock.unheard(at) * 2).min(s.last.len());
                let from = s.last.len() - back;
                let s = &mut *s;
                for sample in s.last.drain(from..).rev() {
                    s.queue.push_front(sample);
                }
                s.last.clear();
                s.taken -= (back / 2) as i64;
                s.clock.restart(heard);
            }
            s.running = false;
            self.fade_in = true;
            self.inside(s, |w| w.out = None);
            self.shared.lock().open = false;
            // Sleep may be waiting for this.
            self.shared.wake.notify_all();
        }

        fn run(mut self, mut open: impl FnMut() -> Option<Box<dyn Output>>) {
            let shared = self.shared.clone();
            let rate = shared.rate;
            let restart = shared.restart;
            let fade = us_to_frames(FADE_US, rate) as usize;
            let mut chunk = Vec::with_capacity(fade.max(CHUNK_FRAMES) * 2);
            loop {
                let mut s = shared.lock();
                if s.stop {
                    return;
                }
                let gen = shared.gen.load(Ordering::Acquire);
                if gen != self.gen {
                    if self.out.is_none() {
                        drop(s);
                    } else if !self.inside(s, |w| w.out.as_mut().is_none_or(|out| out.discard())) {
                        self.close(shared.lock());
                    }
                    (self.gen, self.fade_in) = (gen, true);
                    shared.lock().silent = gen;
                    continue;
                }
                if s.reopen {
                    s.reopen = false;
                    self.close(s);
                    continue;
                }
                let ready = s.queue.len() / 2;
                let fades_out = !s.plays() && s.running && ready > 0 && s.lead.is_none();
                if !s.due(restart) && !fades_out {
                    if s.running {
                        // What the driver still plays may last until more comes: then that follows without a gap.
                        let left = if s.plays() && !s.ended { s.clock.ahead_us(now_us()).unwrap_or(0) } else { 0 };
                        if left > 0 {
                            drop(shared.wake.wait_timeout(s, Duration::from_micros(left as u64)).unwrap_or_else(|e| e.into_inner()));
                            continue;
                        }
                        (s.running, s.go) = (false, false);
                        s.clock.idle();
                        self.fade_in = true;
                    }
                    if s.hushed && self.out.is_some() {
                        // The device may go to sleep now, and a driver that slept with an open stream may never take sound into it
                        // again. What is still on its way is heard first; when the driver doesn't say how much that is, closed it is
                        // silent for certain.
                        let left = if s.clock.is_empty() { Some(0) } else { s.clock.ahead_us(now_us()) };
                        if let Some(left) = left.filter(|left| *left > 0) {
                            drop(shared.wake.wait_timeout(s, Duration::from_micros(left as u64)).unwrap_or_else(|e| e.into_inner()));
                            continue;
                        }
                        s.closing = left.is_some();
                        self.close(s);
                        shared.lock().closing = false;
                        shared.wake.notify_all();
                        continue;
                    }
                    drop(shared.wake.wait(s).unwrap_or_else(|e| e.into_inner()));
                    continue;
                }
                if self.out.is_none() {
                    // At once after the first failure (a USB DAC was unplugged), then with some time between.
                    if s.fails >= 2 {
                        drop(s);
                        if !self.still_wanted_later() {
                            continue;
                        }
                        s = shared.lock();
                    }
                    // From here on there may be a stream: nothing proves that it is silent before this has come back.
                    s.open = true;
                    let (out, gain) = self.inside(s, |_| {
                        let out = open();
                        let gain = out.as_ref().map_or(1.0, |out| out.gain());
                        (out, gain)
                    });
                    (self.out, self.gain) = (out, gain);
                    if self.out.is_none() {
                        let mut s = shared.lock();
                        s.open = false;
                        s.fails += 1;
                    }
                    continue;
                }
                let silence = match s.lead {
                    Some((film_us, at_us)) => {
                        // Silence until the next frame is heard when the first sound belongs.
                        let now = now_us();
                        let wait = s.clock.ahead_us(now).filter(|_| ready > 0).map(|ahead| s.start_us - (film_us + now - at_us + ahead));
                        wait.map_or(CHUNK_FRAMES, |us| us_to_frames(us.max(0), rate).min(CHUNK_FRAMES as i64) as usize)
                    }
                    // A driver may start only with a full buffer: less sound than that gets silence before it.
                    None if !s.running => restart.saturating_sub(ready),
                    None => 0,
                };
                let leads = s.lead.is_some() && silence > 0;
                let frames = if silence > 0 { silence } else { ready.min(if fades_out || self.fade_in { fade } else { CHUNK_FRAMES }) };
                chunk.clear();
                if silence > 0 {
                    chunk.resize(frames * 2, 0);
                } else {
                    s.lead = None;
                    chunk.extend(s.queue.iter().take(frames * 2));
                }
                s.running = true;
                let asks = leads || s.clock.wants_delay() || self.writes % ASK_EVERY == 0;
                if fades_out {
                    apply_gain(&mut chunk, 1.0, 0.0);
                } else if self.fade_in {
                    apply_gain(&mut chunk, 0.0, 1.0);
                }
                let ((took, how), delay, at) = self.inside(s, |w| {
                    let Some(out) = w.out.as_mut() else { return ((0, Wrote::Failed), None, now_us()) };
                    let target = out.gain();
                    apply_block_gain(&mut chunk, &mut w.gain, target);
                    let wrote = out.write(&chunk, &|| shared.gen.load(Ordering::Acquire) == gen);
                    // One moment for what was written and what of it is still to be heard.
                    let delay = if asks && wrote.1 == Wrote::All { out.delay_us() } else { None };
                    (wrote, delay, now_us())
                });
                self.writes = self.writes.wrapping_add(1);
                let mut s = shared.lock();
                if shared.gen.load(Ordering::Acquire) != gen {
                    continue;
                }
                if s.stood.is_some() {
                    self.after_standing(s, how);
                    continue;
                }
                let took = took.min(frames);
                if silence > 0 {
                    s.clock.silence(took, at);
                } else {
                    let pts_us = s.start_us + frames_to_us(s.taken, rate);
                    let s = &mut *s;
                    s.last.extend(s.queue.drain(..took * 2));
                    let over = s.last.len().saturating_sub(2 * us_to_frames(STOCK_US, rate) as usize);
                    s.last.drain(..over);
                    s.taken += took as i64;
                    s.clock.accepted(pts_us, took, at);
                    if took > 0 {
                        self.fade_in = false;
                    }
                }
                s.clock.delay(delay, at);
                s.deaf = if s.clock.wants_delay() { s.deaf.or((took > 0).then_some(at)) } else { None };
                if fades_out {
                    s.running = false;
                    s.clock.idle();
                    self.fade_in = true;
                }
                if how == Wrote::Failed {
                    s.fails += 1;
                    self.close(s);
                    continue;
                }
                if took > 0 {
                    (s.fails, s.owed) = (0, None);
                }
                shared.changed(&mut s);
            }
        }

        /// A write is back that waited for a clock that stood. Nothing of it counts: the film has gone on meanwhile.
        fn after_standing(&mut self, mut s: MutexGuard<'_, State>, how: Wrote) {
            // What would go back into the queue at a close is from before.
            s.last.clear();
            if (self.shared.may_stand)() {
                if how == Wrote::Failed {
                    // The driver gave the write up, which is no fault of the output: another one is opened.
                    self.close(s);
                } else {
                    // Part of it went into the buffer.
                    drop(self.shared.wake.wait_timeout(s, STANDING_POLL).unwrap_or_else(|e| e.into_inner()));
                }
                return;
            }
            // The clock runs again. What the driver holds is from before: it is thrown away, and the sound goes on
            // where the film is.
            let shared = self.shared.clone();
            if how == Wrote::Failed {
                self.close(s);
            } else if !self.inside(s, |w| w.out.as_mut().is_none_or(|out| out.discard())) {
                self.close(shared.lock());
            }
            let mut s = shared.lock();
            // A jump meanwhile has its own start.
            if s.stood.is_some() {
                let pts_us = shared.advance(&mut s).unwrap_or(s.start_us);
                s.stood = None;
                s.clock.restart(pts_us);
                (s.running, s.deaf, s.owed, s.fails) = (false, None, None, 0);
                self.fade_in = true;
                shared.changed(&mut s);
            }
        }

        /// Waits for the next try to open the output. False when there is something else to do meanwhile.
        fn still_wanted_later(&self) -> bool {
            let wanted = |s: &mut State| !s.stop && s.play && !s.reopen && self.shared.gen.load(Ordering::Acquire) == self.gen;
            let (_s, waited) = self.shared.wake.wait_timeout_while(self.shared.lock(), TRY_EVERY, wanted).unwrap_or_else(|e| e.into_inner());
            waited.timed_out()
        }
    }

    #[cfg(test)]
    pub(crate) mod tests {
        use super::*;
        use std::time::Instant;

        /// A sound card for tests: what was written, and what the driver is told to do.
        #[derive(Default)]
        pub(crate) struct Card {
            pub heard: Vec<i16>,
            pub opened: usize,
            pub closed: usize,
            pub discards: usize,
            /// The driver takes at most this many frames at once.
            pub most: Option<usize>,
            /// The next write, open or discard fails.
            pub fail_writes: usize,
            pub fail_opens: usize,
            pub cannot_discard: bool,
            /// A write waits as long as this is set.
            pub hangs: bool,
            /// A write is waiting.
            pub hanging: bool,
            /// The codec is silent (`codec-silent`), so its clock stands: a write waits until it isn't.
            pub stands: bool,
            /// So long the driver waits for a clock that stands before it gives the write up, as the kernel does. None: for good.
            pub gives_up: Option<Duration>,
            /// Written and not yet played, as the driver says it.
            pub delay_us: Option<u64>,
            /// Real time a full write takes, or none.
            pub paced: bool,
            /// Opening waits as long as this is set, and is waiting.
            pub hangs_open: bool,
            pub opening: bool,
            /// Every write comes back at once and has taken nothing.
            pub takes_nothing: bool,
            /// The device slept: a write into one of the first so many outputs, open since before that, never comes back.
            pub slept_through: usize,
            /// A buffer of this many frames, as a real driver has: it starts when that is full, plays in real time, stops when it is empty,
            /// and says itself what is still to be heard. 0: none of this.
            pub ring: usize,
            /// What it plays is heard so much later (Bluetooth).
            pub later_us: i64,
            /// Plays since then, from this frame on; frames played before.
            plays: Option<(i64, usize)>,
            played: usize,
            /// From this frame on it was heard from this moment on.
            starts: Vec<(usize, i64)>,
        }

        impl Card {
            fn run(&mut self, now: i64) {
                if let Some((since, from)) = self.plays {
                    self.played = from + us_to_frames(now - since, 48_000) as usize;
                    if self.played >= self.heard.len() / 2 {
                        (self.plays, self.played) = (None, self.heard.len() / 2);
                    }
                }
            }

            fn take(&mut self, samples: &[i16]) -> usize {
                let now = now_us();
                self.run(now);
                let n = (samples.len() / 2).min(self.ring - (self.heard.len() / 2 - self.played));
                self.heard.extend(&samples[..n * 2]);
                if self.plays.is_none() && self.heard.len() / 2 - self.played == self.ring {
                    self.plays = Some((now, self.played));
                    self.starts.push((self.played, now + self.later_us));
                }
                n
            }

            /// The left sample of every frame played, with the moment it was heard.
            pub fn at_the_ear(&mut self) -> Vec<(i64, i16)> {
                self.run(now_us());
                let when = |frame: usize| self.starts.iter().rfind(|s| s.0 <= frame).map(|s| s.1 + frames_to_us((frame - s.0) as i64, 48_000));
                (0..self.played).filter_map(|i| Some((when(i)?, self.heard[i * 2]))).collect()
            }
        }

        #[derive(Clone, Default)]
        pub(crate) struct Desk(pub Arc<(Mutex<Card>, Condvar)>);

        impl Desk {
            pub fn card(&self) -> MutexGuard<'_, Card> {
                self.0 .0.lock().unwrap()
            }

            pub fn change(&self, change: impl FnOnce(&mut Card)) {
                change(&mut self.card());
                self.0 .1.notify_all();
            }

            pub fn audio(&self) -> MediaAudio {
                let (desk, mark) = (self.clone(), self.clone());
                MediaAudio::with_output(48_000, move || mark.card().stands, move || {
                    let mut card = desk.card();
                    if card.hangs_open {
                        card.opening = true;
                        card = desk.0 .1.wait_while(card, |c| c.hangs_open).unwrap();
                        card.opening = false;
                    }
                    if card.fail_opens > 0 {
                        card.fail_opens -= 1;
                        return None;
                    }
                    card.opened += 1;
                    Some(Box::new(Opened(desk.clone(), card.opened)) as Box<dyn Output>)
                })
            }
        }

        /// Which one it is, counted from 1.
        struct Opened(Desk, usize);

        impl Output for Opened {
            fn write(&mut self, samples: &[i16], wanted: &dyn Fn() -> bool) -> (usize, Wrote) {
                let mut took = 0;
                while took < samples.len() / 2 {
                    if !wanted() {
                        return (took, Wrote::Unwanted);
                    }
                    let mut card = self.0.card();
                    let hangs = |c: &Card| c.hangs || self.1 <= c.slept_through;
                    if hangs(&card) || card.stands {
                        card.hanging = true;
                        match card.gives_up.filter(|_| card.stands) {
                            Some(after) => card = self.0 .0 .1.wait_timeout_while(card, after, |c| c.stands).unwrap().0,
                            None => card = self.0 .0 .1.wait_while(card, |c| hangs(c) || c.stands).unwrap(),
                        }
                        card.hanging = false;
                        if card.stands {
                            return (took, Wrote::Failed);
                        }
                    }
                    if card.fail_writes > 0 {
                        card.fail_writes -= 1;
                        return (took, Wrote::Failed);
                    }
                    if card.takes_nothing {
                        drop(card);
                        std::thread::sleep(Duration::from_millis(1));
                        return (took, Wrote::All);
                    }
                    if card.ring > 0 {
                        let n = card.take(&samples[took * 2..]);
                        drop(card);
                        if n == 0 {
                            std::thread::sleep(Duration::from_micros(500));
                        }
                        took += n;
                        continue;
                    }
                    let n = (samples.len() / 2 - took).min(card.most.unwrap_or(usize::MAX));
                    card.heard.extend(&samples[took * 2..][..n * 2]);
                    let paced = card.paced;
                    drop(card);
                    if paced {
                        std::thread::sleep(Duration::from_micros(frames_to_us(n as i64, 48_000) as u64));
                    }
                    took += n;
                }
                (took, Wrote::All)
            }

            fn delay_us(&mut self) -> Option<u64> {
                let mut card = self.0.card();
                if card.ring == 0 {
                    return card.delay_us;
                }
                card.run(now_us());
                Some((frames_to_us((card.heard.len() / 2 - card.played) as i64, 48_000) + card.later_us) as u64)
            }

            fn discard(&mut self) -> bool {
                let mut card = self.0.card();
                card.discards += 1;
                if card.ring > 0 {
                    card.run(now_us());
                    let played = card.played;
                    card.heard.truncate(played * 2);
                    card.plays = None;
                }
                !card.cannot_discard
            }
        }

        impl Drop for Opened {
            fn drop(&mut self) {
                self.0.card().closed += 1;
            }
        }

        pub(crate) fn wait_for(what: &str, mut is: impl FnMut() -> bool) {
            let until = Instant::now() + Duration::from_secs(10);
            while !is() {
                assert!(Instant::now() < until, "never: {what}");
                std::thread::sleep(Duration::from_millis(1));
            }
        }

        /// `frames` of sound that all carry their number (from `first` on), in both channels.
        fn numbered(first: usize, frames: usize) -> Vec<i16> {
            (first..first + frames).flat_map(|i| [i as i16; 2]).collect()
        }

        /// The numbers heard, without those in a fade.
        fn numbers(card: &Card, fade: usize) -> Vec<i16> {
            card.heard.chunks(2).skip(fade).map(|f| f[0]).collect()
        }

        #[test]
        fn a_films_sound_arrives_one_to_one_however_the_driver_takes_it() {
            let desk = Desk::default();
            // In real time: a card that swallowed it at once would run dry, and the sound would fade in again.
            desk.change(|c| (c.most, c.delay_us, c.paced) = (Some(77), Some(0), true));
            let audio = desk.audio();
            audio.flush(1, 0);
            audio.play(true);
            let all = numbered(0, 20_000);
            let mut at = 0;
            wait_for("all of it taken", || {
                at += audio.push(1, &all[at * 2..]);
                at == 20_000
            });
            audio.end();
            wait_for("all of it heard", || desk.card().heard.len() == all.len());
            assert_eq!(numbers(&desk.card(), 480), (480..20_000).map(|i| i as i16).collect::<Vec<_>>());
            wait_for("the writer back from the driver", || audio.view(now_us()).queued == 0);
            let view = audio.view(now_us());
            assert_eq!((view.heard.pts_us, view.heard.all, view.queued), (416_666, true, 0));
            assert!(audio.close());
            assert_eq!(desk.card().closed, 1);
        }

        #[test]
        fn a_full_stock_takes_no_more_and_loses_nothing() {
            let audio = Desk::default().audio();
            audio.flush(3, 0);
            assert_eq!(audio.push(3, &numbered(0, 9_000)), 9_000);
            assert_eq!(audio.push(3, &numbered(9_000, 9_000)), 600, "200 ms");
            assert_eq!(audio.push(3, &numbered(9_600, 100)), 0);
            assert_eq!(audio.push(2, &numbered(0, 100)), 0, "sound of an earlier gen");
            assert_eq!(audio.view(now_us()).queued, 9_600);
        }

        #[test]
        fn a_hushed_output_stays_silent_whatever_the_film_wants_and_goes_on_where_it_was() {
            let desk = Desk::default();
            desk.change(|c| (c.most, c.paced, c.delay_us) = (Some(48), true, Some(0)));
            let audio = desk.audio();
            let hush = audio.hush();
            audio.flush(1, 0);
            audio.push(1, &[1_000; 9_600 * 2]);
            audio.play(true);
            wait_for("sound", || desk.card().heard.len() > 2_000);
            std::thread::spawn(move || {
                hush.set(true);
                hush
            })
            .join()
            .map(|hush| {
                // The fade is what still comes.
                std::thread::sleep(Duration::from_millis(50));
                let (heard, left) = (desk.card().heard.len(), audio.view(now_us()).queued);
                assert!(left > 0, "the film isn't over");
                audio.play(false);
                audio.play(true);
                std::thread::sleep(Duration::from_millis(100));
                assert_eq!((desk.card().heard.len(), audio.view(now_us()).queued), (heard, left), "the film wants to play");
                assert_eq!(audio.view(now_us()).stuck_us, 0, "that is no hang");
                hush.set(false);
                wait_for("the sound again", || desk.card().heard.len() > heard + 2_000);
            })
            .unwrap();
        }

        #[test]
        fn a_silence_is_proven_only_once_the_writer_is_out_of_the_driver_and_its_fade_is_heard() {
            let desk = Desk::default();
            desk.change(|c| (c.most, c.paced, c.delay_us) = (Some(48), true, Some(30_000)));
            let audio = desk.audio();
            let hush = audio.hush();
            hush.set(true);
            assert!(hush.proven(Duration::ZERO), "nothing was ever opened");
            hush.set(false);
            assert!(!hush.proven(Duration::ZERO), "it may sound at any moment");
            audio.flush(1, 0);
            audio.push(1, &[1_000; 9_600 * 2]);
            audio.play(true);
            wait_for("sound", || desk.card().heard.len() > 2_000);
            desk.change(|c| c.hangs = true);
            wait_for("the writer in the driver", || desk.card().hanging);
            hush.set(true);
            assert!(!hush.proven(Duration::from_millis(150)), "the driver may still play what it was given");
            desk.change(|c| c.hangs = false);
            assert!(hush.proven(Duration::from_secs(5)));
            let heard = desk.card().heard.len();
            std::thread::sleep(Duration::from_millis(100));
            assert_eq!(desk.card().heard.len(), heard, "and nothing more is written");
        }

        /// A write that waits for a silent codec can't be taken back: nothing is heard, and the output stays open until the
        /// write is back, here because the driver gives it up.
        #[test]
        fn a_write_that_waits_for_a_silent_codec_keeps_its_output_open_until_it_is_back() {
            let desk = Desk::default();
            desk.change(|c| (c.stands, c.gives_up) = (true, Some(Duration::from_millis(600))));
            let audio = desk.audio();
            let hush = audio.hush();
            audio.flush(1, 0);
            audio.push(1, &[1_000; 9_600 * 2]);
            audio.play(true);
            wait_for("the write", || desk.card().hanging);
            hush.set(true);
            assert!(hush.proven(Duration::from_secs(5)), "nothing is heard from it");
            assert!(!hush.closed(Duration::from_millis(100)), "it is still open");
            let began = Instant::now();
            assert!(hush.closed(Duration::from_secs(5)), "the driver gave the write up");
            assert!(began.elapsed() < Duration::from_secs(2), "and the waiter hears of it: {:?}", began.elapsed());
            assert_eq!(desk.card().closed, 1);
        }

        /// What is on its way to Bluetooth headphones is heard, however long the driver has been given nothing more.
        #[test]
        fn a_rest_the_driver_knows_of_is_waited_for_to_its_end() {
            let desk = Desk::default();
            desk.change(|c| (c.paced, c.delay_us) = (true, Some(400_000)));
            let audio = desk.audio();
            let hush = audio.hush();
            audio.flush(1, 0);
            audio.push(1, &[1_000; 9_600 * 2]);
            audio.play(true);
            wait_for("sound", || desk.card().heard.len() > 2_000);
            let began = Instant::now();
            hush.set(true);
            let rest = hush.rest(Duration::from_millis(250)).expect("the driver is well");
            assert!((Duration::from_millis(300)..=Duration::from_millis(400)).contains(&rest), "{rest:?}");
            assert!(!hush.proven(Duration::from_millis(200)), "it is still heard");
            assert!(hush.proven(Duration::from_secs(5)));
            assert!(began.elapsed() >= Duration::from_millis(330), "{:?}", began.elapsed());
            assert!(hush.closed(Duration::from_secs(5)));
            assert_eq!(desk.card().closed, 1);
        }

        /// A driver that never says how much it still has to play: closed it is silent for certain, and the sound goes on later.
        #[test]
        fn an_output_that_does_not_say_what_is_still_heard_is_silent_only_once_it_is_closed() {
            let desk = Desk::default();
            desk.change(|c| (c.paced, c.delay_us) = (true, None));
            let audio = desk.audio();
            let hush = audio.hush();
            audio.flush(1, 0);
            audio.push(1, &[1_000; 9_600 * 2]);
            audio.play(true);
            wait_for("sound", || desk.card().heard.len() > 2_000);
            hush.set(true);
            assert!(hush.proven(Duration::from_secs(5)));
            assert_eq!(desk.card().closed, 1);
            let heard = desk.card().heard.len();
            std::thread::sleep(Duration::from_millis(50));
            assert_eq!(desk.card().heard.len(), heard);
            hush.set(false);
            wait_for("the sound again", || desk.card().heard.len() > heard + 2_000);
            assert_eq!(desk.card().opened, 2);
        }

        #[test]
        fn t96_after_a_jump_the_rest_of_a_block_is_never_written_and_the_counter_stays() {
            let desk = Desk::default();
            desk.change(|c| (c.most, c.hangs) = (Some(100), true));
            let audio = desk.audio();
            audio.flush(1, 0);
            audio.push(1, &[1_000; 9_600 * 2]);
            audio.play(true);
            wait_for("the writer in the driver", || desk.card().hanging);
            audio.flush(2, 30_000_000);
            assert!(!audio.view(now_us()).silent, "a new number alone proves nothing");
            assert!(audio.view(now_us() + 800_000).stuck_us >= 750_000);
            desk.change(|c| c.hangs = false);
            wait_for("the old sound gone", || audio.view(now_us()).silent);
            let card = desk.card();
            assert_eq!((card.heard.len() / 2, card.discards, card.opened), (100, 1, 1), "one part was in the driver, no other followed");
            drop(card);
            assert_eq!(audio.view(now_us()).heard.pts_us, 30_000_000);
            audio.push(2, &[7; 9_600 * 2]);
            audio.play(true);
            wait_for("the new sound", || desk.card().heard.len() > 5_000);
            assert!(desk.card().heard[200..].iter().all(|s| (0..=7).contains(s)));
        }

        #[test]
        fn t96_an_output_that_hangs_while_it_opens_is_no_proof_of_silence_and_nothing_opens_beside_it() {
            for reopened in [false, true] {
                let desk = Desk::default();
                desk.change(|c| (c.paced, c.delay_us) = (true, Some(0)));
                let audio = desk.audio();
                audio.flush(1, 0);
                audio.push(1, &[1_000; 9_600 * 2]);
                if reopened {
                    audio.play(true);
                    wait_for("sound", || !desk.card().heard.is_empty());
                }
                desk.change(|c| c.hangs_open = true);
                if reopened { audio.reopen() } else { audio.play(true) }
                wait_for("the driver opens", || desk.card().opening);
                assert!(audio.view(now_us() + 800_000).stuck_us >= 750_000);
                audio.flush(2, 30_000_000);
                assert!(!audio.view(now_us()).silent, "nobody knows what the driver does");
                audio.push(2, &[7; 9_600 * 2]);
                audio.play(true);
                assert!(audio.view(now_us() + 800_000).stuck_us >= 750_000);
                let before = desk.card().heard.len();
                assert_eq!(desk.card().opened, usize::from(reopened));
                desk.change(|c| c.hangs_open = false);
                wait_for("the new sound", || desk.card().heard.len() > before + 5_000);
                let card = desk.card();
                assert!(card.heard[before..].iter().all(|s| (0..=7).contains(s)), "none of the old sound");
                assert_eq!((card.opened, card.closed), (1 + usize::from(reopened), usize::from(reopened)));
                drop(card);
                assert!(audio.view(now_us()).silent);
            }
        }

        #[test]
        fn t96_a_driver_that_takes_nothing_or_never_says_what_is_heard_is_stuck_and_one_without_work_is_not() {
            let desk = Desk::default();
            desk.change(|c| (c.paced, c.delay_us) = (true, Some(0)));
            let audio = desk.audio();
            audio.flush(1, 0);
            audio.play(true);
            audio.push(1, &[5; 1_000 * 2]);
            assert_eq!(audio.view(now_us() + 9_000_000).stuck_us, 0, "too little to start with is the decoder's delay");
            desk.change(|c| c.takes_nothing = true);
            audio.push(1, &[5; 8_600 * 2]);
            std::thread::sleep(Duration::from_millis(50));
            let since = audio.view(now_us()).stuck_us;
            assert!(since >= 50_000, "each write comes back and none takes anything: {since}");
            desk.change(|c| c.takes_nothing = false);
            wait_for("all of it", || audio.view(now_us()).queued == 0);
            wait_for("the writer waits", || !audio.view(now_us()).running);
            assert_eq!(audio.view(now_us() + 9_000_000).stuck_us, 0, "nothing to write");

            desk.change(|c| c.delay_us = None);
            audio.flush(2, 0);
            audio.push(2, &[5; 9_600 * 2]);
            audio.play(true);
            wait_for("sound", || audio.view(now_us()).running);
            std::thread::sleep(Duration::from_millis(50));
            let view = audio.view(now_us());
            assert!(view.stuck_us >= 40_000 && view.heard.pts_us == 0 && !view.heard.sure, "{view:?}");
        }

        #[test]
        fn t75_the_first_sound_is_heard_when_the_film_is_there_however_long_the_output_takes() {
            for (later_us, before_us) in [(0, 300_000), (150_000, 300_000), (0, 0)] {
                let desk = Desk::default();
                desk.change(|c| (c.ring, c.later_us) = (3_072, later_us));
                let audio = desk.audio();
                audio.flush(1, 0);
                let began = now_us();
                audio.lead(1_000_000, began);
                audio.play(true);
                std::thread::sleep(Duration::from_millis(100));
                assert!(!audio.view(now_us()).sounds);
                // The film is at 1.1 s now.
                let first_us = 1_100_000 + before_us;
                audio.starts_at(1, first_us);
                audio.push(1, &[1_000; 4_800 * 2]);
                audio.end();
                wait_for("the end", || audio.view(now_us()).heard.all && audio.view(now_us()).sounds);
                std::thread::sleep(Duration::from_millis(5));
                let heard = desk.card().at_the_ear();
                let first = heard.iter().find(|s| s.1 != 0).unwrap().0;
                let off = first - (began + first_us - 1_000_000);
                let latest = if before_us == 0 { 64_000 + 40_000 } else { 5_000 };
                assert!((-5_000..latest).contains(&off), "{later_us} {before_us}: {off} us late");
                assert!(heard.iter().filter(|s| s.1 != 0).count() >= 4_799, "all of it; the fade in starts with nothing");
            }
        }

        #[test]
        fn an_output_that_cannot_throw_its_sound_away_is_closed_first() {
            let desk = Desk::default();
            desk.change(|c| c.cannot_discard = true);
            let audio = desk.audio();
            audio.flush(1, 0);
            audio.push(1, &[5; 9_600 * 2]);
            audio.play(true);
            wait_for("sound", || desk.card().heard.len() == 9_600 * 2);
            assert_eq!(desk.card().closed, 0);
            audio.flush(2, 0);
            wait_for("the old sound gone", || audio.view(now_us()).silent);
            assert_eq!(desk.card().closed, 1);
        }

        #[test]
        fn a_new_output_goes_on_with_what_was_not_heard_yet() {
            let desk = Desk::default();
            // The driver says that it plays nothing: all of it is still to be heard.
            desk.change(|c| (c.delay_us, c.paced) = (Some(60_000_000), true));
            let audio = desk.audio();
            audio.flush(1, 5_000_000);
            audio.push(1, &numbered(0, 9_600));
            audio.play(true);
            wait_for("some sound", || desk.card().heard.len() > 2_000);
            audio.reopen();
            wait_for("the new output", || desk.card().opened == 2);
            desk.change(|c| c.heard.clear());
            audio.end();
            wait_for("all of it once more", || desk.card().heard.len() >= 9_000 * 2);
            wait_for("the end", || audio.view(now_us()).queued == 0);
            assert_eq!(numbers(&desk.card(), 0).last(), Some(&9_599));
            assert_eq!(audio.view(now_us()).heard.pts_us, 5_000_000, "the time didn't move, for nothing was heard");
        }

        #[test]
        fn an_output_that_does_not_open_is_given_up_after_three_tries_and_play_tries_again() {
            let desk = Desk::default();
            desk.change(|c| c.fail_opens = 3);
            let audio = desk.audio();
            audio.flush(1, 0);
            audio.push(1, &[5; 9_600 * 2]);
            audio.play(true);
            wait_for("given up", || audio.view(now_us()).lost);
            assert_eq!((desk.card().opened, audio.view(now_us()).queued), (0, 9_600), "nothing is lost with it");
            audio.play(false);
            audio.play(true);
            wait_for("sound", || !desk.card().heard.is_empty());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    #[test]
    fn buffer_feedback_warns_a_frame_early_and_never_asks_to_skip_while_paused() {
        let audio=Audio::start(paced_sink(),48000.0,false,None,|_|None);
        audio.stop.store(true,Ordering::Relaxed);
        audio.ended.recv_timeout(std::time::Duration::from_secs(3)).unwrap();
        assert_eq!(audio.buffer_status(),(false,0,false),"not started");
        audio.playing.store(true,Ordering::Relaxed);
        audio.queue.lock().unwrap().resize(256*2,0);
        let (active,fill,low)=audio.buffer_status();assert!(active&&fill<100&&low);
        audio.queue.lock().unwrap().resize(audio.target()*2,0);
        assert!(!audio.buffer_status().2,"a healthy target never requests permanent skipping");
        audio.queue.lock().unwrap().resize(48000*2,0);
        assert_eq!(audio.buffer_status(),(true,100,false));
        audio.queue.lock().unwrap().clear();audio.paused.store(true,Ordering::Relaxed);
        assert_eq!(audio.buffer_status(),(false,0,false));
    }

    #[test]
    fn continuous_n64_music_has_normal_queue_latency_after_twenty_seconds() {
        // Drive production push/resample/playing-pop paths with 20 s of a
        // continuous stereo square tone. No quiet interval can hide the backlog.
        let mut audio = Audio::start(paced_sink(), 48000.0, true, None, |_| None);
        audio.stop.store(true, Ordering::Relaxed);
        audio.ended.recv_timeout(std::time::Duration::from_secs(3)).unwrap();
        audio.reserve_startup("n64");
        audio.starting = false;
        audio.playing.store(true, Ordering::Relaxed);
        let normal = restart_frames(audio.steady_target(), 800);
        let boot = restart_frames(audio.target(), 800);
        *audio.queue.lock().unwrap() = vec![12000; boot * 2].into();
        audio.queue_health.ever_played.store(true, Ordering::Relaxed);
        let packet: Vec<_> = (0..800).flat_map(|i| {
            let value = if i % 48 < 24 { 12000 } else { -12000 };
            [value, -value]
        }).collect();
        let mut heard = vec![0; 800 * 2];
        for _ in 0..60 * 20 {
            audio.push(&packet);
            assert_eq!(audio.queue_health.playing_chunk(&mut audio.queue.lock().unwrap(), &mut heard), 0);
        }
        let queued = audio.queue.lock().unwrap().len() / 2;
        eprintln!("continuous N64 music at 20 s: queue={queued} frames ({:.3} ms), normal={normal} frames ({:.3} ms)",
            queued as f64 / 48.0, normal as f64 / 48.0);
        assert_eq!(audio.queue_health.dropped_frames.load(Ordering::Relaxed), 0, "music must not be cut to meet latency");
        assert!(queued <= normal + 800, "continuous music must reach normal latency within 20 s: {queued} > {}", normal + 800);
        assert_eq!(audio.target(), audio.steady_target(), "the startup target must be released too");
    }

    #[test]
    fn a_short_quiet_gap_does_not_release_the_unreturned_startup_reserve() {
        let mut audio=Audio::start(paced_sink(),48000.0,false,None,|_|None);
        audio.stop.store(true,Ordering::Relaxed);
        audio.ended.recv_timeout(std::time::Duration::from_secs(3)).expect("the test writer must stop before inspecting PCM");
        let desired=restart_frames(audio.steady_target(),audio.delivery.load(Ordering::Relaxed));
        audio.startup_target.store(desired+4000,Ordering::Relaxed);
        audio.startup_remaining=0;
        *audio.queue.lock().unwrap()=[vec![1000;1000*2],vec![20;2880*2],vec![-1000;(desired+120)*2]].concat().into();
        audio.release_startup();
        assert!(audio.startup_silent_trimmed>0,"the short quiet interval must return some latency");
        assert!(audio.queue.lock().unwrap().len()/2>desired,"the entire reserve did not fit into this interval");
        assert!(audio.startup_target.load(Ordering::Relaxed)>0,"normal pitch control must stay off while extra latency remains");
        *audio.queue.lock().unwrap()=vec![0;(desired+4000)*2].into();
        audio.release_startup();
        assert_eq!(audio.queue.lock().unwrap().len()/2,desired);
        assert_eq!(audio.startup_target.load(Ordering::Relaxed),0,"the full safe return restores normal latency");
    }

    #[test]
    fn n64_startup_drain_stays_below_two_cents_in_rendered_pcm() {
        let mut converter = crate::resample::Resampler::new(true);
        let nominal = 44100.0 / OUT_RATE as f64;
        converter.prepare(nominal);
        let tone: Vec<_> = (0..44100 * 2).flat_map(|i| {
            let value = ((i as f64 * 1000.0 / 44100.0 * std::f64::consts::TAU).sin() * 20_000.0) as i16;
            [value, value]
        }).collect();
        let mut pcm = Vec::new();
        let mut reference = Vec::new();
        let mut normal = crate::resample::Resampler::new(true);
        normal.prepare(nominal);
        for packet in tone.chunks(735 * 2) {
            converter.process(packet, startup::drain_step(nominal), &mut pcm);
            normal.process(packet, nominal, &mut reference);
        }
        assert!(reference.len() / 2 - pcm.len() / 2 >= 48, "the reserve must actually drain during a continuous note");
        let left: Vec<_> = pcm.iter().step_by(2).copied().collect();
        let crossings: Vec<_> = left.windows(2).enumerate().skip(500).filter_map(|(i, v)| {
            (v[0] <= 0 && v[1] > 0).then(|| i as f64 - v[0] as f64 / (v[1] as f64 - v[0] as f64))
        }).collect();
        let hz = OUT_RATE as f64 * (crossings.len() - 1) as f64 / (crossings.last().unwrap() - crossings[0]);
        let cents = 1200.0 * (hz / 1000.0).log2();
        eprintln!("N64 startup drain: measured rendered 1kHz tone {hz:.8} Hz, {cents:.6} cents");
        assert!((0.0..2.0).contains(&cents), "the rendered drain must stay below two cents: {cents}");
    }

    #[cfg(all(feature = "brick", target_os = "linux"))]
    #[test]
    fn paperplane_output_matches_the_card_mixer() {
        crate::paperplane::check_hosts(|host| {
            let expected = if matches!(host, "paperplane" | "darkos") { 44_100 } else { 48_000 };
            assert_eq!(out_rate(), expected);
        });
    }

    #[test]
    fn on_darkos_the_sound_leaves_at_its_dmix_rate_so_alsa_converts_nothing() {
        assert_eq!((out_rate_on(true), out_rate_on(false)), (44_100, 48_000));
        assert_eq!(out_rate(), OUT_RATE, "not started from dArkOS's Ports");
        // A 32768 Hz GBA core then steps 32768/44100 through its input, and the queue's sizes are in 44.1 kHz frames.
        let gba = 32768.0 / out_rate_on(true) as f64;
        assert!((gba - 0.743).abs() < 0.001, "{gba}");
    }

    /// A muted DAC may stop inside write forever. Only the first full queue may wait;
    /// subsequent video frames must run freely, then fresh sound returns with a fade.
    #[test]
    #[ignore = "timing tier: scripts/test-timing.sh (serial)"]
    fn timing_a_stalled_start_drops_audio_without_stalling_later_video_frames_and_fades_back() {
        use std::sync::{Condvar, atomic::AtomicBool};
        struct Output {
            running: Arc<(Mutex<bool>, Condvar)>,
            entered: Arc<AtomicBool>,
            chunks: Arc<Mutex<Vec<Vec<i16>>>>,
        }
        // Also releases the writer on assertion failure, so the test leaves no hung thread.
        struct Release(Arc<(Mutex<bool>, Condvar)>);
        impl Drop for Release {
            fn drop(&mut self) {
                *self.0.0.lock().unwrap() = true;
                self.0.1.notify_all();
            }
        }
        unsafe extern "C" fn write(stream: *mut c_void, data: *const c_void, bytes: usize, _: *mut c_int) -> c_int {
            let output = unsafe { &mut *stream.cast::<Output>() };
            output.entered.store(true, Ordering::Release);
            let mut running = output.running.0.lock().unwrap();
            while !*running { running = output.running.1.wait(running).unwrap(); }
            drop(running);
            std::thread::sleep(std::time::Duration::from_millis(6));
            let samples = unsafe { std::slice::from_raw_parts(data.cast::<i16>(), bytes / 2) };
            output.chunks.lock().unwrap_or_else(|e| e.into_inner()).push(samples.to_vec());
            0
        }
        unsafe extern "C" fn free(stream: *mut c_void) {
            drop(unsafe { Box::from_raw(stream.cast::<Output>()) });
        }
        let running = Arc::new((Mutex::new(false), Condvar::new()));
        let release = Release(running.clone());
        let entered = Arc::new(AtomicBool::new(false));
        let chunks = Arc::new(Mutex::new(Vec::new()));
        let sink = Sink::Pulse { _lib: None,
            stream: Box::into_raw(Box::new(Output { running, entered: entered.clone(), chunks: chunks.clone() })).cast(),
            write, latency: fake_latency, free, observation: Default::default() };
        let small = Arc::new(AtomicBool::new(true));
        let mut audio = Audio::start_with(sink, 48000.0, false, None,
            Some(Route { small: small.clone(), decided: Arc::new(AtomicBool::new(true)),
                #[cfg(feature = "brick")] bluetooth: Arc::new(AtomicBool::new(false)) }), |_| None);
        audio.push(&vec![12000; 8070 * 2]);
        assert!(entered.load(Ordering::Acquire), "test never reached the blocked device write");
        let before = audio.queue_health.startup_backpressure_us.load(Ordering::Relaxed);
        let start = std::time::Instant::now();
        // Two seconds of video, supplied without a video sleep: audio cannot pace these frames.
        for frame in 0..120 {
            if frame == 30 { audio.pause(true); }
            if frame == 60 { small.store(false, Ordering::Relaxed); audio.reassert_quantum(); }
            if frame == 90 { audio.pause(false); }
            audio.push(&vec![12000; 800 * 2]);
            assert!(start.elapsed() < std::time::Duration::from_millis(500),
                "video frame {frame} waited again for a muted output");
        }
        assert_eq!(audio.queue_health.startup_backpressure_us.load(Ordering::Relaxed), before,
            "muted frames repeatedly entered startup backpressure");
        assert_eq!(audio.buffered_ms(), 0.0, "muted sound accumulated a stale backlog");
        assert_eq!(audio.diagnostics()["queue"]["output_stalls"], 1);
        assert_eq!(audio.diagnostics()["queue"]["output_stalled"], true);
        drop(release);
        // Refill with a different held tone; the old muted sound must never play.
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
        loop {
            audio.push(&vec![-12000; 800 * 2]);
            if chunks.lock().unwrap().iter().filter(|c| c.iter().any(|&s| s != 0)).count() >= 2 { break; }
            assert!(std::time::Instant::now() < deadline, "sound did not return after the writer recovered");
            std::thread::sleep(std::time::Duration::from_millis(16));
        }
        audio.pause(true);
        assert_eq!(audio.diagnostics()["queue"]["output_stalled"], false);
        let captured = chunks.lock().unwrap();
        let sounding: Vec<_> = captured.iter().filter(|c| c.iter().any(|&s| s != 0)).collect();
        assert_eq!(sounding[0][0], 0, "sound returned with a hard edge");
        assert!(sounding[0].chunks_exact(2).all(|s| s[0] == s[1]), "fade split the stereo pair");
        assert!(sounding[0].windows(2).all(|s| (s[1] as i32 - s[0] as i32).abs() < 100),
            "recovered held tone contains a click");
        assert!(sounding[1].iter().all(|&s| s == -12000), "muted backlog played instead of fresh sound");
    }

    #[test]
    #[ignore = "timing tier: scripts/test-timing.sh (serial)"]
    fn timing_a_blocked_device_write_does_not_hold_up_the_next_game() {
        use std::sync::atomic::AtomicBool;
        struct Blocked { entered: Arc<AtomicBool>, release: Arc<AtomicBool> }
        struct Release(Arc<AtomicBool>);
        impl Drop for Release {
            fn drop(&mut self) { self.0.store(true, Ordering::Release); }
        }
        unsafe extern "C" fn write(stream: *mut c_void, _: *const c_void, _: usize, _: *mut c_int) -> c_int {
            let blocked = unsafe { &*stream.cast::<Blocked>() };
            blocked.entered.store(true, Ordering::Release);
            while !blocked.release.load(Ordering::Acquire) {
                std::thread::sleep(std::time::Duration::from_millis(2));
            }
            0
        }
        unsafe extern "C" fn free(stream: *mut c_void) {
            drop(unsafe { Box::from_raw(stream.cast::<Blocked>()) });
        }
        let entered = Arc::new(AtomicBool::new(false));
        let release = Arc::new(AtomicBool::new(false));
        let unblock = Release(release.clone());
        let sink = Sink::Pulse { _lib: None,
            stream: Box::into_raw(Box::new(Blocked { entered: entered.clone(), release })).cast(),
            write, latency: fake_latency, free, observation: Default::default() };
        let mut old = Audio::start(sink, 48000.0, false, None, |_| None);
        // Enough PCM to enter priming, without making the producer wait for more room.
        old.push(&vec![1000; restart_frames(old.target(), 800) * 2 + 72]);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
        while !entered.load(Ordering::Acquire) {
            assert!(std::time::Instant::now() < deadline, "writer never reached the device");
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        let finished = old.writer_finished.clone();
        let start = std::time::Instant::now();
        drop(old);
        assert!(start.elapsed() < STOP_WAIT + std::time::Duration::from_millis(200),
            "game switch joined a device write that cannot complete");
        assert!(!finished.load(Ordering::Acquire));
        let mut next = Audio::start(paced_sink(), 48000.0, false, None, |_| None);
        next.push(&vec![2000; 8070 * 2]);
        assert!(next.queue_health.ever_played.load(Ordering::Relaxed), "next game could not play sound");
        drop(unblock);
        while !finished.load(Ordering::Acquire) {
            assert!(std::time::Instant::now() < deadline, "old writer did not close after release");
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
    }

    #[test]
    fn pausing_during_prefill_keeps_the_pcm_after_the_fade_continuous() {
        let health = QueueHealth::default();
        let mut queue = VecDeque::from(vec![1234; 2304 * 2]);
        let mut chunk = [0; CHUNK_FRAMES * 2];
        health.fade_chunk(&mut queue, &mut chunk);
        assert!(chunk.iter().all(|&sample| sample == 1234));
        // Some sound already played through the fade. A later packet cannot be treated as
        // inaudible startup backlog and discard the remainder of that PCM prefix.
        health.enqueue(&mut queue, &vec![2345; 8070 * 2], 2304, 2304);
        assert_eq!(health.playing_chunk(&mut queue, &mut chunk), 0);
        assert!(chunk.iter().all(|&sample| sample == 1234), "startup trim skipped PCM after a pause fade");
    }

    /// The queue must preserve a restored SPU packet's beginning while waiting for a stream.
    /// Production feeds it in bounded pieces (`enqueue_startup`), tested with the real writer below.
    #[test]
    fn an_oversized_state_packet_keeps_its_beginning_before_playback() {
        let health = QueueHealth::default();
        let mut queue = VecDeque::new();
        let target = 2304;
        let first: Vec<i16> = (1..=8070i16).flat_map(|sample| [sample, -sample]).collect();
        assert_eq!(health.enqueue(&mut queue, &first, target, target), 0);
        let mut expected = VecDeque::from(first.clone());
        let mut chunk = [0; CHUNK_FRAMES * 2];
        assert_eq!(health.playing_chunk(&mut queue, &mut chunk), 0);
        for sample in chunk { assert_eq!(Some(sample), expected.pop_front()); }
        // Let the writer make room before the next regular producer packet.
        while queue.len() / 2 > target {
            assert_eq!(health.playing_chunk(&mut queue, &mut chunk), 0);
            for sample in chunk { assert_eq!(Some(sample), expected.pop_front()); }
        }
        let next = vec![9000; 960 * 2];
        assert_eq!(health.enqueue(&mut queue, &next, target, target), 0);
        expected.extend(&next);
        while queue.len() >= chunk.len() {
            assert_eq!(health.playing_chunk(&mut queue, &mut chunk), 0);
            for sample in chunk { assert_eq!(Some(sample), expected.pop_front()); }
        }
        assert_eq!(health.preplay_dropped_frames.load(Ordering::Relaxed), 0);
        assert_eq!(health.active_dropped_frames.load(Ordering::Relaxed), 0);
    }

    /// Stream linking must preserve the first sound, also for a restored SPU packet larger
    /// than the software queue. Exercise the real producer and writer, including the fade.
    #[test]
    fn a_delayed_stream_plays_the_first_pcm_without_discarding_the_start() {
        struct Capture {
            chunks: Arc<Mutex<Vec<Vec<i16>>>>,
            first: bool,
        }
        unsafe extern "C" fn write(stream: *mut c_void, data: *const c_void, bytes: usize, _: *mut c_int) -> c_int {
            let capture = unsafe { &mut *stream.cast::<Capture>() };
            let ms = if capture.first { capture.first = false; 100 } else { 1 };
            std::thread::sleep(std::time::Duration::from_millis(ms));
            let samples = unsafe { std::slice::from_raw_parts(data.cast::<i16>(), bytes / 2) };
            capture.chunks.lock().unwrap_or_else(|e| e.into_inner()).push(samples.to_vec());
            0
        }
        unsafe extern "C" fn free(stream: *mut c_void) {
            drop(unsafe { Box::from_raw(stream.cast::<Capture>()) });
        }
        let chunks = Arc::new(Mutex::new(Vec::new()));
        let sink = Sink::Pulse {
            _lib: None,
            stream: Box::into_raw(Box::new(Capture { chunks: chunks.clone(), first: true })).cast(),
            write, latency: fake_latency, free, observation: Default::default(),
        };
        let mut audio = Audio::start(sink, 48000.0, true, None, |_| None);
        let input: Vec<i16> = (1000..9070i16).flat_map(|n| [n, -n]).collect();
        audio.push(&input);
        let expected = audio.scratch.clone();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
        loop {
            let pcm = chunks.lock().unwrap();
            let sounding: Vec<_> = pcm.iter().filter(|c| c.iter().any(|&s| s != 0)).collect();
            if sounding.len() >= 2 {
                let second = sounding[1].to_vec();
                drop(pcm);
                assert!(second.as_slice() == &expected[CHUNK_FRAMES * 2..CHUNK_FRAMES * 4],
                    "the first PCM prefix was replaced by a later part of the game sound");
                break;
            }
            drop(pcm);
            assert!(std::time::Instant::now() < deadline, "first game sound never played");
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        assert_eq!(audio.queue_health.dropped_frames.load(Ordering::Relaxed), 0,
            "stream setup discarded game sound");
    }

    /// A linking write can block before the server starts accepting its real buffer. Do not
    /// spend the beginning of the game filling the fast writes that follow that first block.
    #[test]
    fn linking_the_stream_does_not_burst_consume_the_opening_pcm() {
        struct Connecting { writes: usize }
        unsafe extern "C" fn write(stream: *mut c_void, _: *const c_void, _: usize, _: *mut c_int) -> c_int {
            let server = unsafe { &mut *stream.cast::<Connecting>() };
            if server.writes == 0 { std::thread::sleep(std::time::Duration::from_millis(100)); }
            else if server.writes >= 18 { std::thread::sleep(std::time::Duration::from_millis(6)); }
            server.writes += 1;
            0
        }
        unsafe extern "C" fn free(stream: *mut c_void) {
            drop(unsafe { Box::from_raw(stream.cast::<Connecting>()) });
        }
        let sink = Sink::Pulse { _lib: None,
            stream: Box::into_raw(Box::new(Connecting { writes: 0 })).cast(),
            write, latency: fake_latency, free, observation: Default::default() };
        let mut audio = Audio::start(sink, 48000.0, true, None, |_| None);
        audio.push(&vec![1234; 8070 * 2]);
        for _ in 0..8 {
            std::thread::sleep(std::time::Duration::from_millis(16));
            audio.push(&vec![2345; 800 * 2]);
        }
        audio.pause(true);
        assert_eq!(audio.queue_health.playing_missing_frames.load(Ordering::Relaxed), 0,
            "the first game sound was consumed at linking speed instead of the PCM clock");
        assert_eq!(audio.queue_health.dropped_frames.load(Ordering::Relaxed), 0);
    }

    #[test]
    fn startup_backpressure_preserves_stereo_with_a_small_override() {
        use std::sync::atomic::AtomicBool;
        let health = Arc::new(QueueHealth::default());
        let queue = Arc::new(Mutex::new(VecDeque::new()));
        let done = Arc::new(AtomicBool::new(false));
        let (h, q, end) = (health.clone(), queue.clone(), done.clone());
        let restart = restart_frames(384, 800);
        let writer = std::thread::spawn(move || {
            let mut pcm = Vec::new();
            let mut playing = false;
            loop {
                {
                    let mut q = q.lock().unwrap();
                    assert!(q.len() / 2 <= restart, "startup accumulated a long audio delay");
                    playing |= q.len() / 2 >= restart;
                    if playing && q.len() >= CHUNK_FRAMES * 2 {
                        let mut chunk = [0; CHUNK_FRAMES * 2];
                        assert_eq!(h.playing_chunk(&mut q, &mut chunk), 0);
                        pcm.extend(chunk);
                    } else if end.load(Ordering::Acquire) {
                        pcm.extend(q.drain(..));
                        break;
                    }
                }
                std::thread::sleep(std::time::Duration::from_millis(1));
            }
            pcm
        });
        let input: Vec<i16> = (1..=8070i16).flat_map(|n| [n, -n]).collect();
        health.first_write.set(std::time::Instant::now()).unwrap();
        // The codec's clock runs here: a mark that says otherwise changes nothing.
        let dropped = health.enqueue_startup(&queue, &input, 384, restart, || true);
        done.store(true, Ordering::Release);
        let heard = writer.join().unwrap();
        assert_eq!(dropped, 0);
        assert_eq!(heard, input, "the opening sound lost or reordered stereo samples");
    }

    #[test]
    fn a_game_does_not_wait_for_a_silent_codec_whose_clock_stands() {
        let ms = std::time::Duration::from_millis;
        let start = |may_stand: bool| {
            let (health, queue) = (QueueHealth::default(), Mutex::new(VecDeque::new()));
            let began = std::time::Instant::now();
            health.first_write.set(began).unwrap();
            // Nothing reads the queue.
            health.enqueue_startup(&queue, &[1000; 9000 * 2], 384, 1184, || may_stand);
            let first = began.elapsed();
            for _ in 0..30 {
                health.enqueue_startup(&queue, &[1000; 800 * 2], 384, 1184, || may_stand);
            }
            assert!(health.output_stalled.load(Ordering::Relaxed) && queue.lock().unwrap().is_empty());
            assert_eq!(health.output_stalls.load(Ordering::Relaxed), 1);
            (first, began.elapsed() - first)
        };
        let (first, later) = start(true);
        assert!(first >= STANDING_CLOCK && first < ms(500), "the start stood for {first:?}");
        assert!(later < ms(200), "later pictures waited {later:?}");
        assert!(start(false).0 >= ms(2000), "a slow output that is not silent keeps its time");
    }

    #[test]
    fn a_silent_codec_leaves_the_queue_to_a_writer_that_starts_late() {
        let health = Arc::new(QueueHealth::default());
        let queue = Arc::new(Mutex::new(VecDeque::new()));
        let (h, q) = (health.clone(), queue.clone());
        let restart = 1184;
        let writer = std::thread::spawn(move || {
            // Busy opening the output for longer than the short wait. Then, as the real one, nothing before the queue is full.
            std::thread::sleep(STANDING_CLOCK * 4);
            let until = std::time::Instant::now() + std::time::Duration::from_secs(1);
            while q.lock().unwrap().len() / 2 < restart {
                if std::time::Instant::now() > until { return 0; }
                std::thread::sleep(std::time::Duration::from_millis(1));
            }
            h.first_write.set(std::time::Instant::now()).unwrap();
            let mut frames = 0;
            while frames < 9000 && std::time::Instant::now() < until {
                let mut q = q.lock().unwrap();
                let n = q.len().min(CHUNK_FRAMES * 2);
                frames += q.drain(..n).count() / 2;
                drop(q);
                std::thread::sleep(std::time::Duration::from_millis(1));
            }
            frames
        });
        let dropped = health.enqueue_startup(&queue, &[1000; 9000 * 2], 384, restart, || true);
        assert_eq!((dropped, writer.join().unwrap()), (0, 9000), "the queue was emptied under a writer that waits for it");
        assert_eq!(health.output_stalls.load(Ordering::Relaxed), 0);
    }

    #[test]
    fn a_short_route_preserves_pcm_queued_before_the_first_playing_pop() {
        use std::sync::atomic::AtomicBool;
        let small = Arc::new(AtomicBool::new(false));
        let decided = Arc::new(AtomicBool::new(false));
        let sink = Sink::Pulse { _lib: None, stream: std::ptr::NonNull::<c_void>::dangling().as_ptr(),
            write: fake_write, latency: fake_latency, free: fake_free, observation: Default::default() };
        let mut audio = Audio::start_with(sink, 48000.0, false, None,
            Some(Route { small: small.clone(), decided, #[cfg(feature = "brick")] bluetooth: Arc::new(AtomicBool::new(false)) }), |_| None);
        audio.pause(true);
        // The producer filled for the still-undecided 48 ms route. The writer then chose
        // 20 ms and played one block before the producer's next call (pocket SNES startup).
        let prefix: Vec<i16> = (1..=3104i16).flat_map(|n| [n, -n]).collect();
        audio.queue.lock().unwrap().extend(&prefix);
        let mut first = [0; CHUNK_FRAMES * 2];
        audio.queue_health.playing_chunk(&mut audio.queue.lock().unwrap(), &mut first);
        small.store(true, Ordering::Relaxed);
        let done = Arc::new(AtomicBool::new(false));
        let (queue, end) = (audio.queue.clone(), done.clone());
        let consumer = std::thread::spawn(move || {
            // Give the producer both calls before draining: the old active path overflowed
            // on the second. Startup backpressure instead waits for this PCM to play.
            std::thread::sleep(std::time::Duration::from_millis(20));
            let mut pcm = Vec::new();
            loop {
                let finished = end.load(Ordering::Acquire);
                pcm.extend(queue.lock().unwrap().drain(..));
                if finished { break; }
                std::thread::sleep(std::time::Duration::from_millis(1));
            }
            pcm
        });
        let input: Vec<i16> = (9000..9800i16).flat_map(|n| [n, -n]).collect();
        let mut expected = prefix;
        for _ in 0..2 {
            audio.push(&input);
            expected.extend(&audio.scratch);
        }
        done.store(true, Ordering::Release);
        let mut heard = first.to_vec();
        heard.extend(consumer.join().unwrap());
        assert_eq!(audio.queue_health.dropped_frames.load(Ordering::Relaxed), 0,
            "route selection cut the beginning after playback had already started");
        assert!(heard == expected, "the route handover lost or reordered the opening stereo PCM");
    }

    #[test]
    fn a_closed_stream_does_not_trap_startup_and_reports_the_unplayed_tail() {
        let health = QueueHealth::default();
        health.state.store(4, Ordering::Relaxed);
        let queue = Mutex::new(VecDeque::new());
        let samples = vec![1234; 8070 * 2];
        let lost = health.enqueue_startup(&queue, &samples, 2304, 2304, || false);
        assert_eq!(lost + queue.lock().unwrap().len() / 2, 8070);
        assert!(lost > 0, "a closed output cannot claim it played the whole opening sound");
        assert_eq!(health.preplay_dropped_frames.load(Ordering::Relaxed), lost as u64);
    }

    /// An explicit 8 ms bench override still reaches playback and preserves the pending prefix,
    /// including when the regular delivery is conservatively rounded up.
    #[test]
    fn a_small_override_reaches_playback_without_cutting_the_waiting_prefix() {
        assert_eq!(delivery_frames(59.7275, 60.0), 800);
        for delivery in [800, 801, 804] {
            let target = 384;
            let restart = restart_frames(target, delivery);
            let health = QueueHealth::default();
            let mut queue = VecDeque::from(vec![1234; 4000 * 2]);
            for _ in 0..2 {
                health.enqueue(&mut queue, &vec![2345; 800 * 2], target, restart);
                if queue.len() / 2 >= restart { break; }
            }
            assert!(queue.len() / 2 >= restart, "writer stuck in prefill with delivery {delivery}");
            assert_eq!(queue.front(), Some(&1234), "the first sound was discarded");
        }
    }

    /// A rate-control target is measured before a delivery, not at the writer's after-push start.
    /// Preserve valid stereo samples through the fourth writer block before the next delivery.
    #[test]
    fn a_sixty_hz_frame_and_the_writers_next_block_fit_without_a_zero_tail() {
        let health = QueueHealth::default();
        let target = OUT_RATE as usize * TARGET_MS / 1000;
        let mut queue = VecDeque::from(vec![1234i16; restart_frames(target, 800) * 2]);
        let mut chunk = [0; CHUNK_FRAMES * 2];
        for _ in 0..4 {
            assert_eq!(health.playing_chunk(&mut queue, &mut chunk), 0,
                "writer inserted silence just before the next 60 Hz frame");
            assert!(chunk.iter().all(|&s| s == 1234));
        }
        health.enqueue(&mut queue, &vec![2345; 800 * 2], target, restart_frames(target, 800));
        assert_eq!(health.playing_chunk(&mut queue, &mut chunk), 0);
        assert!(chunk.iter().all(|&s| s == 1234 || s == 2345));
    }

    /// Use the real resampler, controller and queue over 20 resumes and a long final play window.
    /// Deliveries can be 10 ms late within an otherwise regular 60 Hz display interval; the
    /// writer may consume two blocks together. The old restart rule adopts a reference one
    /// delivery too low. Waiting for a delivery fixes that without raising the steady target.
    #[test]
    fn repeated_resumes_keep_pcm_continuous_after_rate_control_has_settled() {
        fn replay(reserve: bool, phase: u64) -> (u64, u64) {
            let target = 960;
            let threshold = if reserve { restart_frames(target, delivery_frames(59.7275, 60.0)) } else { target };
            let health = QueueHealth::default();
            let mut queue = VecDeque::new();
            let mut expected = VecDeque::new();
            let mut rate = RateControl::default();
            let mut resampler = crate::resample::Resampler::new(true);
            let ratio = (32768.0 * 60.0 / 59.7275) / OUT_RATE as f64;
            resampler.prepare(ratio);
            let (mut writer_index, mut next_write) = (0u64, phase);
            let (mut source_frame, mut input_frames) = (0, 0);
            let (mut playing, mut paused) = (false, false);
            let (mut missing, mut produced, mut consumed) = (0, 0, 0);
            let is_paused = |t: u64| (1..=20).any(|n| (n * 2_000_000..n * 2_000_000 + 500_000).contains(&t));
            let mut output = Vec::new();
            for tick in 0..10_800u64 {
                let deadline = tick * 1_000_000 / 60;
                let at = deadline + if tick % 6 == 3 { 10_000 } else { 0 };
                while next_write <= at {
                    let pause = is_paused(next_write);
                    if pause && !paused && queue.len() >= CHUNK_FRAMES * 2 {
                        queue.drain(..CHUNK_FRAMES * 2);
                        if reserve { expected.drain(..CHUNK_FRAMES * 2); }
                        consumed += CHUNK_FRAMES;
                    }
                    paused = pause;
                    if paused { playing = false; }
                    else {
                        if !playing && queue.len() >= threshold * 2 { playing = true; }
                        if playing {
                            for _ in 0..2 {
                                let mut chunk = [0; CHUNK_FRAMES * 2];
                                let absent = health.playing_chunk(&mut queue, &mut chunk);
                                missing += absent;
                                consumed += CHUNK_FRAMES - absent;
                                if reserve {
                                    for sample in chunk {
                                        assert_eq!(Some(sample), expected.pop_front(), "PCM lost or reordered after resume");
                                    }
                                }
                            }
                        }
                    }
                    writer_index += 1;
                    next_write = phase + writer_index * (2 * CHUNK_FRAMES) as u64 * 1_000_000 / OUT_RATE as u64;
                }
                if !is_paused(deadline) {
                    let end = ((source_frame + 1) as f64 * 32768.0 / 59.7275).floor() as usize;
                    let count = end - input_frames;
                    input_frames = end;
                    source_frame += 1;
                    let input: Vec<i16> = (0..count).flat_map(|i| {
                        let sample = 1000 + ((input_frames + i) % 3000) as i16;
                        [sample, -sample]
                    }).collect();
                    let step = rate.step(ratio, queue.len() / 2, target, count as f64 / ratio, playing);
                    output.clear();
                    resampler.process(&input, step, &mut output);
                    produced += output.len() / 2;
                    if reserve { expected.extend(output.iter().copied()); }
                    if health.enqueue(&mut queue, &output, target, threshold) > 0 { rate.fill = Some(target as f64); }
                }
            }
            let drops = health.dropped_frames.load(Ordering::Relaxed);
            assert_eq!(produced as u64, consumed as u64 + queue.len() as u64 / 2 + drops);
            (missing as u64, drops)
        }
        assert!(replay(false, 7_000).0 > 0, "the original starvation pattern was not reproduced");
        for phase in [0, 7_000] {
            assert_eq!(replay(true, phase), (0, 0), "audible loss at writer phase {phase}");
        }
        for fps in [50.0, 59.7275, 60.0] {
            assert_eq!(restart_frames(2304, delivery_frames(fps, 60.0)), 2304 + delivery_frames(fps, 60.0),
                "the 48 ms target needs the same before/after-push alignment");
        }
    }

    /// PAL uses the longer target but formerly omitted the delivery from its restart reserve.
    /// The warm controller then held a reference below the intended target. A skipped refresh
    /// and a 12 ms late delivery expose the deficit over repeated pauses, without any dropped
    /// packet or backend xrun. Keep every generated stereo sample, including after warmup.
    #[test]
    fn pal_resumes_keep_pcm_when_the_warm_reference_has_settled() {
        fn replay(aligned: bool, source_phase: u64) -> (u64, u64) {
            let target = cadence_target_frames(50.0, 60.0);
            let delivery = delivery_frames(50.0, 60.0);
            let restart = if aligned { restart_frames(target, delivery) } else { target };
            let health = QueueHealth::default();
            let mut q = VecDeque::new();
            let mut expected = VecDeque::new();
            let mut rate = RateControl::default();
            let mut resampler = crate::resample::Resampler::new(true);
            let ratio = 44100.0 / OUT_RATE as f64;
            resampler.prepare(ratio);
            let mut output = Vec::new();
            let (mut writer, mut next_write) = (0u64, 6000u64);
            let (mut playing, mut paused) = (false, false);
            let mut owed = source_phase as f64 / 300.0;
            let (mut generated, mut consumed, mut missing, mut input_frames) = (0u64, 0u64, 0u64, 0usize);
            let is_paused = |t: u64| (0..20).any(|n| (8_000_000 + n * 8_200_000..11_000_000 + n * 8_200_000).contains(&t));
            for tick in 0..14_400u64 {
                let deadline = tick * 1_000_000 / 60;
                let at = deadline + if tick % 6 == 3 { 12_000 } else { 0 };
                while next_write <= at {
                    let pause = is_paused(next_write);
                    if pause && !paused && q.len() >= CHUNK_FRAMES * 2 {
                        let mut chunk = [0; CHUNK_FRAMES * 2];
                        health.fade_chunk(&mut q, &mut chunk);
                        if aligned { expected.drain(..CHUNK_FRAMES * 2); }
                        consumed += CHUNK_FRAMES as u64;
                    }
                    paused = pause;
                    if paused { playing = false; }
                    else {
                        for _ in 0..2 {
                            if !playing && q.len() / 2 >= restart { playing = true; }
                            if playing {
                                let mut chunk = [0; CHUNK_FRAMES * 2];
                                let absent = health.playing_chunk(&mut q, &mut chunk);
                                missing += absent as u64;
                                consumed += (CHUNK_FRAMES - absent) as u64;
                                if aligned {
                                    for sample in chunk { assert_eq!(Some(sample), expected.pop_front(), "PAL resume lost or reordered PCM"); }
                                }
                            }
                        }
                    }
                    writer += 1;
                    next_write = 6000 + writer * (CHUNK_FRAMES * 2) as u64 * 1_000_000 / OUT_RATE as u64;
                }
                if !is_paused(deadline) {
                    // Match pocket-core::frames_due: PAL repeats one display picture in six.
                    owed += 1.0 / 60.0;
                    let runs = (owed / 0.02) as usize;
                    owed -= runs as f64 * 0.02;
                    let input: Vec<i16> = (0..runs * 882).flat_map(|i| {
                        let sample = 1000 + ((input_frames + i) % 3000) as i16;
                        [sample, -sample]
                    }).collect();
                    input_frames += input.len() / 2;
                    let step = rate.step(ratio, q.len() / 2, target, input.len() as f64 / 2.0 / ratio, playing);
                    output.clear();
                    resampler.process(&input, step, &mut output);
                    generated += output.len() as u64 / 2;
                    if aligned { expected.extend(output.iter().copied()); }
                    if health.enqueue(&mut q, &output, target, restart) > 0 { rate.fill = Some(target as f64); }
                }
            }
            let dropped = health.dropped_frames.load(Ordering::Relaxed);
            assert_eq!(generated, consumed + q.len() as u64 / 2 + dropped, "incomplete PCM accounting");
            (missing, dropped)
        }
        for phase in [2, 3] {
            assert!(replay(false, phase).0 > 0, "the old PAL reserve did not reproduce starvation");
            assert_eq!(replay(true, phase), (0, 0), "PCM loss after PAL pause phase {phase}");
        }
    }

    /// Device trace: after resume a PAL frame left 2925 output frames. Five ms later the display
    /// repeated a picture (no new samples). The old overflow cap cut the queue to 960 on that empty
    /// tick, then the writer ran dry before the next PAL frame. Replay its valid stereo prefix.
    #[test]
    fn a_repeated_pal_picture_after_resume_keeps_the_audio_until_the_next_core_frame() {
        let health = QueueHealth::default();
        let mut q = VecDeque::from(vec![1234i16; 2925 * 2]);
        health.enqueue(&mut q, &[], 960, 960);
        let mut chunk = [0; CHUNK_FRAMES * 2];
        for _ in 0..7 {
            assert_eq!(health.playing_chunk(&mut q, &mut chunk), 0, "silence before the next PAL frame");
            assert!(chunk.iter().all(|&s| s == 1234));
        }
        assert_eq!(health.snapshot()["dropped_frames"], 0, "a repeated picture discarded audible samples");
        health.enqueue(&mut q, &vec![2345; 960 * 2], 960, 960);
        assert_eq!(health.playing_chunk(&mut q, &mut chunk), 0);
    }

    /// Shift the first resumed PAL frame through every phase of a 60 Hz display. Its skipped
    /// refresh plus a 7 ms scheduling delay is longer than the old 20 ms queue, even though every
    /// emulated frame still supplies exactly 882 samples at 44100 Hz. The writer must keep playing
    /// the queued prefix until that next burst, with no inserted zeros.
    #[test]
    fn pal_resume_has_reserve_for_a_skipped_refresh_and_a_late_frame() {
        for refresh_phase in 0..6 {
            let target = cadence_target_frames(50.0, 60.0);
            let health = QueueHealth::default();
            let mut queue = VecDeque::from(vec![1234i16; target * 2]);
            let mut chunk = [0; CHUNK_FRAMES * 2];
            let gap_frames = OUT_RATE as usize / 60 * if refresh_phase == 0 { 2 } else { 1 }
                + OUT_RATE as usize * 7 / 1000;
            for _ in 0..gap_frames.div_ceil(CHUNK_FRAMES) {
                assert_eq!(health.playing_chunk(&mut queue, &mut chunk), 0,
                    "PAL resume phase {refresh_phase} ran out before its next source frame");
                assert!(chunk.iter().all(|&s| s == 1234));
            }
        }
        // A 60 Hz source on a 60 Hz display and a Game Boy near it keep the short queue.
        assert_eq!(cadence_target_frames(60.0, 60.0), 0);
        assert_eq!(cadence_target_frames(59.7275, 60.0), 0);
    }

    #[test]
    fn android_sega_slow_core_audio_spans_a_late_picture() {
        let mut audio = Audio::start(paced_sink(), 44100.0, true, None, |_| None);
        let original = audio.target_ms();
        audio.set_source_timing(44100.0, 30.0, 60.0);
        let target = (audio.target_ms() * OUT_RATE as f64 / 1000.0) as usize;
        let health = QueueHealth::default();
        let mut queue = VecDeque::from(vec![1234i16; target * 2]);
        let mut chunk = [0; CHUNK_FRAMES * 2];
        // A normal 33-ms picture plus 20 ms scheduling delay must keep the queued
        // sound intact. The old 48-ms heavy-core queue runs out here.
        for _ in 0..10 {
            assert_eq!(health.playing_chunk(&mut queue, &mut chunk), 0, "30-Hz source ran out before its next picture");
            assert!(chunk.iter().all(|&s| s == 1234));
        }
        assert_eq!(audio.input_rate(), 44100.0, "queue reserve does not change pitch");
        audio.set_source_timing(44100.0, 60.0, 60.0);
        assert_eq!(audio.target_ms(), original, "a 60-Hz source keeps its existing reserve");
    }

    /// A core run once per refresh (Android's player since 17.11.2026, `core_pacing`) plays its samples at the display's
    /// pace: a SNES's 60.10 frames a second become the screen's 60, so its sound is fed 0.16 % slower and keeps its pitch.
    /// A 50 Hz game on a 60 Hz screen goes by time and keeps the core's rate.
    #[test]
    fn a_core_paced_by_the_display_feeds_its_sound_at_the_display_rate() {
        let mut audio = Audio::start(paced_sink(), 32040.0, false, None, |_| None);
        audio.set_paced_timing(32040.0, 60.0988, 60.0);
        assert!((audio.input_rate() - 32040.0 * 60.0 / 60.0988).abs() < 1e-6, "{}", audio.input_rate());
        audio.set_paced_timing(44100.0, 50.007, 60.0);
        assert_eq!(audio.input_rate(), 44100.0);
        audio.set_paced_timing(32768.0, 59.7275, 59.94);
        assert!((audio.input_rate() - 32768.0 * 59.94 / 59.7275).abs() < 1e-6);
    }

    /// Review 0.3: every game sampled PipeWire with helper programs every 2 s (about 7 processes a second, `vdev`
    /// measure in REVIEW-OPUS-0.3-MERGES.md). A game's sound starts none of that unless a bench asks.
    #[test]
    fn a_game_starts_no_pipewire_sampler_unless_a_bench_asks() {
        let mut audio = Audio::start(paced_sink(), 48000.0, false, None, |_| None);
        audio.opened(false);
        assert!(audio.pw_stats.is_none(), "no helper programs beside a game");
        assert!(audio.diagnostics()["pipewire"].is_null(), "unknown, never zero");
        audio.observe_pipewire();
        assert!(audio.pw_stats.is_some(), "`audio stats` starts it");
        let mut bench = Audio::start(paced_sink(), 48000.0, false, None, |_| None);
        bench.opened(true);
        assert!(bench.pw_stats.is_some(), "{PW_STATS_ENV} starts it at the open");
    }

    #[test]
    fn a_late_frame_preserves_the_queued_audio_and_counts_only_missing_frames() {
        let health = QueueHealth::default();
        let mut queue = VecDeque::from(vec![100, -100, 200, -200, 300, -300]);
        let mut chunk = [99; 8];
        assert_eq!(health.playing_chunk(&mut queue, &mut chunk), 1);
        assert_eq!(chunk, [100, -100, 200, -200, 300, -300, 0, 0]);
        assert!(queue.is_empty(), "a late frame left older samples queued");
        let observed = health.snapshot();
        assert_eq!(observed["playing_underruns"], 1);
        assert_eq!(observed["playing_missing_frames"], 1);
        assert_eq!(observed["playing_silence_frames"], 1);
        // The next core frame resumes in order; no old audio leaks after the missing tail.
        queue.extend([400, -400, 500, -500, 600, -600, 700, -700]);
        assert_eq!(health.playing_chunk(&mut queue, &mut chunk), 0);
        assert_eq!(chunk, [400, -400, 500, -500, 600, -600, 700, -700]);
        assert_eq!(health.snapshot()["playing_underruns"], 1);
    }

    // Per test thread: the tests run in parallel, and a drop runs on the thread that owns the sink.
    thread_local! {
        static PCM_CLOSED: Cell<usize> = const { Cell::new(0) };
        static PULSE_FREED: Cell<usize> = const { Cell::new(0) };
    }
    fn closed() -> usize {
        PCM_CLOSED.with(Cell::get)
    }
    fn freed() -> usize {
        PULSE_FREED.with(Cell::get)
    }

    unsafe extern "C" fn fake_write(_: *mut c_void, _: *const c_void, _: usize, _: *mut c_int) -> c_int {
        0
    }
    unsafe extern "C" fn fake_latency(_: *mut c_void, _: *mut c_int) -> u64 {
        0
    }
    unsafe extern "C" fn fake_free(_: *mut c_void) {
        PULSE_FREED.with(|c| c.set(c.get() + 1));
    }
    unsafe extern "C" fn fake_writei(_: *mut c_void, _: *const c_void, _: c_ulong) -> c_long {
        0
    }
    unsafe extern "C" fn fake_recover(_: *mut c_void, err: c_int, _: c_int) -> c_int {
        err
    }
    unsafe extern "C" fn fake_delay(_: *mut c_void, _: *mut c_long) -> c_int {
        0
    }
    unsafe extern "C" fn fake_close(_: *mut c_void) -> c_int {
        PCM_CLOSED.with(|c| c.set(c.get() + 1));
        0
    }

    fn alsa_sink() -> Sink {
        Sink::Alsa {
            _lib: None,
            pcm: std::ptr::NonNull::<c_void>::dangling().as_ptr(),
            writei: fake_writei,
            recover: fake_recover,
            delay: fake_delay,
            close: fake_close,
            ring: Ring::Short,
            observation: Default::default(),
        }
    }

    /// The idle-CPU bug: the UI sound mixer "closed" the output by dropping the sink, which left the
    /// PipeWire stream (and its data-loop thread, woken 160 times a second) alive behind every game.
    #[test]
    fn dropping_an_alsa_sink_closes_its_stream() {
        let before = closed();
        let sink = alsa_sink();
        assert_eq!(closed(), before, "open until dropped");
        drop(sink);
        assert_eq!(closed(), before + 1, "closed once, by the drop");
    }

    #[test]
    fn dropping_a_pulse_sink_frees_its_stream() {
        let before = freed();
        let sink = Sink::Pulse { _lib: None, stream: std::ptr::NonNull::<c_void>::dangling().as_ptr(), write: fake_write, latency: fake_latency, free: fake_free, observation: Default::default() };
        drop(sink);
        assert_eq!(freed(), before + 1);
    }

    static WORKER_FREED: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    unsafe extern "C" fn paced_write(_: *mut c_void, _: *const c_void, _: usize, _: *mut c_int) -> c_int {
        std::thread::sleep(std::time::Duration::from_millis(1));
        0
    }
    unsafe extern "C" fn counted_free(_: *mut c_void) {
        WORKER_FREED.fetch_add(1, Ordering::SeqCst);
    }

    fn paced_sink() -> Sink {
        Sink::Pulse { _lib: None, stream: std::ptr::NonNull::<c_void>::dangling().as_ptr(), write: paced_write, latency: fake_latency, free: counted_free, observation: Default::default() }
    }

    /// Android: a queue that ran dry while playing grows to the heavy cores' reserve for the rest of the game, on the
    /// producer's side (the rate control steers to it) and the writer's alike; one that never runs dry keeps its own.
    /// 0.8.1 kept 32 ms all game long on every phone, and a Galaxy A06 crackled in every SNES and GBA game.
    #[test]
    fn a_queue_that_ran_dry_grows_its_reserve_for_the_rest_of_the_game() {
        let wait = |condition: &dyn Fn() -> bool| {
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
            while !condition() {
                assert!(std::time::Instant::now() < deadline, "writer did not reach the requested phase");
                std::thread::sleep(std::time::Duration::from_millis(2));
            }
        };
        let heavy = HEAVY_TARGET_MS as f64;
        let mut audio = Audio::start(paced_sink(), 48000.0, false, None, |_| None);
        audio.grow_after_underruns(true);
        let before = audio.target_ms();
        assert!(before < heavy, "a light core starts with the short reserve: {before} ms");
        wait(&|| audio.queue_health.prefill_waits.load(Ordering::Relaxed) > 0);
        audio.push(&vec![100; 4800 * 2]);
        wait(&|| audio.queue_health.playing_underruns.load(Ordering::Relaxed) > 0);
        wait(&|| audio.target_ms() >= heavy);
        assert_eq!(audio.target_ms(), heavy, "grown to the heavy reserve, no further");
        // The writer refills to it as after a pause (silence, then a fade in), not over seconds of pitch change.
        wait(&|| audio.queue_health.refill_silence_chunks.load(Ordering::Relaxed) > 0);
        drop(audio);
        // Off (Linux, measured handhelds): the reserve stays as it was.
        let mut audio = Audio::start(paced_sink(), 48000.0, false, None, |_| None);
        audio.grow_after_underruns(false);
        wait(&|| audio.queue_health.prefill_waits.load(Ordering::Relaxed) > 0);
        audio.push(&vec![100; 4800 * 2]);
        wait(&|| audio.queue_health.playing_underruns.load(Ordering::Relaxed) > 0);
        std::thread::sleep(std::time::Duration::from_millis(20));
        assert_eq!(audio.target_ms(), before);
        assert_eq!(audio.queue_health.refill_silence_chunks.load(Ordering::Relaxed), 0, "no refill without growing");
    }

    #[test]
    fn starving_a_running_writer_and_resuming_without_samples_are_observable() {
        let wait = |condition: &dyn Fn() -> bool| {
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
            while !condition() {
                assert!(std::time::Instant::now() < deadline, "writer did not reach the requested phase");
                std::thread::sleep(std::time::Duration::from_millis(2));
            }
        };
        let mut audio = Audio::start(paced_sink(), 48000.0, false, None, |_| None);
        wait(&|| audio.queue_health.prefill_waits.load(Ordering::Relaxed) > 0);
        assert_eq!(*audio.underruns.lock().unwrap(), 0, "old playing-only count misses startup waits");
        audio.push(&vec![100; 4800 * 2]);
        wait(&|| audio.queue_health.playing_underruns.load(Ordering::Relaxed) > 0);
        audio.pause(true);
        wait(&|| audio.queue_health.state.load(Ordering::Relaxed) == 2);
        audio.pause(false);
        wait(&|| audio.queue_health.refill_silence_chunks.load(Ordering::Relaxed) > 0);
        let counters = audio.diagnostics();
        assert!(counters["queue"]["playing_underruns"].as_u64().unwrap() > 0);
        assert!(counters["queue"]["refill_silence_chunks"].as_u64().unwrap() > 0);
        assert_eq!(counters["queue"]["state"], "refill");
        assert!(counters["pipewire"].is_null(), "a fake sink cannot prove client xruns");
    }

    // The Brick's suspend (`Audio::hold`): statics, as the writer thread closes and opens the streams.
    #[cfg(feature = "brick")]
    static HOLD_WRITES: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    #[cfg(feature = "brick")]
    static HOLD_CLOSED: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    #[cfg(feature = "brick")]
    static HOLD_OPENS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    #[cfg(feature = "brick")]
    unsafe extern "C" fn hold_writei(_: *mut c_void, _: *const c_void, frames: c_ulong) -> c_long {
        std::thread::sleep(std::time::Duration::from_millis(1));
        HOLD_WRITES.fetch_add(1, Ordering::SeqCst);
        frames as c_long
    }
    #[cfg(feature = "brick")]
    unsafe extern "C" fn hold_close(_: *mut c_void) -> c_int {
        HOLD_CLOSED.fetch_add(1, Ordering::SeqCst);
        0
    }
    #[cfg(feature = "brick")]
    fn hold_sink(_: Ring) -> Option<Sink> {
        HOLD_OPENS.fetch_add(1, Ordering::SeqCst);
        Some(Sink::Alsa {
            _lib: None,
            pcm: std::ptr::NonNull::<c_void>::dangling().as_ptr(),
            writei: hold_writei,
            recover: fake_recover,
            delay: fake_delay,
            close: hold_close,
            ring: Ring::Short,
            observation: Default::default(),
        })
    }

    /// A native PCM primed during the initial route replacement keeps running while
    /// the first game packets arrive. A late reserve then exhausts that silence and
    /// the second prefill reports EPIPE before any game sound has played.
    #[cfg(feature = "brick")]
    #[test]
    fn a_native_brick_game_start_does_not_run_the_pcm_before_its_queue_is_ready() {
        use std::sync::atomic::AtomicBool;
        #[derive(Default)]
        struct State {
            reserve_ready: AtomicBool,
            early_writes: AtomicUsize,
            expired: AtomicBool,
            sounding: Mutex<Vec<Vec<i16>>>,
        }
        static CONTEXT: Mutex<Option<Arc<State>>> = Mutex::new(None);
        unsafe extern "C" fn write(pcm: *mut c_void, samples: *const c_void, frames: c_ulong) -> c_long {
            let state = unsafe { &*pcm.cast::<Arc<State>>() };
            if !state.reserve_ready.load(Ordering::Acquire) {
                state.early_writes.fetch_add(1, Ordering::Relaxed);
            }
            if state.expired.swap(false, Ordering::AcqRel) { return -32; }
            let samples = unsafe { std::slice::from_raw_parts(samples.cast::<i16>(), frames as usize * 2) };
            if samples.iter().any(|&s| s != 0) { state.sounding.lock().unwrap().push(samples.to_vec()); }
            std::thread::sleep(std::time::Duration::from_millis(5));
            frames as c_long
        }
        unsafe extern "C" fn close(pcm: *mut c_void) -> c_int {
            drop(unsafe { Box::from_raw(pcm.cast::<Arc<State>>()) });
            0
        }
        unsafe extern "C" fn control(_: *mut c_void) -> c_int { 0 }
        unsafe extern "C" fn recover(_: *mut c_void, _: c_int, _: c_int) -> c_int { 0 }
        fn open(ring: Ring) -> Option<Sink> {
            let state = CONTEXT.lock().unwrap().as_ref().unwrap().clone();
            Some(Sink::Alsa {
                _lib: None, pcm: Box::into_raw(Box::new(state)).cast(),
                writei: write, recover, delay: fake_delay, close, ring,
                observation: crate::platform::audio_backend::Observation::with_native_pause(control, control),
            })
        }
        let state = Arc::new(State::default());
        *CONTEXT.lock().unwrap() = Some(state.clone());
        // The keeper replaces the initially short stream with its cycle ring.
        let route = Route { small: Arc::new(AtomicBool::new(false)), decided: Arc::new(AtomicBool::new(true)),
            bluetooth: Arc::new(AtomicBool::new(false)) };
        let mut audio = Audio::start_with(open(Ring::Short).unwrap(), 48000.0, false, None, Some(route), open);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
        while audio.queue_health.prefill_waits.load(Ordering::Relaxed) == 0 {
            assert!(std::time::Instant::now() < deadline, "writer never waited for the first game packet");
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        // Advance the fake native clock across the measured 21–61 ms reserve
        // wait. Only a PCM already started by silence can exhaust its buffer.
        state.expired.store(state.early_writes.load(Ordering::Relaxed) != 0, Ordering::Release);
        state.reserve_ready.store(true, Ordering::Release);
        audio.push(&vec![400; restart_frames(audio.target(), 800) * 2 + 72]);
        while state.sounding.lock().unwrap().is_empty() {
            assert!(std::time::Instant::now() < deadline, "game sound never started");
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        let snapshot = audio.diagnostics();
        drop(audio);
        *CONTEXT.lock().unwrap() = None;
        let sounding = state.sounding.lock().unwrap();
        assert_eq!(&sounding[0][..2], &[0, 0], "first game PCM lost its fade-in");
        assert_eq!(snapshot["backend"]["alsa"]["xrun_errors"], 0,
            "the native clock ran dry before the first game PCM: {snapshot}");
        assert_eq!(snapshot["backend"]["alsa"]["recover_calls"], 0);
        assert_eq!(snapshot["queue"]["dropped_frames"], 0, "the first game sound was discarded");
    }

    /// A screen-off wake resumes emulation while ALSA opens again. Its first PCM must wait
    /// for the new output rather than overflow the old active queue and skip game sound.
    #[cfg(feature = "brick")]
    #[test]
    fn a_paused_native_brick_pcm_cannot_xrun_while_the_menu_is_busy() {
        use std::ffi::{c_int, c_long, c_ulong, c_void};
        use std::sync::atomic::AtomicBool;
        struct Pcm {
            paused: Arc<AtomicBool>,
            drains: Arc<AtomicUsize>,
            silent_writes: usize,
            chunks: Arc<Mutex<Vec<(std::time::Instant, Vec<i16>)>>>,
        }
        unsafe extern "C" fn write(p: *mut c_void, samples: *const c_void, n: c_ulong) -> c_long {
            let pcm = unsafe { &mut *p.cast::<Pcm>() };
            pcm.chunks.lock().unwrap().push((std::time::Instant::now(), unsafe { std::slice::from_raw_parts(samples.cast::<i16>(), n as usize * 2) }.to_vec()));
            if pcm.paused.load(Ordering::Relaxed) {
                pcm.silent_writes += 1;
                // Three silent chunks then the measured menu scheduling gap:
                // an unparked native PCM exhausts its reserve and reports EPIPE.
                if pcm.silent_writes == 3 { return -32; }
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
            n as c_long
        }
        unsafe extern "C" fn drain(p: *mut c_void) -> c_int {
            unsafe { (*p.cast::<Pcm>()).drains.fetch_add(1, Ordering::Relaxed); }
            0
        }
        unsafe extern "C" fn control(_: *mut c_void) -> c_int { 0 }
        unsafe extern "C" fn recover(_: *mut c_void, _: c_int, _: c_int) -> c_int { 0 }
        unsafe extern "C" fn delay(_: *mut c_void, out: *mut c_long) -> c_int { unsafe { *out = 0 }; 0 }
        unsafe extern "C" fn close(p: *mut c_void) -> c_int { drop(unsafe { Box::from_raw(p.cast::<Pcm>()) }); 0 }
        let paused = Arc::new(AtomicBool::new(false));
        let drains = Arc::new(AtomicUsize::new(0));
        let chunks = Arc::new(Mutex::new(Vec::new()));
        let sink = Sink::Alsa {
            _lib: None,
            pcm: Box::into_raw(Box::new(Pcm { paused: paused.clone(), drains: drains.clone(), silent_writes: 0, chunks: chunks.clone() })).cast(),
            writei: write, recover, delay, close, ring: Ring::Short,
            observation: crate::platform::audio_backend::Observation::with_native_pause(drain, control),
        };
        let mut audio = Audio::start(sink, 48000.0, false, None, |_| None);
        for _ in 0..8 {
            audio.push(&vec![200; 800 * 2]);
            std::thread::sleep(std::time::Duration::from_millis(16));
        }
        assert!(audio.playing.load(Ordering::Relaxed));
        paused.store(true, Ordering::Relaxed);
        audio.pause(true);
        std::thread::sleep(std::time::Duration::from_millis(60));
        let snapshot = audio.diagnostics();
        let resume_index = chunks.lock().unwrap().len();
        let resumed_at = std::time::Instant::now();
        paused.store(false, Ordering::Relaxed);
        audio.pause(false);
        for _ in 0..8 {
            audio.push(&vec![400; 800 * 2]);
            std::thread::sleep(std::time::Duration::from_millis(16));
        }
        assert!(audio.playing.load(Ordering::Relaxed), "game audio did not resume after parking the PCM");
        let captured = chunks.lock().unwrap();
        let (accepted_at, first) = captured[resume_index..].iter().find(|(_, c)| c.iter().any(|&s| s != 0)).expect("resume produced no PCM");
        assert_eq!(&first[..2], &[0, 0], "resume must start at silence");
        assert!(first.chunks_exact(2).map(|f| f[0]).collect::<Vec<_>>().windows(2).all(|f| (f[1] as i32 - f[0] as i32).abs() <= 2), "resume introduced a sample jump instead of the existing fade-in");
        println!("resume to first faded PCM: {:.3} ms (fake sink, not physical output)", accepted_at.duration_since(resumed_at).as_secs_f64() * 1000.0);
        assert_eq!(snapshot["backend"]["alsa"]["xrun_errors"], 0, "a silent paused PCM ran dry: {snapshot}");
        assert_eq!(drains.load(Ordering::Relaxed), 1, "the pause fade must finish before the native clock stops");
        assert_eq!(audio.diagnostics()["backend"]["alsa"]["xrun_errors"], 0);
    }

    /// An exclusive PCM for the tests below: a second open while one is open is refused, as the chip refuses it (EBUSY)
    /// on BaseOS, where ALSA has no dmix. `dies_after`: the first stream's writes fail for good after that many.
    #[cfg(feature = "brick")]
    struct Exclusive {
        held: std::sync::atomic::AtomicBool,
        opens: AtomicUsize,
        rings: Mutex<Vec<Ring>>,
        sound_after_reopen: AtomicUsize,
        dies_after: usize,
    }

    #[cfg(feature = "brick")]
    mod exclusive_pcm {
        use super::*;
        pub(super) struct Pcm {
            pub(super) dev: &'static Exclusive,
            pub(super) n: usize,
            pub(super) writes: usize,
        }
        pub(super) unsafe extern "C" fn write(p: *mut c_void, samples: *const c_void, frames: c_ulong) -> c_long {
            let pcm = unsafe { &mut *p.cast::<Pcm>() };
            pcm.writes += 1;
            if pcm.n == 1 && pcm.dev.dies_after > 0 && pcm.writes > pcm.dev.dies_after {
                return -5;
            }
            let samples = unsafe { std::slice::from_raw_parts(samples.cast::<i16>(), frames as usize * 2) };
            if pcm.n >= 2 && samples.iter().any(|&s| s != 0) {
                pcm.dev.sound_after_reopen.fetch_add(1, Ordering::SeqCst);
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
            frames as c_long
        }
        pub(super) unsafe extern "C" fn recover(_: *mut c_void, err: c_int, _: c_int) -> c_int { err }
        pub(super) unsafe extern "C" fn control(_: *mut c_void) -> c_int { 0 }
        pub(super) unsafe extern "C" fn close(p: *mut c_void) -> c_int {
            let pcm = unsafe { Box::from_raw(p.cast::<Pcm>()) };
            pcm.dev.held.store(false, Ordering::SeqCst);
            0
        }
        pub(super) fn open(dev: &'static Exclusive, ring: Ring, native: bool) -> Option<Sink> {
            if dev.held.swap(true, Ordering::SeqCst) {
                return None;
            }
            let n = dev.opens.fetch_add(1, Ordering::SeqCst) + 1;
            dev.rings.lock().unwrap().push(ring);
            Some(Sink::Alsa {
                _lib: None,
                pcm: Box::into_raw(Box::new(Pcm { dev, n, writes: 0 })).cast(),
                writei: write,
                recover,
                delay: fake_delay,
                close,
                ring,
                observation: if native {
                    crate::platform::audio_backend::Observation::with_native_pause(control, control)
                } else {
                    Default::default()
                },
            })
        }
    }

    /// BaseOS, a game's stream fails for good (its recovery fails too): the writer opens a new one on the same chip. Red
    /// before: the failed stream still held the exclusive PCM, every new open was refused for the whole reopen window, and
    /// the game went on without sound.
    #[cfg(feature = "brick")]
    #[test]
    fn a_failed_exclusive_stream_is_closed_before_the_writer_opens_a_new_one() {
        static DEV: Exclusive = Exclusive {
            held: std::sync::atomic::AtomicBool::new(false),
            opens: AtomicUsize::new(0),
            rings: Mutex::new(Vec::new()),
            sound_after_reopen: AtomicUsize::new(0),
            dies_after: 6,
        };
        fn open(ring: Ring) -> Option<Sink> { exclusive_pcm::open(&DEV, ring, false) }
        let mut audio = Audio::start(open(Ring::Short).unwrap(), 48000.0, false, None, open);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
        while DEV.sound_after_reopen.load(Ordering::SeqCst) == 0 {
            assert!(std::time::Instant::now() < deadline, "no game sound after the stream failed: opens {}", DEV.opens.load(Ordering::SeqCst));
            audio.push(&vec![900i16; 800 * 2]);
            std::thread::sleep(std::time::Duration::from_millis(16));
        }
        assert_eq!(DEV.opens.load(Ordering::SeqCst), 2, "one new stream, opened once the old one was gone");
        drop(audio);
    }

    /// BaseOS, the keeper moves the game's stream to the cycle buffer on the same chip: the old buffer is closed first, so the
    /// new one opens. Red before: the new stream was opened while the old one still held the chip (EBUSY, every half second
    /// for the whole game) and the game stayed on the old buffer.
    #[cfg(feature = "brick")]
    #[test]
    fn an_exclusive_stream_changes_its_buffer_without_refusing_itself() {
        static DEV: Exclusive = Exclusive {
            held: std::sync::atomic::AtomicBool::new(false),
            opens: AtomicUsize::new(0),
            rings: Mutex::new(Vec::new()),
            sound_after_reopen: AtomicUsize::new(0),
            dies_after: 0,
        };
        fn open(ring: Ring) -> Option<Sink> { exclusive_pcm::open(&DEV, ring, true) }
        let route = Route { small: Arc::new(AtomicBool::new(false)), decided: Arc::new(AtomicBool::new(true)), bluetooth: Arc::new(AtomicBool::new(false)) };
        let mut audio = Audio::start_with(open(Ring::Short).unwrap(), 48000.0, false, None, Some(route), open);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
        while DEV.sound_after_reopen.load(Ordering::SeqCst) == 0 {
            assert!(std::time::Instant::now() < deadline, "the cycle buffer never opened: {:?}", DEV.rings.lock().unwrap());
            audio.push(&vec![900i16; 800 * 2]);
            std::thread::sleep(std::time::Duration::from_millis(16));
        }
        assert_eq!(*DEV.rings.lock().unwrap(), vec![Ring::Short, Ring::Cycle]);
        drop(audio);
    }

    /// BaseOS, the pause menu opens over a game: the game's stream gives the chip up, so the menu's own sounds open (no
    /// dmix there), and the game sounds again after the menu closed. Red before: the paused stream kept the chip and every
    /// menu sound was refused (EBUSY).
    #[cfg(feature = "brick")]
    #[test]
    fn the_pause_menu_gets_the_exclusive_chip_and_the_game_gets_it_back() {
        static DEV: Exclusive = Exclusive {
            held: std::sync::atomic::AtomicBool::new(false),
            opens: AtomicUsize::new(0),
            rings: Mutex::new(Vec::new()),
            sound_after_reopen: AtomicUsize::new(0),
            dies_after: 0,
        };
        const CHILD: &str = "POCKETUI_TEST_PAUSE_MENU_CHIP";
        if std::env::var_os(CHILD).is_none() {
            let out = std::process::Command::new(std::env::current_exe().unwrap())
                .args(["audio::tests::the_pause_menu_gets_the_exclusive_chip_and_the_game_gets_it_back", "--exact", "--nocapture"])
                .env(CHILD, "1")
                .env("POCKETUI_HOST", "baseos")
                .output()
                .unwrap();
            let stdout = String::from_utf8_lossy(&out.stdout);
            assert!(out.status.success() && stdout.contains("1 passed"), "{stdout}{}", String::from_utf8_lossy(&out.stderr));
            return;
        }
        fn open(ring: Ring) -> Option<Sink> { exclusive_pcm::open(&DEV, ring, true) }
        let mut audio = Audio::start(open(Ring::Short).unwrap(), 48000.0, false, None, open);
        for _ in 0..6 {
            audio.push(&vec![700i16; 800 * 2]);
            std::thread::sleep(std::time::Duration::from_millis(16));
        }
        audio.pause(true);
        assert!(audio.release_for_menu(true), "the stream closed for the menu");
        let menu = exclusive_pcm::open(&DEV, Ring::Short, false);
        assert!(menu.is_some(), "the pause menu's sound could not open the chip");
        drop(menu);
        audio.release_for_menu(false);
        audio.pause(false);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
        while DEV.sound_after_reopen.load(Ordering::SeqCst) == 0 {
            assert!(std::time::Instant::now() < deadline, "the game never sounded again after the menu");
            audio.push(&vec![700i16; 800 * 2]);
            std::thread::sleep(std::time::Duration::from_millis(16));
        }
        drop(audio);
    }

    /// BaseOS on a TV: the game's samples follow the volume keys and mute (the HDMI PCM has no mixer), and come back at
    /// the speaker's own level once the sound returns to the panel. Red before: the TV played every game at full level,
    /// muted or not.
    #[cfg(feature = "brick")]
    #[test]
    fn game_sound_on_the_tv_follows_volume_and_mute_and_returns_whole_to_the_panel() {
        const CHILD: &str = "POCKETUI_TEST_HDMI_GAME_GAIN";
        let Some(dir) = std::env::var_os(CHILD) else {
            let dir = crate::testutil::TestDir::new("hdmi-game-gain");
            let out = std::process::Command::new(std::env::current_exe().unwrap())
                .args(["audio::tests::game_sound_on_the_tv_follows_volume_and_mute_and_returns_whole_to_the_panel", "--exact", "--nocapture"])
                .env(CHILD, &*dir)
                .env("POCKETUI_HOST", "baseos")
                .env("BASEOS_RUN", dir.join("run"))
                .env("BASEOS_STATE", dir.join("state"))
                .output()
                .unwrap();
            let stdout = String::from_utf8_lossy(&out.stdout);
            assert!(out.status.success() && stdout.contains("1 passed"), "{stdout}{}", String::from_utf8_lossy(&out.stderr));
            return;
        };
        let dir = std::path::PathBuf::from(dir);
        let (run, state) = (dir.join("run"), dir.join("state"));
        std::fs::create_dir_all(&run).unwrap();
        std::fs::create_dir_all(&state).unwrap();
        let set = |route: &str, pct: u8, muted: bool| {
            std::fs::write(run.join("audio-route"), format!("{route}\n")).unwrap();
            std::fs::write(state.join("baseos-volume"), format!("{pct}\n")).unwrap();
            if muted { std::fs::write(state.join("baseos-muted"), "").unwrap(); } else { let _ = std::fs::remove_file(state.join("baseos-muted")); }
            std::thread::sleep(std::time::Duration::from_millis(150));
        };
        let _gain = GainTestGuard::lock();
        let (mut audio, captured) = capturing_audio_pipeline();
        let tone: Vec<i16> = (0..800).flat_map(|i| { let s = if i % 2 == 0 { 16_000 } else { -16_000 }; [s, s] }).collect();
        set("ahubhdmi", 100, false);
        let full = measure_settled_peak(&mut audio, &captured, &tone);
        assert!(full > 15_000, "100 % on the TV is the whole level: {full}");
        set("ahubhdmi", 50, false);
        let half = measure_settled_peak(&mut audio, &captured, &tone);
        assert!(half > 0 && f32::from(half) < f32::from(full) * 0.1, "50 % on the TV: {half} of {full}");
        set("ahubhdmi", 80, true);
        assert_eq!(measure_settled_peak(&mut audio, &captured, &tone), 0, "muted on the TV: true zeros");
        set("audiocodec", 50, false);
        let panel = measure_settled_peak(&mut audio, &captured, &tone);
        assert!(panel > 15_000, "back on the panel the speaker's mixer has the level: {panel}");
        drop(audio);
    }

    /// PaperPlane: headphones connect and disconnect while a game plays. The stream moves once each time, the speaker stays
    /// silent after the disconnect, and a loopback that cannot be opened leaves the game on the speaker.
    #[cfg(all(target_os = "linux", feature = "brick"))]
    #[test]
    fn game_sound_follows_paperplane_headphones_and_the_speaker_stays_silent_after_them() {
        use crate::audio_target::{active_target, AudioTarget, BtSink};
        static OPENED: Mutex<Vec<AudioTarget>> = Mutex::new(Vec::new());
        static LOOPBACK_BUSY: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
        static HEARD: AtomicUsize = AtomicUsize::new(0);
        unsafe extern "C" fn write(_: *mut c_void, samples: *const c_void, frames: c_ulong) -> c_long {
            let samples = unsafe { std::slice::from_raw_parts(samples.cast::<i16>(), frames as usize * 2) };
            HEARD.fetch_add(samples.iter().filter(|s| **s != 0).count(), Ordering::SeqCst);
            std::thread::sleep(std::time::Duration::from_millis(2));
            frames as c_long
        }
        unsafe extern "C" fn close(_: *mut c_void) -> c_int { 0 }
        fn open(ring: Ring) -> Option<Sink> {
            let mut target = active_target()?;
            if LOOPBACK_BUSY.load(Ordering::SeqCst) {
                target = AudioTarget::Codec;
            }
            OPENED.lock().unwrap().push(target.clone());
            Some(Sink::Alsa {
                _lib: None, pcm: std::ptr::NonNull::<c_void>::dangling().as_ptr(),
                writei: write, recover: fake_recover, delay: fake_delay, close,
                ring, observation: crate::platform::audio_backend::Observation::with_opened_target(target),
            })
        }
        crate::audio_target::testing::on_paperplane(|pp| {
            const LOOPBACK: AudioTarget = AudioTarget::Bluetooth(BtSink::Loopback);
            let _gain = GainTestGuard::lock();
            set_headphone_pause(true);
            let mut audio = Audio::start(open(Ring::Short).unwrap(), 48000.0, false, None, open);
            let mut play = |ms: u64| {
                let until = std::time::Instant::now() + std::time::Duration::from_millis(ms);
                while std::time::Instant::now() < until {
                    audio.push(&vec![700i16; 800 * 2]);
                    std::thread::sleep(std::time::Duration::from_millis(16));
                }
            };
            play(300);
            assert!(HEARD.load(Ordering::SeqCst) > 0);
            pp.headphones(true);
            play(1000);
            assert_eq!(*OPENED.lock().unwrap(), [AudioTarget::Codec, LOOPBACK], "one move, not one for every chunk");
            HEARD.store(0, Ordering::SeqCst);
            play(200);
            assert!(HEARD.load(Ordering::SeqCst) > 0, "the headphones play");
            assert!(pp.volume_calls(1).iter().all(|verb| verb == "jack"));

            pp.headphones(false);
            play(600);
            assert_eq!(OPENED.lock().unwrap()[2..], [AudioTarget::Codec]);
            assert!(disconnect_muted());
            HEARD.store(0, Ordering::SeqCst);
            play(300);
            assert_eq!(HEARD.load(Ordering::SeqCst), 0, "the speaker played the game after the headphones went");
            assert_eq!(pp.volume_calls(2), ["jack", "jack"]);

            set_disconnect_mute(false);
            LOOPBACK_BUSY.store(true, Ordering::SeqCst);
            pp.headphones(true);
            play(1000);
            let opened = OPENED.lock().unwrap()[3..].to_vec();
            assert!((1..=4).contains(&opened.len()) && opened.iter().all(|t| *t == AudioTarget::Codec), "{opened:?}");
            assert!(HEARD.load(Ordering::SeqCst) > 0, "the game stays audible on the speaker");
            LOOPBACK_BUSY.store(false, Ordering::SeqCst);
            play(1000);
            assert_eq!(OPENED.lock().unwrap().last(), Some(&LOOPBACK), "tried again once it was free");
        });
    }

    #[cfg(feature = "brick")]
    #[test]
    fn a_slow_brick_reopen_keeps_the_first_resumed_game_sound() {
        static SLOW: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
        unsafe extern "C" fn write(_: *mut c_void, _: *const c_void, frames: c_ulong) -> c_long {
            std::thread::sleep(std::time::Duration::from_millis(5));
            frames as c_long
        }
        unsafe extern "C" fn close(_: *mut c_void) -> c_int { 0 }
        fn sink(_: Ring) -> Option<Sink> {
            if SLOW.swap(false, Ordering::SeqCst) {
                std::thread::sleep(std::time::Duration::from_millis(150));
            }
            Some(Sink::Alsa {
                _lib: None, pcm: std::ptr::NonNull::<c_void>::dangling().as_ptr(),
                writei: write, recover: fake_recover, delay: fake_delay, close,
                ring: Ring::Short, observation: Default::default(),
            })
        }
        let mut audio = Audio::start(sink(Ring::Short).unwrap(), 48000.0, false, None, sink);
        audio.push(&vec![100; 4800 * 2]);
        for _ in 0..4 {
            std::thread::sleep(std::time::Duration::from_millis(16));
            audio.push(&vec![100; 800 * 2]);
        }
        assert!(!audio.starting, "the regression must exercise an already playing game");
        audio.pause(true);
        assert!(audio.hold(true), "the old stream closed");
        let before = audio.queue_health.dropped_frames.load(Ordering::Relaxed);
        SLOW.store(true, Ordering::SeqCst);
        audio.hold(false);
        audio.pause(false);
        for _ in 0..16 {
            audio.push(&vec![200; 800 * 2]);
            std::thread::sleep(std::time::Duration::from_millis(16));
        }
        assert!(audio.playing.load(Ordering::Relaxed), "game sound resumed on the new stream");
        audio.pause(true);
        assert_eq!(audio.queue_health.dropped_frames.load(Ordering::Relaxed), before,
            "opening the output after a wake discarded the first resumed game sound");
    }

    /// The xruns after the Brick's suspend (2026-11-08): pocket-core's paused game kept writing silence into a PCM
    /// the kernel then suspended; its first write after the wake failed twice and counted an xrun. Asleep, the stream is
    /// closed and nothing is written; awake, a new one opens and silence flows into it at once, the game still paused.
    #[cfg(feature = "brick")]
    #[test]
    fn asleep_on_the_brick_no_stream_is_open_and_waking_opens_a_new_one() {
        let wait = |what: &str, condition: &dyn Fn() -> bool| {
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
            while !condition() {
                assert!(std::time::Instant::now() < deadline, "{what}");
                std::thread::sleep(std::time::Duration::from_millis(2));
            }
        };
        let mut audio = Audio::start(hold_sink(Ring::Short).unwrap(), 48000.0, false, None, hold_sink);
        audio.push(&vec![100; 4800 * 2]);
        wait("plays", &|| audio.queue_health.state.load(Ordering::Relaxed) == 1);
        audio.pause(true);
        wait("paused", &|| audio.queue_health.state.load(Ordering::Relaxed) == 2);
        let opens = HOLD_OPENS.load(Ordering::SeqCst);
        let closed = HOLD_CLOSED.load(Ordering::SeqCst);
        assert!(audio.hold(true), "the stream is closed when hold returns");
        assert_eq!(HOLD_CLOSED.load(Ordering::SeqCst), closed + 1, "closed once");
        let writes = HOLD_WRITES.load(Ordering::SeqCst);
        std::thread::sleep(std::time::Duration::from_millis(60));
        assert_eq!(HOLD_WRITES.load(Ordering::SeqCst), writes, "nothing written while asleep");
        audio.hold(false);
        wait("a new stream", &|| HOLD_OPENS.load(Ordering::SeqCst) == opens + 1);
        wait("silence again", &|| HOLD_WRITES.load(Ordering::SeqCst) > writes + 5);
        assert_eq!(audio.queue_health.state.load(Ordering::Relaxed), 2, "still paused");
        let alsa = audio.diagnostics()["backend"]["alsa"].clone();
        assert_eq!((alsa["write_errors"].as_u64(), alsa["recover_calls"].as_u64()), (Some(0), Some(0)));
        assert_eq!(audio.diagnostics()["backend"]["write_failures"], 0);
        drop(audio);
        assert_eq!(HOLD_CLOSED.load(Ordering::SeqCst), closed + 2, "the new one closes with the game");
    }

    #[test]
    fn a_stopped_queue_does_not_claim_a_blocked_stream_has_closed() {
        use std::sync::atomic::AtomicBool;
        struct Close {
            entered: Arc<AtomicBool>,
            release: Arc<AtomicBool>,
        }
        unsafe extern "C" fn blocked_close(stream: *mut c_void) {
            // The fake stream is owned by this one close callback, just like an opened backend handle.
            let close = unsafe { Box::from_raw(stream.cast::<Close>()) };
            close.entered.store(true, Ordering::Release);
            while !close.release.load(Ordering::Acquire) {
                std::thread::sleep(std::time::Duration::from_millis(2));
            }
        }
        struct ReleaseOnDrop(Arc<AtomicBool>);
        impl Drop for ReleaseOnDrop {
            fn drop(&mut self) { self.0.store(true, Ordering::Release); }
        }
        let entered = Arc::new(AtomicBool::new(false));
        let release = Arc::new(AtomicBool::new(false));
        let _release_on_panic = ReleaseOnDrop(release.clone());
        let stream = Box::into_raw(Box::new(Close { entered: entered.clone(), release: release.clone() })).cast();
        let sink = Sink::Pulse { _lib: None, stream, write: paced_write, latency: fake_latency, free: blocked_close, observation: Default::default() };
        let audio = Audio::start(sink, 48000.0, false, None, |_| None);
        audio.stop.store(true, Ordering::Relaxed);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
        while !entered.load(Ordering::Acquire) {
            assert!(std::time::Instant::now() < deadline, "stream did not enter close");
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        let closing = audio.diagnostics();
        assert_eq!(closing["queue"]["state"], "stopped");
        assert_eq!(closing["writer_finished"], false, "queue stop is not a closed stream");
        // Lose the notification channel before the sink drops. Drop returns immediately, but the
        // short wait is no evidence that the writer finished.
        let mut audio = audio;
        audio.ended = std::sync::mpsc::channel().1;
        let finished = audio.writer_finished.clone();
        assert!(!audio.close(), "the device is still held by the writer");
        release.store(true, Ordering::Release);
        while !finished.load(Ordering::Acquire) {
            assert!(std::time::Instant::now() < deadline, "stream did not finish close");
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        assert!(Audio::start(paced_sink(), 48000.0, false, None, |_| None).close());
    }

    /// The writer thread kept its stream and ran on after `Audio` was dropped, waiting forever for the prefill
    /// or writing silence. It ends now, and the stream is closed, by the time the drop returns.
    #[test]
    #[ignore = "timing tier: scripts/test-timing.sh (serial)"]
    fn timing_dropping_audio_ends_its_writer_and_closes_the_stream() {
        // Dropped before a single sample came (the core never started).
        let before = WORKER_FREED.load(Ordering::SeqCst);
        let audio = Audio::start(paced_sink(), 32768.0, false, None, |_| None);
        std::thread::sleep(std::time::Duration::from_millis(20));
        assert_eq!(WORKER_FREED.load(Ordering::SeqCst), before, "open while the audio lives");
        drop(audio);
        assert_eq!(WORKER_FREED.load(Ordering::SeqCst), before + 1, "closed by the time the drop returns");
        // Dropped while playing.
        let mut audio = Audio::start(paced_sink(), 48000.0, false, None, |_| None);
        audio.push(&vec![100i16; 48000 / 10 * 2]);
        std::thread::sleep(std::time::Duration::from_millis(30));
        drop(audio);
        assert_eq!(WORKER_FREED.load(Ordering::SeqCst), before + 2);
    }

    static REOPENED_WRITES: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    unsafe extern "C" fn failing_write(_: *mut c_void, _: *const c_void, _: usize, _: *mut c_int) -> c_int {
        -1
    }
    unsafe extern "C" fn counted_write(_: *mut c_void, _: *const c_void, _: usize, _: *mut c_int) -> c_int {
        REOPENED_WRITES.fetch_add(1, Ordering::SeqCst);
        std::thread::sleep(std::time::Duration::from_millis(1));
        0
    }
    fn reopen_counted(_: Ring) -> Option<Sink> {
        Some(Sink::Pulse { _lib: None, stream: std::ptr::NonNull::<c_void>::dangling().as_ptr(), write: counted_write, latency: fake_latency, free: fake_free, observation: Default::default() })
    }

    static SAVE_PCM_ACCEPTED: AtomicUsize = AtomicUsize::new(0);
    static SAVE_PCM_FAILED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    unsafe extern "C" fn save_pcm_write(_: *mut c_void, data: *const c_void, bytes: usize, _: *mut c_int) -> c_int {
        let pcm = unsafe { std::slice::from_raw_parts(data as *const i16, bytes / 2) };
        std::thread::sleep(std::time::Duration::from_millis(5));
        if pcm.iter().any(|s| *s != 0) {
            let frames = pcm.len() / 2;
            if !SAVE_PCM_FAILED.swap(true, Ordering::SeqCst) {
                SAVE_PCM_ACCEPTED.fetch_add(frames / 2, Ordering::SeqCst);
                return -1; // A backend may have accepted a prefix before its write failed.
            }
            SAVE_PCM_ACCEPTED.fetch_add(frames, Ordering::SeqCst);
        }
        0
    }
    fn save_pcm_sink(_: Ring) -> Option<Sink> {
        Some(Sink::Pulse { _lib: None, stream: std::ptr::NonNull::<c_void>::dangling().as_ptr(),
            write: save_pcm_write, latency: fake_latency, free: fake_free, observation: Default::default() })
    }

    #[test]
    #[ignore = "known failure: reopen loses the failed PCM tail; audio behavior needs separate measured review"]
    fn save_safety_audio_reopen_keeps_unaccepted_pcm() {
        SAVE_PCM_ACCEPTED.store(0, Ordering::SeqCst);
        SAVE_PCM_FAILED.store(false, Ordering::SeqCst);
        let audio = Audio::start(save_pcm_sink(Ring::Short).unwrap(), 48000.0, false, None, save_pcm_sink);
        audio.queue.lock().unwrap().extend(std::iter::repeat_n(12000, 4096 * 2));
        let until = std::time::Instant::now() + crate::testutil::timeout(std::time::Duration::from_secs(3));
        while (!audio.queue.lock().unwrap().is_empty() || SAVE_PCM_ACCEPTED.load(Ordering::SeqCst) == 0)
            && std::time::Instant::now() < until {
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        // Let the final popped block reach the backend before close.
        while SAVE_PCM_ACCEPTED.load(Ordering::SeqCst) < 3968 && std::time::Instant::now() < until {
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        drop(audio);
        assert_eq!(SAVE_PCM_ACCEPTED.load(Ordering::SeqCst), 4096, "reopen must not discard an unaccepted tail");
    }

    #[cfg(feature = "brick")]
    static BT_REOPENS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    #[cfg(feature = "brick")]
    fn bt_sink() -> Sink {
        Sink::Pulse { _lib: None, stream: std::ptr::NonNull::<c_void>::dangling().as_ptr(), write: paced_write, latency: fake_latency, free: fake_free, observation: Default::default() }
    }
    #[cfg(feature = "brick")]
    fn reopen_bt(_: Ring) -> Option<Sink> {
        BT_REOPENS.fetch_add(1, Ordering::SeqCst);
        Some(bt_sink())
    }

    /// The Brick has no PipeWire to move a stream: when its headphones connect or go (`audio_route::brick_route`), the game's
    /// stream is opened again, so ALSA's "pipewire" name is read afresh and the sound follows; nothing reopens without a change.
    #[cfg(feature = "brick")]
    #[test]
    fn the_brick_opens_the_game_stream_again_when_headphones_come_and_go() {
        let _guard = GainTestGuard::lock();
        let bluetooth = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let flags = Route { small: Arc::new(false.into()), decided: Arc::new(true.into()), bluetooth: bluetooth.clone() };
        let mut audio = Audio::start_with(bt_sink(), 48000.0, false, None, Some(flags), reopen_bt);
        let wait = |n: usize| {
            let t0 = std::time::Instant::now();
            while BT_REOPENS.load(Ordering::SeqCst) < n && t0.elapsed() < std::time::Duration::from_secs(3) {
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
            BT_REOPENS.load(Ordering::SeqCst)
        };
        for _ in 0..10 {
            audio.push(&vec![100i16; 4800 * 2]);
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        assert_eq!(BT_REOPENS.load(Ordering::SeqCst), 0, "the speaker as it was: nothing opened again");
        bluetooth.store(true, Ordering::Relaxed);
        audio.push(&vec![100i16; 4800 * 2]);
        assert_eq!(wait(1), 1, "headphones connected: one new stream");
        // The new stream reports to the same counters (audio stats): without that every Brick game read 0 frames written.
        let written = |a: &Audio| a.diagnostics()["backend"]["write_frames"].as_u64().unwrap_or(0);
        let before = written(&audio);
        let t0 = std::time::Instant::now();
        while written(&audio) <= before && t0.elapsed() < std::time::Duration::from_secs(3) {
            audio.push(&vec![100i16; 4800 * 2]);
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        assert!(written(&audio) > before, "the headphones' stream is counted: {}", audio.diagnostics()["backend"]);
        bluetooth.store(false, Ordering::Relaxed);
        audio.push(&vec![100i16; 4800 * 2]);
        assert_eq!(wait(2), 2, "headphones gone: back to the speaker with one more");
        assert!(disconnect_muted(), "Brick Bluetooth disconnect must latch disconnect mute before speaker playback");
        drop(audio);
    }

    /// Instant on: a stream that fails (the sound server restarted around a deep sleep) is replaced by a new one, and
    /// the game goes on with sound instead of without it until it is started again.
    #[test]
    #[ignore = "timing tier: scripts/test-timing.sh (serial)"]
    fn timing_a_failed_stream_is_opened_again() {
        let broken = Sink::Pulse { _lib: None, stream: std::ptr::NonNull::<c_void>::dangling().as_ptr(), write: failing_write, latency: fake_latency, free: fake_free, observation: Default::default() };
        let mut audio = Audio::start(broken, 48000.0, false, None, reopen_counted);
        audio.push(&vec![100i16; 48000 / 10 * 2]);
        let t0 = std::time::Instant::now();
        while REOPENED_WRITES.load(Ordering::SeqCst) == 0 && t0.elapsed() < crate::testutil::timeout(std::time::Duration::from_secs(2)) {
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert!(REOPENED_WRITES.load(Ordering::SeqCst) > 0, "the new stream plays");
        drop(audio);
    }

    /// The queue as the rate control sees it: one core frame pushed per 60 Hz refresh (a GBA's 65536 Hz at 59.73 fps,
    /// fed at the display's rate), and the graph taking `quantum` frames at once every cycle, its clock `skew` off the
    /// display's. The writer starts with `start` (of the target) queued. Returns the wobble after the first minute
    /// (settled; rms and max cents from the mean), the furthest the pitch went from the core's own from the start, and
    /// the lowest fill.
    fn simulate(quantum: usize, target: usize, skew: f64, start: f64) -> (f64, f64, f64, usize) {
        let mut rc = RateControl::default();
        let in_ratio = 65536.0 * 60.0 / 59.7275 / OUT_RATE as f64;
        let per_push = 65536.0 / 59.7275;
        let (push_every, cycle_every) = (1.0 / 60.0, quantum as f64 / OUT_RATE as f64 * (1.0 + skew));
        let (mut fill, mut next_push, mut next_cycle, mut lowest) = (target as f64 * start, 0.0, 0.0, usize::MAX);
        let (mut steps, mut furthest) = (Vec::new(), 0.0f64);
        while next_push < 180.0 {
            if next_push <= next_cycle {
                let step = rc.step(in_ratio, fill as usize, target, per_push / in_ratio, true);
                fill += per_push / step;
                furthest = furthest.max((1200.0 * (step / in_ratio).log2()).abs());
                if next_push > 60.0 {
                    steps.push(step);
                }
                next_push += push_every;
            } else {
                fill -= quantum as f64;
                lowest = lowest.min(fill.max(0.0) as usize);
                next_cycle += cycle_every;
            }
        }
        let mean = steps.iter().sum::<f64>() / steps.len() as f64;
        let cents: Vec<f64> = steps.iter().map(|s| 1200.0 * (s / mean).log2()).collect();
        let rms = (cents.iter().map(|c| c * c).sum::<f64>() / cents.len() as f64).sqrt();
        (rms, cents.iter().fold(0.0f64, |m, c| m.max(c.abs())), furthest, lowest)
    }

    /// The pitch wobble heard as distortion on Bluetooth: the fill saws by a whole graph cycle against the 60 Hz
    /// pushes, and steering on each raw reading moved the pitch by up to ±8 cents (scripts/audio-bench). The averaged
    /// fill keeps it far below what can be heard (0.04 cents rms; each raw reading gave 0.66 rms and 1.3 max here, at 256),
    /// also with the graph's clock 0.3 % off, and the queue never runs dry.
    #[test]
    fn the_rate_control_holds_the_pitch_steady() {
        let short = OUT_RATE as usize * TARGET_MS / 1000;
        let cycle = OUT_RATE as usize * CYCLE_TARGET_MS / 1000;
        // Clocks ±0.3 % apart when started at the target, ±0.1 % when started 30 % below it (a stream just linked on
        // Bluetooth, seen in the bench): far more than crystals differ by (±0.01 %; pocket-core measures the display's
        // period). At 2048 (not a quantum ROCKNIX runs) a graph that much faster would empty the 48 ms queue.
        let cases = [(256, short), (1024, cycle), (2048, cycle)];
        let runs = [(0.0, 1.0), (0.003, 1.0), (-0.003, 1.0), (0.0, 0.7), (0.001, 0.7), (-0.001, 0.7)];
        for (quantum, target) in cases {
            for (skew, start) in runs {
                // 2048 only as it starts: its cycle is most of the 48 ms queue, so a start 30 % low or a fast clock
                // leaves it too little.
                if quantum == 2048 && (skew != 0.0 || start < 1.0) {
                    continue;
                }
                let (rms, max, furthest, lowest) = simulate(quantum, target, skew, start);
                assert!(rms < 0.2 && max < 0.5, "quantum {quantum}, skew {skew}: wobble {rms:.3} cents rms, {max:.3} max");
                // With the clocks in step the pitch stays within a cent of the core's from the first sample on: the
                // queue's start is taken as it is and brought to the target slowly (`REFERENCE_SLEW`). Before
                // 2026-10-28 it glided 8 cents each way after every start.
                // At 2048 (not a quantum ROCKNIX runs) the average hasn't quite settled after `WARM_S`: 1.35 cents.
                let limit = if quantum > 1024 { 1.5 } else { 1.0 };
                assert!(skew != 0.0 || furthest < limit, "quantum {quantum}, start {start}: {furthest:.2} cents from the core's pitch");
                assert!(lowest > 0, "quantum {quantum}, skew {skew}: the queue ran dry");
            }
        }
    }

    /// A panel whose real swap period is slower than reported (59.52 Hz / 16.80 ms reported as 60.00 Hz, -0.80 %)
    /// exceeds the ±0.5 % proportional ceiling. The slow drift trim must absorb the steady mismatch for both
    /// Gambatte (59.7275 fps, 32768 Hz) and SNES (60.099 fps, 32040 Hz) with zero steady-state underruns, hold the
    /// queue stably near target (including across a pause/resume), and leave exact 60.00 Hz panels undisturbed.
    #[test]
    fn off_rate_59_52_hz_panel_stays_underrun_free_for_gb_and_snes() {
        fn run_session(core_fps: f64, sample_rate: f64, real_hz: f64, reported_hz: f64, target: usize, quantum: usize, with_pause: bool) -> (u64, u64, usize, usize, f64) {
            let mut rc = RateControl::default();
            let mut resampler = crate::resample::Resampler::new(true);
            let in_rate = sample_rate * crate::core_pacing::audio_skew(core_fps, reported_hz);
            let ratio = in_rate / OUT_RATE as f64;
            resampler.prepare(ratio);
            let health = QueueHealth::default();
            let delivery = delivery_frames(core_fps, reported_hz);
            let restart = restart_frames(target, delivery);
            let mut queue = VecDeque::from(vec![1000i16; restart * 2]);
            let mut out = Vec::new();
            let push_every = 1.0 / real_hz;
            let cycle_every = quantum as f64 / OUT_RATE as f64;
            let (mut next_push, mut next_cycle) = (0.0f64, 0.0f64);
            let (mut source_frame, mut total_in) = (0usize, 0usize);
            let (mut total_ur, mut steady_ur) = (0u64, 0u64);
            let mut min_steady = usize::MAX;
            let mut last_before_push = target;
            let mut steps_late = Vec::new();
            let mut playing = true;
            let mut was_paused = false;
            let is_paused = |t: f64| with_pause && (30.0..32.0).contains(&t);
            while next_push < 60.0 {
                if next_push <= next_cycle {
                    let paused = is_paused(next_push);
                    if paused {
                        if !was_paused && queue.len() >= CHUNK_FRAMES * 2 {
                            queue.drain(..CHUNK_FRAMES * 2);
                        }
                        was_paused = true;
                        playing = false;
                        let _ = rc.step(ratio, queue.len() / 2, target, 0.0, false);
                    } else {
                        was_paused = false;
                        let end = ((source_frame + 1) as f64 * sample_rate / core_fps).floor() as usize;
                        let count = end - total_in;
                        total_in = end;
                        source_frame += 1;
                        let input: Vec<i16> = (0..count).flat_map(|i| {
                            let s = 2000 + ((total_in + i) % 1000) as i16;
                            [s, -s]
                        }).collect();
                        last_before_push = queue.len() / 2;
                        let step = rc.step(ratio, last_before_push, target, count as f64 / ratio, playing);
                        out.clear();
                        resampler.process(&input, step, &mut out);
                        if health.enqueue(&mut queue, &out, target, restart) > 0 {
                            rc.fill = Some(target as f64);
                            rc.fill_slow = Some(target as f64);
                        }
                        if !playing && queue.len() / 2 >= restart {
                            playing = true;
                        }
                        if next_push >= 45.0 {
                            steps_late.push(step);
                        }
                    }
                    next_push += push_every;
                } else {
                    if !is_paused(next_cycle) && playing {
                        let mut left = quantum;
                        while left > 0 {
                            let n = left.min(CHUNK_FRAMES);
                            let mut chunk = vec![0i16; n * 2];
                            if health.playing_chunk(&mut queue, &mut chunk) > 0 {
                                total_ur += 1;
                                if next_cycle >= 10.0 {
                                    steady_ur += 1;
                                }
                            }
                            left -= n;
                        }
                        if next_cycle >= 10.0 {
                            min_steady = min_steady.min(queue.len() / 2);
                        }
                    }
                    next_cycle += cycle_every;
                }
            }
            let mean = steps_late.iter().sum::<f64>() / steps_late.len() as f64;
            let rms = (steps_late.iter().map(|s| {
                let c = 1200.0 * (s / mean).log2();
                c * c
            }).sum::<f64>() / steps_late.len() as f64).sqrt();
            (total_ur, steady_ur, min_steady, last_before_push, rms)
        }

        let short = OUT_RATE as usize * TARGET_MS / 1000;
        let cycle = OUT_RATE as usize * CYCLE_TARGET_MS / 1000;
        for (name, core_fps, sample_rate) in [("Gambatte", 59.7275, 32768.0), ("SNES", 60.099, 32040.0)] {
            for (target, quantum) in [(short, 256), (cycle, 768)] {
                let (total_ur, steady_ur, min_steady, end_fill, rms) =
                    run_session(core_fps, sample_rate, 1000.0 / 16.80, 60.0, target, quantum, false);
                assert_eq!(steady_ur, 0, "{name} on 59.52 Hz (target={target}, q={quantum}): steady underruns={steady_ur} (total={total_ur})");
                assert!(min_steady > 0, "{name} on 59.52 Hz (target={target}, q={quantum}): queue hit zero in steady state");
                assert!(end_fill >= target / 2 && end_fill <= target * 3 / 2,
                    "{name} on 59.52 Hz (target={target}, q={quantum}): steady before-push fill {end_fill} drifted far from target {target}");
                assert!(rms < 0.5, "{name} on 59.52 Hz (target={target}, q={quantum}): late pitch wobble {rms:.3} cents rms");
                // Mid-session pause/resume preserves learned drift with zero steady underruns.
                let (p_total, p_steady, p_min, _, p_rms) =
                    run_session(core_fps, sample_rate, 1000.0 / 16.80, 60.0, target, quantum, true);
                assert_eq!(p_steady, 0, "{name} pause/resume on 59.52 Hz (target={target}, q={quantum}): steady={p_steady} total={p_total}");
                assert!(p_min > 0 && p_rms < 0.5, "{name} pause/resume on 59.52 Hz: min={p_min} rms={p_rms:.3}");
            }
            // Exact 60.00 Hz panel stays free of underruns and wobble.
            let (total_ur, steady_ur, min_steady, end_fill, rms) =
                run_session(core_fps, sample_rate, 60.0, 60.0, short, 256, false);
            assert_eq!((total_ur, steady_ur), (0, 0), "{name} on 60.00 Hz had underruns");
            assert!(min_steady >= short / 2 && end_fill >= short / 2 && end_fill <= short * 3 / 2 && rms < 0.1,
                "{name} on 60.00 Hz: min={min_steady} end={end_fill} rms={rms:.3}");
        }
    }

    /// Drift trim must stay untouched during pause/resume warmup, CPU drops (`steady = false`), and
    /// exact-clock runs, while preserving learned drift across pauses and resetting when input rate changes.
    #[test]
    fn rate_control_drift_respects_cpu_drops_pauses_and_rate_changes() {
        let ratio = 32768.0 / OUT_RATE as f64;
        let target = OUT_RATE as usize * TARGET_MS / 1000;
        let mut rc = RateControl::default();
        // Warm up at target on a steady clock.
        for _ in 0..90 {
            let _ = rc.step_with(ratio, target, target, 800.0, true, true);
        }
        assert_eq!(rc.drift, 0.0, "exact clock must leave drift at zero");
        // Sustained CPU drop drains queue to zero with steady=false: drift must not wind up.
        for _ in 0..300 {
            let step = rc.step_with(ratio, 0, target, 800.0, true, false);
            assert!(step >= ratio * (1.0 - MAX_SKEW - 1e-12), "proportional ceiling must hold during CPU drop");
        }
        assert_eq!(rc.drift, 0.0, "CPU drops must not wind up slow drift trim");
        // Steady starvation (off-rate panel) adapts drift slowly and clamps within MAX_DRIFT.
        for _ in 0..2000 {
            let _ = rc.step_with(ratio, 0, target, 800.0, true, true);
        }
        assert!(rc.drift > 0.005 && rc.drift <= MAX_DRIFT, "expected clamped positive drift, got {}", rc.drift);
        let learned = rc.drift;
        // Pause resets transient averages but preserves learned physical clock drift.
        let paused_step = rc.step_with(ratio, 0, target, 0.0, false, true);
        assert_eq!(rc.drift, learned, "pause must preserve learned physical drift");
        assert!((paused_step - ratio * (1.0 - learned)).abs() < 1e-12);
        // Resetting input rate clears drift for the new timing regime.
        rc.reset_drift();
        assert_eq!(rc.drift, 0.0);
    }

    /// A single frame drop that drains a 48 ms queue to empty on an exact 60.00 Hz panel must not wind up
    /// a false steady-state drift trim (`|drift| < 0.05 %`) while proportional skew refills the queue,
    /// whereas a real 59.52 Hz panel that suffers the same drop still converges to zero steady underruns.
    #[test]
    fn single_48_ms_frame_drop_does_not_build_false_drift_while_59_52_hz_still_converges() {
        fn simulate(real_hz: f64, quantum: usize, drop_at_s: f64) -> (f64, f64, u64, usize) {
            let core_fps = 59.7275;
            let sample_rate = 32768.0;
            let reported_hz = 60.0;
            let target = OUT_RATE as usize * CYCLE_TARGET_MS / 1000;
            let delivery = delivery_frames(core_fps, reported_hz);
            let restart = restart_frames(target, delivery);
            let mut rc = RateControl::default();
            let mut resampler = crate::resample::Resampler::new(true);
            let in_rate = sample_rate * crate::core_pacing::audio_skew(core_fps, reported_hz);
            let ratio = in_rate / OUT_RATE as f64;
            resampler.prepare(ratio);
            let health = QueueHealth::default();
            let mut queue = VecDeque::from(vec![1000i16; restart * 2]);
            let mut out = Vec::new();
            let push_every = 1.0 / real_hz;
            let cycle_every = quantum as f64 / OUT_RATE as f64;
            let (mut next_push, mut next_cycle) = (0.0f64, 0.0f64);
            let (mut source_frame, mut total_in) = (0usize, 0usize);
            let mut dropped_once = false;
            let mut max_abs_drift = 0.0f64;
            let mut late_underruns = 0u64;
            let mut last_before_push = target;
            while next_push < 45.0 {
                if next_push <= next_cycle {
                    let is_drop = !dropped_once && next_push >= drop_at_s;
                    if is_drop {
                        dropped_once = true;
                        // Simulate a single ~50 ms core/GPU stall emptying the 48 ms queue before this push.
                        queue.clear();
                    }
                    let end = ((source_frame + 1) as f64 * sample_rate / core_fps).floor() as usize;
                    let count = end - total_in;
                    total_in = end;
                    source_frame += 1;
                    let input: Vec<i16> = (0..count).flat_map(|i| {
                        let s = 2000 + ((total_in + i) % 1000) as i16;
                        [s, -s]
                    }).collect();
                    last_before_push = queue.len() / 2;
                    let step = rc.step_with(ratio, last_before_push, target, count as f64 / ratio, true, !is_drop);
                    max_abs_drift = max_abs_drift.max(rc.drift.abs());
                    out.clear();
                    resampler.process(&input, step, &mut out);
                    if health.enqueue(&mut queue, &out, target, restart) > 0 {
                        rc.fill = Some(target as f64);
                        rc.fill_slow = Some(target as f64);
                    }
                    next_push += push_every;
                } else {
                    let mut left = quantum;
                    while left > 0 {
                        let n = left.min(CHUNK_FRAMES);
                        let mut chunk = vec![0i16; n * 2];
                        if health.playing_chunk(&mut queue, &mut chunk) > 0 && next_cycle >= drop_at_s + 12.0 {
                            late_underruns += 1;
                        }
                        left -= n;
                    }
                    next_cycle += cycle_every;
                }
            }
            (rc.drift, max_abs_drift, late_underruns, last_before_push)
        }

        let target = OUT_RATE as usize * CYCLE_TARGET_MS / 1000;
        // Exact 60.00 Hz panel across both 256-frame and 768-frame cycles and multiple drop phases:
        // a single emptied 48 ms buffer must never wind up a false trim (>= 0.05 %).
        for (quantum, drop_at) in [(768, 5.0), (768, 5.006), (768, 5.012), (256, 5.0)] {
            let (end_drift, peak_drift, late_ur, end_fill) = simulate(60.0, quantum, drop_at);
            assert!(
                peak_drift < 0.0005 && end_drift.abs() < 0.0005,
                "exact 60 Hz after 48 ms drop (q={quantum}, t={drop_at}): false drift peak={:.4}% end={:.4}%",
                peak_drift * 100.0,
                end_drift * 100.0
            );
            assert_eq!(late_ur, 0, "exact 60 Hz after 48 ms drop had late underruns");
            assert!(
                end_fill >= target * 2 / 3 && end_fill <= target * 4 / 3,
                "exact 60 Hz queue did not recover cleanly to target {target}: got {end_fill}"
            );
        }

        // Real 59.52 Hz panel suffering a 48 ms drop early in playback still converges to 0 steady underruns.
        let (end_drift, _, late_ur, end_fill) = simulate(1000.0 / 16.80, 768, 3.0);
        assert_eq!(late_ur, 0, "59.52 Hz panel after 48 ms drop must still reach 0 steady underruns");
        assert!(end_drift > 0.005, "59.52 Hz panel must still learn real drift, got {:.4}%", end_drift * 100.0);
        assert!(end_fill >= target / 2 && end_fill <= target * 3 / 2, "59.52 Hz queue fill {end_fill} off target {target}");
    }

    /// PAL 50 Hz on a 60 Hz panel runs 10 planned `due == 0` idle refreshes per second. Those idle
    /// refreshes must NOT trip `set_steady_pacing(false)` / lock `drift_holdoff` every 100 ms; with a
    /// slight clock mismatch drift trim must converge cleanly, while a real drop still arms holdoff.
    #[test]
    fn pal_50_hz_planned_idle_ticks_keep_drift_active_while_real_drops_arm_holdoff() {
        use crate::core_pacing::Pacer;
        use std::time::{Duration, Instant};

        fn simulate_pal(real_panel_hz: f64, inject_drop_at_s: Option<f64>) -> (f64, f64, bool, u64, usize, u32) {
            let core_fps = 50.0;
            let reported_hz = 60.0;
            let sample_rate = 48_000.0;
            let target = cadence_target_frames(core_fps, reported_hz).max(OUT_RATE as usize * CYCLE_TARGET_MS / 1000);
            let delivery = delivery_frames(core_fps, reported_hz);
            let restart = restart_frames(target, delivery);
            let mut pacer = Pacer::new(core_fps, reported_hz);
            let mut rc = RateControl::default();
            let mut resampler = crate::resample::Resampler::new(true);
            let in_rate = sample_rate * crate::core_pacing::audio_skew(core_fps, reported_hz);
            let ratio = in_rate / OUT_RATE as f64;
            resampler.prepare(ratio);
            let health = QueueHealth::default();
            let mut queue = VecDeque::from(vec![1000i16; restart * 2]);
            let mut out = Vec::new();
            let t0 = Instant::now();
            let refresh_every = 1.0 / real_panel_hz;
            let cycle_every = 512.0 / OUT_RATE as f64;
            let (mut next_refresh, mut next_cycle) = (0.0f64, 0.0f64);
            let (mut source_frame, mut total_in) = (0usize, 0usize);
            let mut planned_idles = 0u32;
            let mut dropped_once = false;
            let mut holdoff_armed_on_drop = false;
            let mut max_abs_drift = 0.0f64;
            let mut late_underruns = 0u64;
            let mut last_before_push = target;
            while next_refresh < 45.0 {
                if next_refresh <= next_cycle {
                    let is_drop = inject_drop_at_s.is_some_and(|at| !dropped_once && next_refresh >= at);
                    if is_drop {
                        dropped_once = true;
                        // Simulate a ~50 ms stall skipping 3 display refreshes and draining the queue.
                        next_refresh += 3.0 * refresh_every;
                        queue.clear();
                    }
                    let due = pacer.due(t0 + Duration::from_secs_f64(next_refresh));
                    let ran = due;
                    if due == 0 {
                        planned_idles += 1;
                    }
                    let core_time = if ran > 0 { Duration::from_millis(5) } else { Duration::ZERO };
                    let elapsed = if ran > 0 { Duration::from_millis(7) } else { Duration::from_millis(1) };
                    let steady = pacer.steady_pacing(due, ran, core_time, elapsed);
                    let mut input = Vec::new();
                    for _ in 0..ran {
                        let end = ((source_frame + 1) as f64 * sample_rate / core_fps).floor() as usize;
                        let count = end - total_in;
                        total_in = end;
                        source_frame += 1;
                        input.extend((0..count).flat_map(|i| {
                            let s = 2000 + ((total_in + i) % 1000) as i16;
                            [s, -s]
                        }));
                    }
                    last_before_push = queue.len() / 2;
                    let pushed = (input.len() / 2) as f64 / ratio;
                    let step = rc.step_with(ratio, last_before_push, target, pushed, true, steady);
                    if is_drop && !steady && rc.recovering && (rc.drift_holdoff - DRIFT_HOLDOFF_S).abs() < 1e-6 {
                        holdoff_armed_on_drop = true;
                    }
                    max_abs_drift = max_abs_drift.max(rc.drift.abs());
                    out.clear();
                    resampler.process(&input, step, &mut out);
                    if health.enqueue(&mut queue, &out, target, restart) > 0 {
                        rc.fill = Some(target as f64);
                        rc.fill_slow = Some(target as f64);
                    }
                    next_refresh += refresh_every;
                } else {
                    let mut left = 512usize;
                    while left > 0 {
                        let n = left.min(CHUNK_FRAMES);
                        let mut chunk = vec![0i16; n * 2];
                        if health.playing_chunk(&mut queue, &mut chunk) > 0 && next_cycle >= 20.0 {
                            late_underruns += 1;
                        }
                        left -= n;
                    }
                    next_cycle += cycle_every;
                }
            }
            (rc.drift, max_abs_drift, holdoff_armed_on_drop, late_underruns, last_before_push, planned_idles)
        }

        let target = cadence_target_frames(50.0, 60.0).max(OUT_RATE as usize * CYCLE_TARGET_MS / 1000);

        // 1. Slight clock deviation (~0.5 % slow panel at 59.70 Hz): planned idle ticks (~10/s) must NOT
        //    keep holdoff locked; drift trim converges cleanly with zero late underruns.
        let (end_drift, _, _, late_ur, end_fill, idles) = simulate_pal(59.70, None);
        assert!(idles >= 400, "expected ~10 planned idle ticks per second over 45 s, got {idles}");
        assert_eq!(late_ur, 0, "PAL 50 Hz on 59.70 Hz panel had late underruns");
        assert!(
            end_drift > 0.003 && end_drift <= MAX_DRIFT,
            "PAL 50 Hz drift trim must converge instead of staying locked at 0 (got {:.4}%)",
            end_drift * 100.0
        );
        assert!(
            end_fill >= target / 2 && end_fill <= target * 3 / 2,
            "PAL 50 Hz steady fill {end_fill} drifted far from target {target}"
        );

        // 2. Real drop on exact 60.00 Hz PAL playback still arms holdoff and prevents false drift.
        let (drop_drift, peak_drift, holdoff_armed, drop_late_ur, _, _) = simulate_pal(60.0, Some(5.0));
        assert!(holdoff_armed, "a real missed refresh on PAL must still arm drift holdoff");
        assert!(
            peak_drift < 0.0005 && drop_drift.abs() < 0.0005,
            "real drop on exact PAL clock built false drift: peak={:.4}% end={:.4}%",
            peak_drift * 100.0,
            drop_drift * 100.0
        );
        assert_eq!(drop_late_ur, 0);
    }

    /// Simulates ROCKNIX H700 after an HDMI disconnect kills `pipewire-pulse`: the first ALSA open fails,
    /// throttled recovery restarts `pipewire-pulse.service`, the retry opens cleanly, and a repeat failure
    /// inside the cooldown window does not spam restarts.
    #[cfg(target_os = "linux")]
    #[test]
    fn dead_pipewire_alsa_open_error_recovers_and_opens_on_retry() {
        use crate::audio_route::{
            RecoveryGate, ServiceControl, UnitState, PW_CHECK_COOLDOWN, PW_MAX_CONSECUTIVE_RESTARTS,
            PW_RESTART_COOLDOWN,
        };
        use std::cell::Cell;
        use std::sync::atomic::AtomicBool;
        use std::time::Duration;

        struct FakeSystemd {
            pulse_dead: Cell<bool>,
            restarts: Cell<usize>,
        }
        impl ServiceControl for FakeSystemd {
            fn unit_state(&self, unit: &str, _: Duration, _: Option<&AtomicBool>) -> UnitState {
                match unit {
                    "pipewire.service" | "wireplumber.service" => UnitState::LoadedActive,
                    "pipewire-pulse.service" => {
                        if self.pulse_dead.get() { UnitState::LoadedDead } else { UnitState::LoadedActive }
                    }
                    _ => UnitState::NotPresent,
                }
            }
            fn restart(&self, unit: &str, _: Duration, _: Option<&AtomicBool>) -> bool {
                if unit == "pipewire-pulse.service" {
                    self.restarts.set(self.restarts.get() + 1);
                    self.pulse_dead.set(false);
                    true
                } else {
                    false
                }
            }
        }

        let dir = crate::testutil::TestDir::new("audio-open-recover");
        let ctl = FakeSystemd { pulse_dead: Cell::new(true), restarts: Cell::new(0) };
        let gate = RecoveryGate::new(
            dir.join("pw.state"),
            PW_CHECK_COOLDOWN,
            PW_RESTART_COOLDOWN,
            PW_MAX_CONSECUTIVE_RESTARTS,
        );
        let t0_ms = 50_000u64;
        let open_attempts = Cell::new(0usize);
        let healthy_marks = Cell::new(0usize);
        let opened = open_with_recovery(
            Ring::Cycle,
            |ring| {
                open_attempts.set(open_attempts.get() + 1);
                // First open fails with ALSA EIO while pipewire-pulse is dead; also simulate one brief
                // socket-bind retry after restart before opening cleanly.
                if ctl.pulse_dead.get() || open_attempts.get() < 3 {
                    None
                } else {
                    Some(ring)
                }
            },
            |budget, stop| gate.recover_at(&ctl, t0_ms, "alsa open EIO", budget, stop),
            |_| {
                healthy_marks.set(healthy_marks.get() + 1);
                gate.note_healthy();
            },
            OPEN_RECOVERY_BUDGET,
            OPEN_RECOVERY_SYSTEMD_BUDGET,
            Duration::ZERO,
            None,
        );
        assert_eq!(opened, Some(Ring::Cycle), "retry after PipeWire recovery must open the stream");
        assert_eq!(ctl.restarts.get(), 1, "dead pipewire-pulse must be restarted once");
        assert_eq!(open_attempts.get(), 3, "initial failure + socket bind retry + successful open");
        assert_eq!(healthy_marks.get(), 1, "successful open must mark PipeWire healthy");

        // Second crash within cooldown must not spam restarts.
        ctl.pulse_dead.set(true);
        let second = open_with_recovery(
            Ring::Cycle,
            |_| if ctl.pulse_dead.get() { None } else { Some(Ring::Cycle) },
            |budget, stop| gate.recover_at(&ctl, t0_ms + 2_000, "alsa open EIO again", budget, stop),
            |_| gate.note_healthy(),
            OPEN_RECOVERY_BUDGET,
            OPEN_RECOVERY_SYSTEMD_BUDGET,
            Duration::ZERO,
            None,
        );
        assert_eq!(second, None, "cooldown prevents immediate restart spam");
        assert_eq!(ctl.restarts.get(), 1);
    }

    /// Opening a direct non-graph ALSA sink must never reset the PipeWire consecutive-restart cap,
    /// whereas a PipeWire graph sink resets graph outages (without clearing a `pipewire-pulse`-only
    /// outage cap) and a Pulse sink / `pactl` success resets both.
    #[cfg(target_os = "linux")]
    #[test]
    fn non_graph_alsa_open_does_not_reset_pipewire_restart_cap() {
        use crate::audio_route::{
            PipeWireHealth, RecoveryGate, ServiceControl, UnitState, PW_CHECK_COOLDOWN,
            PW_MAX_CONSECUTIVE_RESTARTS, PW_RESTART_COOLDOWN,
        };
        use std::cell::Cell;
        use std::sync::atomic::AtomicBool;
        use std::time::Duration;

        struct FakeSystemd {
            graph_dead: Cell<bool>,
            pulse_dead: Cell<bool>,
            restarts: Cell<u32>,
        }
        impl ServiceControl for FakeSystemd {
            fn unit_state(&self, unit: &str, _: Duration, _: Option<&AtomicBool>) -> UnitState {
                match unit {
                    "pipewire.service" => {
                        if self.graph_dead.get() { UnitState::LoadedDead } else { UnitState::LoadedActive }
                    }
                    "pipewire-pulse.service" => {
                        if self.pulse_dead.get() { UnitState::LoadedDead } else { UnitState::LoadedActive }
                    }
                    _ => UnitState::LoadedActive,
                }
            }
            fn restart(&self, _: &str, _: Duration, _: Option<&AtomicBool>) -> bool {
                self.restarts.set(self.restarts.get() + 1);
                true
            }
        }

        let make_non_graph_alsa = || Sink::Alsa {
            _lib: None,
            pcm: std::ptr::null_mut(),
            writei: fake_writei,
            recover: fake_recover,
            delay: fake_delay,
            close: fake_close,
            ring: Ring::Cycle,
            observation: crate::platform::audio_backend::Observation::non_graph_alsa(),
        };
        let make_graph_alsa = || Sink::Alsa {
            _lib: None,
            pcm: std::ptr::null_mut(),
            writei: fake_writei,
            recover: fake_recover,
            delay: fake_delay,
            close: fake_close,
            ring: Ring::Cycle,
            observation: Default::default(),
        };
        let make_pulse = || Sink::Pulse {
            _lib: None,
            stream: std::ptr::null_mut(),
            write: fake_write,
            latency: fake_latency,
            free: fake_free,
            observation: Default::default(),
        };

        assert!(!make_non_graph_alsa().uses_graph());
        assert_eq!(make_non_graph_alsa().pipewire_health(), None);
        assert!(make_graph_alsa().uses_graph());
        assert_eq!(make_graph_alsa().pipewire_health(), Some(PipeWireHealth::Graph));
        assert_eq!(make_pulse().pipewire_health(), Some(PipeWireHealth::Pulse));

        let dir = crate::testutil::TestDir::new("audio-open-health-scope");
        let cd_ms = PW_RESTART_COOLDOWN.as_millis() as u64;

        // 1. Core PipeWire outage: direct non-graph ALSA opens must NOT reset the counter,
        //    while a genuine PipeWire graph open DOES reset it.
        let gate_graph = RecoveryGate::new(
            dir.join("graph.state"),
            PW_CHECK_COOLDOWN,
            PW_RESTART_COOLDOWN,
            PW_MAX_CONSECUTIVE_RESTARTS,
        );
        let ctl_graph = FakeSystemd { graph_dead: Cell::new(true), pulse_dead: Cell::new(false), restarts: Cell::new(0) };
        for i in 0..PW_MAX_CONSECUTIVE_RESTARTS as u64 {
            assert!(gate_graph.recover_at(&ctl_graph, 10_000 + i * cd_ms, "graph-down", Duration::from_secs(5), None));
            let sink = open_with_recovery(
                Ring::Cycle,
                |_| Some(make_non_graph_alsa()),
                |_, _| false,
                |s| {
                    if let Some(scope) = s.pipewire_health() {
                        gate_graph.note_healthy_for(scope);
                    }
                },
                OPEN_RECOVERY_BUDGET,
                OPEN_RECOVERY_SYSTEMD_BUDGET,
                Duration::ZERO,
                None,
            );
            assert!(sink.is_some());
        }
        assert!(
            !gate_graph.recover_at(&ctl_graph, 10_000 + 4 * cd_ms, "graph-capped", Duration::from_secs(5), None),
            "non-graph ALSA open must never reset PipeWire consecutive-restart cap"
        );
        assert_eq!(ctl_graph.restarts.get(), PW_MAX_CONSECUTIVE_RESTARTS);

        let graph_sink = open_with_recovery(
            Ring::Cycle,
            |_| Some(make_graph_alsa()),
            |_, _| false,
            |s| {
                if let Some(scope) = s.pipewire_health() {
                    gate_graph.note_healthy_for(scope);
                }
            },
            OPEN_RECOVERY_BUDGET,
            OPEN_RECOVERY_SYSTEMD_BUDGET,
            Duration::ZERO,
            None,
        );
        assert!(graph_sink.is_some());
        assert!(
            gate_graph.recover_at(&ctl_graph, 10_000 + 5 * cd_ms, "graph-after-healthy", Duration::from_secs(5), None),
            "PipeWire graph open must reset the counter after a core PipeWire outage"
        );

        // 2. Partial pipewire-pulse outage: neither non-graph ALSA nor native PipeWire ALSA opens
        //    may defeat the 3-restart cap; only a Pulse sink (or pactl) resets it.
        let gate_pulse = RecoveryGate::new(
            dir.join("pulse.state"),
            PW_CHECK_COOLDOWN,
            PW_RESTART_COOLDOWN,
            PW_MAX_CONSECUTIVE_RESTARTS,
        );
        let ctl_pulse = FakeSystemd { graph_dead: Cell::new(false), pulse_dead: Cell::new(true), restarts: Cell::new(0) };
        for i in 0..PW_MAX_CONSECUTIVE_RESTARTS as u64 {
            assert!(gate_pulse.recover_at(&ctl_pulse, 10_000 + i * cd_ms, "pulse-down", Duration::from_secs(5), None));
            let s = open_with_recovery(
                Ring::Cycle,
                |_| Some(make_graph_alsa()),
                |_, _| false,
                |s| {
                    if let Some(scope) = s.pipewire_health() {
                        gate_pulse.note_healthy_for(scope);
                    }
                },
                OPEN_RECOVERY_BUDGET,
                OPEN_RECOVERY_SYSTEMD_BUDGET,
                Duration::ZERO,
                None,
            );
            assert!(s.is_some());
        }
        assert!(
            !gate_pulse.recover_at(&ctl_pulse, 10_000 + 4 * cd_ms, "pulse-capped", Duration::from_secs(5), None),
            "native ALSA open must not clear a pipewire-pulse-only outage cap"
        );
        let pulse_sink = open_with_recovery(
            Ring::Cycle,
            |_| Some(make_pulse()),
            |_, _| false,
            |s| {
                if let Some(scope) = s.pipewire_health() {
                    gate_pulse.note_healthy_for(scope);
                }
            },
            OPEN_RECOVERY_BUDGET,
            OPEN_RECOVERY_SYSTEMD_BUDGET,
            Duration::ZERO,
            None,
        );
        assert!(pulse_sink.is_some());
        assert!(
            gate_pulse.recover_at(&ctl_pulse, 10_000 + 5 * cd_ms, "pulse-after-healthy", Duration::from_secs(5), None),
            "Pulse open must reset a pipewire-pulse outage cap"
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_game_waits_for_the_sound_chip_the_menu_still_holds() {
        use std::time::Duration;
        // BaseOS: no dmix, the launch click still has the chip for the first tries; the game's stream comes after it.
        let mut tries = 0;
        let got = wait_for_chip(|| { tries += 1; (tries >= 4).then_some(tries) }, Duration::from_millis(2000), Duration::from_millis(5), None);
        assert_eq!(got, Some(4), "the game gets its stream once the chip is free");
        // Elsewhere (a mixer shares the chip): one try, no waiting.
        let mut tries = 0;
        let t0 = std::time::Instant::now();
        assert_eq!(wait_for_chip(|| { tries += 1; None::<u32> }, Duration::ZERO, Duration::from_millis(5), None), None);
        assert_eq!(tries, 1);
        assert!(t0.elapsed() < Duration::from_millis(50));
        // A chip that never frees: bounded, then the game goes on without sound.
        let t0 = std::time::Instant::now();
        assert_eq!(wait_for_chip(|| None::<u32>, Duration::from_millis(120), Duration::from_millis(10), None), None);
        assert!(t0.elapsed() >= Duration::from_millis(120) && t0.elapsed() < Duration::from_millis(600), "{:?}", t0.elapsed());
        // A stop (SIGTERM while the game starts) ends the wait at once.
        let stop = std::sync::atomic::AtomicBool::new(true);
        let t0 = std::time::Instant::now();
        assert_eq!(wait_for_chip(|| None::<u32>, Duration::from_secs(5), Duration::from_millis(10), Some(&stop)), None);
        assert!(t0.elapsed() < Duration::from_millis(100));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn only_baseos_waits_for_the_chip() {
        assert_eq!(chip_wait_on(true), CHIP_WAIT);
        assert_eq!(chip_wait_on(false), std::time::Duration::ZERO);
    }

    /// Startup audio open must enforce a hard total recovery budget (never blocking game launch for 18 s
    /// when `systemctl` hangs) and abort immediately when `stop` is raised during recovery or retries.
    #[cfg(target_os = "linux")]
    #[test]
    fn open_with_recovery_bounds_startup_time_and_honors_stop_flag() {
        use crate::audio_route::{
            RecoveryGate, SystemdControl, PW_CHECK_COOLDOWN, PW_MAX_CONSECUTIVE_RESTARTS,
            PW_RESTART_COOLDOWN,
        };
        use std::os::unix::fs::PermissionsExt;
        use std::sync::atomic::AtomicBool;
        use std::time::{Duration, Instant};

        assert!(
            OPEN_RECOVERY_BUDGET <= Duration::from_millis(2500),
            "startup open recovery budget must stay <= 2.5 s: {:?}",
            OPEN_RECOVERY_BUDGET
        );
        let dir = crate::testutil::TestDir::new("audio-open-budget");
        let hang_systemctl = dir.join("systemctl");
        std::fs::write(&hang_systemctl, "#!/bin/sh\nexec sleep 30\n").unwrap();
        std::fs::set_permissions(&hang_systemctl, std::fs::Permissions::from_mode(0o755)).unwrap();

        // 1. Hanging systemctl across 3 units is hard-capped by the total open budget.
        let ctl = SystemdControl::with_timeouts(&hang_systemctl, Duration::from_secs(4), Duration::from_secs(4));
        let gate = RecoveryGate::new(
            dir.join("budget.state"),
            PW_CHECK_COOLDOWN,
            PW_RESTART_COOLDOWN,
            PW_MAX_CONSECUTIVE_RESTARTS,
        );
        let started = Instant::now();
        let res: Option<Ring> = open_with_recovery(
            Ring::Cycle,
            |_| None,
            |budget, stop| gate.recover_at(&ctl, 10_000, "startup", budget, stop),
            |_| {},
            Duration::from_millis(350),
            Duration::from_millis(250),
            Duration::from_millis(200),
            None,
        );
        assert_eq!(res, None);
        assert!(
            started.elapsed() < Duration::from_secs(1),
            "open_with_recovery exceeded startup budget: {:?}",
            started.elapsed()
        );

        // 2. Raising stop aborts an in-flight retry settle sleep promptly.
        let stop = Arc::new(AtomicBool::new(false));
        let stop_bg = stop.clone();
        let t_stop = Instant::now();
        let h = std::thread::spawn(move || {
            let _: Option<Ring> = open_with_recovery(
                Ring::Cycle,
                |_| None,
                |_, _| true,
                |_| {},
                Duration::from_secs(5),
                Duration::from_secs(1),
                Duration::from_secs(2),
                Some(&stop_bg),
            );
        });
        std::thread::sleep(Duration::from_millis(60));
        stop.store(true, Ordering::Release);
        h.join().unwrap();
        assert!(
            t_stop.elapsed() < Duration::from_millis(500),
            "stop flag must cut retry wait short: {:?}",
            t_stop.elapsed()
        );
    }

    /// Reopening a failed audio stream (for example after PipeWire restarted under a running game)
    /// must wake the active `audio_route::Keeper` so PipeWire's quantum and `small` stay consistent.
    #[cfg(target_os = "linux")]
    #[test]
    fn stream_reopen_wakes_active_route_keeper_to_resync_quantum() {
        use std::sync::atomic::AtomicUsize;

        struct CountForce {
            forces: Arc<AtomicUsize>,
        }
        impl crate::audio_route::System for CountForce {
            fn connections(&self) -> Option<Vec<String>> {
                Some(Vec::new())
            }
            fn default_sink(&self) -> Option<String> {
                None
            }
            fn force(&self, _: u32) -> bool {
                self.forces.fetch_add(1, Ordering::SeqCst);
                true
            }
            fn restore(&self) {}
        }

        static REOPENED: AtomicUsize = AtomicUsize::new(0);
        unsafe extern "C" fn fail_once(_: *mut c_void, data: *const c_void, bytes: usize, _: *mut c_int) -> c_int {
            let pcm = unsafe { std::slice::from_raw_parts(data.cast::<i16>(), bytes / 2) };
            std::thread::sleep(std::time::Duration::from_millis(5));
            if pcm.iter().any(|&s| s != 0) { -1 } else { 0 }
        }
        unsafe extern "C" fn ok_write(_: *mut c_void, _: *const c_void, _: usize, _: *mut c_int) -> c_int {
            std::thread::sleep(std::time::Duration::from_millis(5));
            0
        }
        unsafe extern "C" fn noop_free(_: *mut c_void) {}
        fn reopen_ok(_: Ring) -> Option<Sink> {
            REOPENED.fetch_add(1, Ordering::SeqCst);
            Some(Sink::Pulse {
                _lib: None,
                stream: std::ptr::null_mut(),
                write: ok_write,
                latency: fake_latency,
                free: noop_free,
                observation: Default::default(),
            })
        }

        REOPENED.store(0, Ordering::SeqCst);
        let forces = Arc::new(AtomicUsize::new(0));
        let keeper = crate::audio_route::Keeper::spawn_with(
            CountForce { forces: forces.clone() },
            256,
            std::time::Duration::from_secs(60),
        );
        let initial = Sink::Pulse {
            _lib: None,
            stream: std::ptr::null_mut(),
            write: fail_once,
            latency: fake_latency,
            free: noop_free,
            observation: Default::default(),
        };
        let mut audio = Audio::start(initial, 48000.0, false, Some(keeper), reopen_ok);
        let frame = vec![3000i16; 800 * 2];
        let deadline = std::time::Instant::now() + crate::testutil::timeout(std::time::Duration::from_secs(3));
        while forces.load(Ordering::SeqCst) < 2 && std::time::Instant::now() < deadline {
            audio.push(&frame);
            std::thread::sleep(std::time::Duration::from_millis(12));
        }
        drop(audio);
        assert!(REOPENED.load(Ordering::SeqCst) >= 1, "writer must reopen after stream failure");
        assert!(
            forces.load(Ordering::SeqCst) >= 2,
            "reopening a failed stream must wake the route keeper to reassert quantum (got {} force calls)",
            forces.load(Ordering::SeqCst)
        );
    }

    /// `out = None` is how the UI sound mixer closes the output (a game starts, or the sounds went quiet).
    #[test]
    fn the_mixers_way_of_closing_the_output_closes_the_stream() {
        let before = closed();
        let mut out = Some(alsa_sink());
        assert!(out.is_some());
        out = None;
        assert!(out.is_none());
        assert_eq!(closed(), before + 1);
    }

    #[test]
    fn reopen_after_stream_failure_primes_buffer_and_avoids_underrun_storm() {
        struct ReopenState {
            writes: usize,
            silence_before_pcm: usize,
            first_pcm: Option<Vec<i16>>,
        }
        static REOPEN_LOCK: Mutex<()> = Mutex::new(());
        static REOPEN_STATE: Mutex<Option<Arc<Mutex<ReopenState>>>> = Mutex::new(None);
        unsafe extern "C" fn fail_after_playing(stream: *mut c_void, data: *const c_void, bytes: usize, _: *mut c_int) -> c_int {
            let count = unsafe { &*stream.cast::<AtomicUsize>() };
            let pcm = unsafe { std::slice::from_raw_parts(data.cast::<i16>(), bytes / 2) };
            std::thread::sleep(std::time::Duration::from_millis(5));
            if pcm.iter().any(|&s| s != 0) && count.fetch_add(1, Ordering::SeqCst) >= 3 {
                return -1;
            }
            0
        }
        unsafe extern "C" fn free_counter(stream: *mut c_void) {
            drop(unsafe { Box::from_raw(stream.cast::<AtomicUsize>()) });
        }
        unsafe extern "C" fn fresh_server_write(stream: *mut c_void, data: *const c_void, bytes: usize, _: *mut c_int) -> c_int {
            let state = unsafe { &*stream.cast::<Arc<Mutex<ReopenState>>>() };
            let pcm = unsafe { std::slice::from_raw_parts(data.cast::<i16>(), bytes / 2) };
            let fast = {
                let mut st = state.lock().unwrap();
                st.writes += 1;
                if st.first_pcm.is_none() {
                    if pcm.iter().any(|&s| s != 0) {
                        st.first_pcm = Some(pcm.to_vec());
                    } else {
                        st.silence_before_pcm += 1;
                    }
                }
                // Fresh PipeWire/ALSA ring absorbs its initial ~40 ms at wire speed before pacing.
                st.writes <= 8
            };
            if !fast {
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
            0
        }
        unsafe extern "C" fn free_state(stream: *mut c_void) {
            drop(unsafe { Box::from_raw(stream.cast::<Arc<Mutex<ReopenState>>>()) });
        }
        fn reopen_fresh(_: Ring) -> Option<Sink> {
            let st = REOPEN_STATE.lock().unwrap().as_ref()?.clone();
            Some(Sink::Pulse {
                _lib: None,
                stream: Box::into_raw(Box::new(st)).cast(),
                write: fresh_server_write,
                latency: fake_latency,
                free: free_state,
                observation: Default::default(),
            })
        }
        let _guard = REOPEN_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let state = Arc::new(Mutex::new(ReopenState { writes: 0, silence_before_pcm: 0, first_pcm: None }));
        *REOPEN_STATE.lock().unwrap() = Some(state.clone());
        let initial = Sink::Pulse {
            _lib: None,
            stream: Box::into_raw(Box::new(AtomicUsize::new(0))).cast(),
            write: fail_after_playing,
            latency: fake_latency,
            free: free_counter,
            observation: Default::default(),
        };
        let mut audio = Audio::start(initial, 48000.0, false, None, reopen_fresh);
        let frame = vec![4000i16; 800 * 2];
        // Prime initial stream, trigger failure on the 4th playing chunk, then feed steady 60 Hz frames.
        for _ in 0..35 {
            audio.push(&frame);
            std::thread::sleep(std::time::Duration::from_millis(16));
            if state.lock().unwrap().first_pcm.is_some() {
                break;
            }
        }
        // Keep feeding a few more frames after recovery so any post-reopen underrun would surface.
        for _ in 0..8 {
            audio.push(&frame);
            std::thread::sleep(std::time::Duration::from_millis(16));
        }
        let diag = audio.diagnostics();
        drop(audio);
        *REOPEN_STATE.lock().unwrap() = None;
        let st = state.lock().unwrap();
        assert!(st.first_pcm.is_some(), "reopened stream must resume real game PCM");
        assert!(st.silence_before_pcm >= 8, "reopened stream must prime wire-speed buffer with silence first (got {} silent chunks)", st.silence_before_pcm);
        let first = st.first_pcm.as_ref().unwrap();
        assert_eq!(&first[..2], &[0, 0], "reopened playback must fade in from zero");
        assert_eq!(diag["queue"]["playing_underruns"], 0, "reopening after a stream failure must not cause an underrun storm: {diag}");
    }

    #[cfg(feature = "brick")]
    #[test]
    fn brick_early_hold_skips_prefill_and_paused_wake_keeps_native_pcm_prepared() {
        struct NativeMock {
            writes: Arc<AtomicUsize>,
            drains: Arc<AtomicUsize>,
            opens: Arc<AtomicUsize>,
            chunks: Arc<Mutex<Vec<Vec<i16>>>>,
        }
        static NATIVE_LOCK: Mutex<()> = Mutex::new(());
        static NATIVE_NEXT: Mutex<Option<Arc<NativeMock>>> = Mutex::new(None);
        unsafe extern "C" fn writei(p: *mut c_void, samples: *const c_void, n: c_ulong) -> c_long {
            let m = unsafe { &*p.cast::<Arc<NativeMock>>() };
            m.writes.fetch_add(1, Ordering::SeqCst);
            let slice = unsafe { std::slice::from_raw_parts(samples.cast::<i16>(), n as usize * 2) };
            m.chunks.lock().unwrap().push(slice.to_vec());
            std::thread::sleep(std::time::Duration::from_millis(5));
            n as c_long
        }
        unsafe extern "C" fn drain(p: *mut c_void) -> c_int {
            unsafe { (&*p.cast::<Arc<NativeMock>>()).drains.fetch_add(1, Ordering::SeqCst) };
            0
        }
        unsafe extern "C" fn prepare(_: *mut c_void) -> c_int { 0 }
        unsafe extern "C" fn close(p: *mut c_void) -> c_int {
            drop(unsafe { Box::from_raw(p.cast::<Arc<NativeMock>>()) });
            0
        }
        fn make_sink(m: Arc<NativeMock>) -> Sink {
            m.opens.fetch_add(1, Ordering::SeqCst);
            Sink::Alsa {
                _lib: None,
                pcm: Box::into_raw(Box::new(m)).cast(),
                writei,
                recover: fake_recover,
                delay: fake_delay,
                close,
                ring: Ring::Short,
                observation: crate::platform::audio_backend::Observation::with_native_pause(drain, prepare),
            }
        }
        fn reopen_native(_: Ring) -> Option<Sink> {
            Some(make_sink(NATIVE_NEXT.lock().unwrap().as_ref()?.clone()))
        }
        let _guard = NATIVE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let first_mock = Arc::new(NativeMock {
            writes: Arc::new(AtomicUsize::new(0)),
            drains: Arc::new(AtomicUsize::new(0)),
            opens: Arc::new(AtomicUsize::new(0)),
            chunks: Arc::new(Mutex::new(Vec::new())),
        });
        let wake_mock = Arc::new(NativeMock {
            writes: Arc::new(AtomicUsize::new(0)),
            drains: Arc::new(AtomicUsize::new(0)),
            opens: Arc::new(AtomicUsize::new(0)),
            chunks: Arc::new(Mutex::new(Vec::new())),
        });
        *NATIVE_NEXT.lock().unwrap() = Some(wake_mock.clone());
        let mut audio = Audio::start(make_sink(first_mock.clone()), 48000.0, false, None, reopen_native);
        // Sleep arrives immediately before any game samples arrive.
        audio.pause(true);
        assert!(audio.hold(true), "early hold must close stream promptly");
        assert_eq!(first_mock.writes.load(Ordering::SeqCst), 0, "early sleep before first sample must not prefill the closing PCM");
        // Wake while still paused (Brick real-sleep wake enters the pause menu).
        audio.hold(false);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        while wake_mock.opens.load(Ordering::SeqCst) == 0 && std::time::Instant::now() < deadline {
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        assert_eq!(wake_mock.opens.load(Ordering::SeqCst), 1, "reopened on wake");
        std::thread::sleep(std::time::Duration::from_millis(40));
        assert_eq!(wake_mock.writes.load(Ordering::SeqCst), 0, "reopened native PCM must stay prepared without writing silence while paused");
        assert_eq!(wake_mock.drains.load(Ordering::SeqCst), 0, "no drain needed when native PCM never started its clock");
        // Resume play: wakes immediately via condvar, primes, and fades in game audio.
        audio.pause(false);
        for _ in 0..10 {
            audio.push(&vec![1500i16; 800 * 2]);
            std::thread::sleep(std::time::Duration::from_millis(16));
        }
        assert!(audio.playing.load(Ordering::Relaxed), "game audio resumed cleanly after unpausing");
        let chunks = wake_mock.chunks.lock().unwrap();
        let first_sound = chunks.iter().find(|c| c.iter().any(|&s| s != 0)).expect("resumed PCM written");
        assert_eq!(&first_sound[..2], &[0, 0], "resumed PCM fades in smoothly");
        drop(audio);
        *NATIVE_NEXT.lock().unwrap() = None;
    }

    /// A game started right after a USB sound card was connected, with no menu sound in between: the card is no change to
    /// the game, so nobody set its mixer up and the game stayed silent until a volume key. Its sound now comes by itself,
    /// and not a sample of it before the mixer is ready or while muted.
    #[cfg(all(target_os = "linux", feature = "brick"))]
    #[test]
    fn a_game_on_a_usb_card_connected_before_it_is_heard_without_a_volume_key() {
        use crate::audio_target::AudioTarget::Usb;
        static LOUD: AtomicUsize = AtomicUsize::new(0);
        static TOO_EARLY: AtomicUsize = AtomicUsize::new(0);
        static WRITES: AtomicUsize = AtomicUsize::new(0);
        if std::env::var_os("POCKETUI_TEST_SOUND_HOST").is_none() {
            return crate::testutil::on_sound_hosts("audio::tests::a_game_on_a_usb_card_connected_before_it_is_heard_without_a_volume_key", &["baseos"]);
        }
        unsafe extern "C" fn write(_: *mut c_void, samples: *const c_void, frames: c_ulong) -> c_long {
            std::thread::sleep(std::time::Duration::from_millis(5));
            let samples = unsafe { std::slice::from_raw_parts(samples.cast::<i16>(), frames as usize * 2) };
            WRITES.fetch_add(1, Ordering::SeqCst);
            if samples.iter().any(|s| *s != 0) {
                LOUD.fetch_add(1, Ordering::SeqCst);
                let run = std::path::PathBuf::from(std::env::var_os("BASEOS_RUN").unwrap());
                let usb = crate::baseos::usb_audio_card().unwrap();
                if crate::baseos::usb_mixer_mode(&run, &usb.conn_key).is_none() {
                    TOO_EARLY.fetch_add(1, Ordering::SeqCst);
                }
            }
            frames as c_long
        }
        let dir = std::path::PathBuf::from(std::env::var_os("POCKETUI_TEST_SOUND_DIR").unwrap());
        let _card = crate::testutil::UsbCard::connect(&dir, "0bda:4b11");
        std::fs::write(dir.join("amixer-slow"), "0.4").unwrap();
        let sink = Sink::Alsa {
            _lib: None, pcm: std::ptr::NonNull::<c_void>::dangling().as_ptr(), writei: write, recover: fake_recover, delay: fake_delay,
            close: fake_close, ring: Ring::Short,
            observation: crate::platform::audio_backend::Observation::with_opened_target(Usb { card: 3, device: 0 }),
        };
        let mut audio = Audio::start(sink, 48000.0, false, None, |_| None);
        let mut play = |time: std::time::Duration, until: &dyn Fn() -> bool| {
            let end = std::time::Instant::now() + time;
            while !until() && std::time::Instant::now() < end {
                audio.push(&vec![1500i16; 800 * 2]);
                std::thread::sleep(std::time::Duration::from_millis(16));
            }
        };
        play(crate::testutil::timeout(std::time::Duration::from_secs(4)), &|| LOUD.load(Ordering::SeqCst) > 10);
        assert!(WRITES.load(Ordering::SeqCst) > 0, "the stream plays");
        assert!(LOUD.load(Ordering::SeqCst) > 10, "the game is silent on the new card");
        assert_eq!(TOO_EARLY.load(Ordering::SeqCst), 0, "sound before the mixer was set up");
        std::fs::write(dir.join("state/baseos-muted"), "1\n").unwrap();
        play(std::time::Duration::from_millis(100), &|| false);
        let loud = LOUD.load(Ordering::SeqCst);
        play(std::time::Duration::from_millis(300), &|| false);
        assert_eq!(LOUD.load(Ordering::SeqCst), loud, "muted");
    }

    fn capturing_audio_pipeline() -> (Audio, Arc<Mutex<Vec<Vec<i16>>>>) {
        struct Cap {
            chunks: Arc<Mutex<Vec<Vec<i16>>>>,
        }
        unsafe extern "C" fn write(stream: *mut c_void, data: *const c_void, bytes: usize, _: *mut c_int) -> c_int {
            let cap = unsafe { &*stream.cast::<Cap>() };
            let samples = unsafe { std::slice::from_raw_parts(data.cast::<i16>(), bytes / 2) };
            cap.chunks.lock().unwrap_or_else(|e| e.into_inner()).push(samples.to_vec());
            0
        }
        unsafe extern "C" fn free(stream: *mut c_void) {
            drop(unsafe { Box::from_raw(stream.cast::<Cap>()) });
        }
        let captured = Arc::new(Mutex::new(Vec::<Vec<i16>>::new()));
        let sink = Sink::Pulse {
            _lib: None,
            stream: Box::into_raw(Box::new(Cap { chunks: captured.clone() })).cast(),
            write,
            latency: fake_latency,
            free,
            observation: Default::default(),
        };
        (Audio::start_with(sink, OUT_RATE as f64, false, None, None, |_| None), captured)
    }

    fn measure_settled_peak(audio: &mut Audio, captured: &Arc<Mutex<Vec<Vec<i16>>>>, tone: &[i16]) -> i16 {
        for _ in 0..8 {
            audio.push(tone);
            std::thread::sleep(std::time::Duration::from_millis(6));
        }
        captured.lock().unwrap().clear();
        for _ in 0..5 {
            audio.push(tone);
            std::thread::sleep(std::time::Duration::from_millis(6));
        }
        let deadline = std::time::Instant::now() + std::time::Duration::from_millis(500);
        loop {
            let chunks = captured.lock().unwrap();
            if chunks.len() >= 3 || std::time::Instant::now() >= deadline {
                return chunks.iter().flat_map(|c| c.iter()).map(|s| s.saturating_abs()).max().unwrap_or(0);
            }
            drop(chunks);
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
    }

    #[test]
    fn night_volume_scales_real_audio_pipeline_pcm() {
        let _guard = GainTestGuard::lock();
        let (mut audio, captured) = capturing_audio_pipeline();
        let tone: Vec<i16> = (0..800).flat_map(|i| if i % 4 < 2 { [16_000, -16_000] } else { [-16_000, 16_000] }).collect();

        set_night_step(0);
        let p0 = measure_settled_peak(&mut audio, &captured, &tone);
        assert!((p0 - 16_000).abs() <= 400, "step 0 peak should be ~16000, got {p0}");

        for (step, target) in [(1u8, 8_000i16), (2, 4_000), (3, 1_600)] {
            set_night_step(step);
            let peak = measure_settled_peak(&mut audio, &captured, &tone);
            assert!((peak - target).abs() <= 350, "night step {step} peak should be ~{target}, got {peak}");
        }
    }

    #[test]
    fn disconnect_mute_silences_real_audio_pipeline_immediately() {
        let _guard = GainTestGuard::lock();
        let (mut audio, captured) = capturing_audio_pipeline();
        let tone: Vec<i16> = (0..800).flat_map(|i| if i % 4 < 2 { [16_000, -16_000] } else { [-16_000, 16_000] }).collect();

        // Playing at unity gain -> ~16,000 peak.
        let before = measure_settled_peak(&mut audio, &captured, &tone);
        assert!((before - 16_000).abs() <= 400, "playing peak should be ~16000, got {before}");

        // Headphone disconnect mute silences live PCM output immediately to exact zeros.
        set_disconnect_mute(true);
        let muted_peak = measure_settled_peak(&mut audio, &captured, &tone);
        assert_eq!(muted_peak, 0, "disconnect mute must silence live PCM output completely, got peak {muted_peak}");
        // Zeros keep flowing: the stream stays open and clocked (on H700 a game's blocking audio queue waits on that
        // clock, `h700_volume`), the mute never closes or stalls it.
        assert!(captured.lock().unwrap().len() >= 3, "disconnect mute must keep writing silence, not stall the stream");

        // Resuming from pause clears disconnect mute and restores audio cleanly.
        audio.pause(false);
        assert!(!disconnect_muted(), "resuming from pause must clear disconnect mute");
        let resumed_peak = measure_settled_peak(&mut audio, &captured, &tone);
        assert!((resumed_peak - 16_000).abs() <= 400, "resumed peak should be ~16000, got {resumed_peak}");
    }

    #[test]
    fn parallel_tests_isolate_night_step_and_disconnect_mute_across_threads() {
        let _guard = GainTestGuard::lock();
        set_night_step(2);
        set_disconnect_mute(false);
        set_headphone_pause(true);

        let barrier = Arc::new(std::sync::Barrier::new(2));
        let b2 = barrier.clone();
        let noisy_sibling = std::thread::spawn(move || {
            b2.wait();
            for _ in 0..200 {
                set_night_step(0);
                set_night_step(3);
                set_disconnect_mute(true);
                set_headphone_pause(false);
                std::thread::yield_now();
            }
        });

        barrier.wait();
        for _ in 0..200 {
            assert_eq!(night_step(), 2, "sibling test thread must not overwrite this test's night_step");
            assert!((software_gain() - crate::volume_steps::night_gain(2)).abs() < 1e-6, "sibling test thread must not overwrite software_gain");
            assert!(!disconnect_muted(), "sibling test thread must not overwrite disconnect_muted");
            assert!(headphone_pause(), "sibling test thread must not overwrite headphone_pause");
            std::thread::yield_now();
        }
        noisy_sibling.join().unwrap();
    }
}

#[cfg(test)]
#[test]
fn android_large_core_keeps_sound_through_a_late_video_frame() {
    // An Android frame can arrive after a 53 ms scene/render delay. The endpoint still
    // asks for ten 256-frame blocks; every available stereo sample must remain audible.
    for system in ["n64", "psp", "nds", "saturn", "dreamcast"] {
        let target = target_frames(needs_jitter_reserve(system), true).max(OUT_RATE as usize * 32 / 1000);
        let mut queue = VecDeque::from(vec![1234; restart_frames(target, 800) * 2]);
        let health = QueueHealth::default();
        let mut chunk = [0; CHUNK_FRAMES * 2];
        let mut missing = 0;
        for _ in 0..10 {
            missing += health.playing_chunk(&mut queue, &mut chunk);
        }
        assert_eq!(missing, 0, "{system}: the opening or scene change inserted silence before its next audio delivery");
        // The Android frame loop may catch up four ticks after that delay. Preserve
        // their valid PCM when the next regular delivery arrives, rather than trimming it.
        let restart = restart_frames(target, 800);
        let mut queue = VecDeque::from(vec![1234; target * 2]);
        assert_eq!(health.enqueue(&mut queue, &vec![2345; 3200 * 2], target, restart), 0);
        assert_eq!(health.enqueue(&mut queue, &vec![3456; 800 * 2], target, restart), 0,
            "{system}: catch-up discarded sound after a late frame");
    }
}

#[cfg(test)]
#[test]
fn downmix_mono_averages_channels_without_overflow_and_handles_odd_tail() {
    let mut buf = vec![i16::MAX, i16::MAX, i16::MIN, i16::MIN, 10_000, -10_000, 10_000, 0, 0, -10_000, 777];
    downmix_mono(&mut buf);
    assert_eq!(buf, vec![i16::MAX, i16::MAX, i16::MIN, i16::MIN, 0, 0, 5_000, 5_000, -5_000, -5_000, 777]);
    let mut empty: Vec<i16> = Vec::new();
    downmix_mono(&mut empty);
    assert!(empty.is_empty());
}

#[cfg(test)]
#[test]
fn apply_gain_attenuates_real_pcm_to_50_25_10_percent_and_ramps_without_clicks() {
    let base: Vec<i16> = (0..64).flat_map(|i| if i % 2 == 0 { [20_000, -20_000] } else { [-10_000, 10_000] }).collect();
    for (step, expected_peak) in [(0u8, 20_000i16), (1, 10_000), (2, 5_000), (3, 2_000)] {
        let g = crate::volume_steps::night_gain(step);
        let mut buf = base.clone();
        apply_gain(&mut buf, g, g);
        assert_eq!(buf[0], expected_peak, "step {step} left peak");
        assert_eq!(buf[1], -expected_peak, "step {step} right peak");
        assert_eq!(buf[2], -expected_peak / 2, "step {step} second frame");
    }
    let mut muted = base.clone();
    apply_gain(&mut muted, 0.0, 0.0);
    assert!(muted.iter().all(|&s| s == 0), "0.0 gain must silence all PCM samples");

    let mut ramp = vec![20_000i16; 256 * 2];
    apply_gain(&mut ramp, 1.0, 0.5);
    assert!(ramp[0] >= 19_900, "ramp starts near 1.0: {}", ramp[0]);
    assert!((ramp[ramp.len() - 1] - 10_000).abs() <= 40, "ramp ends near 0.5: {}", ramp[ramp.len() - 1]);
    for pair in ramp.chunks_exact(2).collect::<Vec<_>>().windows(2) {
        assert_eq!(pair[0][0], pair[0][1], "left and right scale identically per frame");
        let delta = (pair[0][0] - pair[1][0]).abs();
        assert!(delta <= 50, "per-frame ramp jump {delta} too steep");
        assert!(pair[1][0] <= pair[0][0], "ramp must decrease monotonically");
    }
}

#[cfg(all(test, feature = "brick"))]
#[test]
fn route_state_retries_busy_usb_bounded_and_mutes_on_enodev_before_speaker_open() {
    use crate::audio_target::AudioTarget::{Codec, Usb};
    let _guard = GainTestGuard::lock();
    let t0 = std::time::Instant::now();
    let usb = Usb { card: 3, device: 0 };

    // 1. Busy USB DAC fell back to Codec on open: actual (Codec) != desired (Usb).
    //    Without any new hotplug event, plan_reopen retries bounded times at 500 ms intervals,
    //    switches to Usb once free, and stops retrying if the DAC stays broken past the cap.
    let mut st = RouteState::new(true, false, Some(Codec), Some(usb.clone()), t0);
    assert_eq!(st.opened_target, Some(Codec));
    assert_eq!(st.desired_target, Some(usb.clone()));
    assert!(!st.plan_reopen(false, Some(&usb), false, t0 + std::time::Duration::from_millis(100)).0,
        "backoff must hold until retry interval elapses");
    assert!(st.plan_reopen(false, Some(&usb), false, t0 + ROUTE_FALLBACK_RETRY_WAIT).0,
        "busy USB fallback must retry without any new hotplug event");
    // Simulate USB now free -> backend reports actual Usb -> retries reset to 0 and no further reopens.
    st.record_opened(Some(usb.clone()), Some(usb.clone()), false, false, true, false, t0 + ROUTE_FALLBACK_RETRY_WAIT);
    assert_eq!(st.opened_target, Some(usb.clone()));
    assert_eq!(st.fallback_retries, 0);
    assert!(!st.plan_reopen(false, Some(&usb), false, t0 + ROUTE_FALLBACK_RETRY_WAIT * 2).0);

    // Exhaust retry budget when USB stays permanently busy -> stops reopening after ROUTE_FALLBACK_MAX_RETRIES.
    let mut st_cap = RouteState::new(true, false, Some(Codec), Some(usb.clone()), t0);
    let mut now = t0;
    let mut attempts = 0;
    for _ in 0..20 {
        now += ROUTE_FALLBACK_RETRY_WAIT;
        if st_cap.plan_reopen(false, Some(&usb), false, now).0 {
            attempts += 1;
            st_cap.record_opened(Some(Codec), Some(usb.clone()), false, false, false, false, now);
        }
    }
    assert_eq!(attempts, ROUTE_FALLBACK_MAX_RETRIES - 1, "fallback retries must be strictly bounded");

    // 2. USB unplug mid-write (-ENODEV) with Headphone pause enabled:
    //    prepare_write_error_reopen MUST latch disconnect mute BEFORE reopening speaker,
    //    so the very first PCM chunk written to the speaker is all zeros!
    set_headphone_pause(true);
    set_disconnect_mute(false);
    let mut st_err = RouteState::new(true, false, Some(usb.clone()), Some(usb.clone()), t0);
    assert!(st_err.prepare_write_error_reopen(Some(&Codec), false, true, false));
    assert!(disconnect_muted(), "-ENODEV to Codec must latch disconnect mute before speaker opens");
    let mut first_speaker_chunk = vec![15_000i16; 64];
    let g = effective_gain_for(Some(&Codec));
    assert_eq!(g, 0.0, "effective gain on disconnect-muted speaker must be 0.0");
    apply_gain(&mut first_speaker_chunk, g, g);
    assert!(first_speaker_chunk.iter().all(|&s| s == 0), "first speaker PCM block must be digital zeros");

    // 3. Slow-sysfs -ENODEV: active_audio_target() still reports Usb for a few ms, so prepare sees Usb,
    //    but backend open fails on USB and falls back to Codec -> record_opened STILL latches mute!
    set_disconnect_mute(false);
    let mut st_lag = RouteState::new(true, false, Some(usb.clone()), Some(usb.clone()), t0);
    assert!(!st_lag.prepare_write_error_reopen(Some(&usb), false, true, false));
    assert!(!disconnect_muted());
    assert!(st_lag.record_opened(Some(Codec), Some(usb.clone()), false, false, true, false, t0));
    assert!(disconnect_muted(), "fallback to Codec after -ENODEV with lagging sysfs must still latch disconnect mute");
}

#[cfg(all(test, feature = "brick"))]
#[test]
fn route_state_moves_to_loopback_or_hdmi_and_back_and_gives_up_on_a_dead_one() {
    use crate::audio_target::{AudioTarget, BtSink};
    let _guard = GainTestGuard::lock();
    set_headphone_pause(true);
    let t0 = std::time::Instant::now();
    let codec = AudioTarget::Codec;
    for wanted in [AudioTarget::Bluetooth(BtSink::Loopback), AudioTarget::Hdmi] {
        let bt = wanted.is_bluetooth();
        set_disconnect_mute(false);
        let mut st = RouteState::new(true, false, Some(codec.clone()), Some(codec.clone()), t0);
        assert_eq!(st.plan_reopen(false, Some(&codec), false, t0), (false, false, false));
        assert_eq!(st.plan_reopen(false, Some(&wanted), false, t0), (true, true, bt), "{wanted:?}");
        assert!(!st.record_opened(Some(wanted.clone()), Some(wanted.clone()), false, false, true, false, t0));
        assert_eq!((st.on_bt, st.fallback_retries), (bt, 0));
        assert!(!st.plan_reopen(false, Some(&wanted), bt, t0).0);
        // Back to the speaker. Only headphones leave it silent.
        assert_eq!(st.plan_reopen(false, Some(&codec), bt, t0), (true, true, bt));
        assert_eq!(st.record_opened(Some(codec.clone()), Some(codec.clone()), bt, false, true, false, t0), bt);
        assert_eq!(disconnect_muted(), bt);

        // It cannot be opened: the codec really plays, and the tries end.
        let mut now = t0;
        let mut tries = 0;
        for _ in 0..40 {
            if st.plan_reopen(false, Some(&wanted), st.on_bt, now).0 {
                tries += 1;
                st.record_opened(Some(codec.clone()), Some(wanted.clone()), false, false, false, false, now);
            }
            assert_eq!(st.opened_target.as_ref(), Some(&codec));
            now += ROUTE_FALLBACK_RETRY_WAIT;
        }
        assert_eq!(tries, ROUTE_FALLBACK_MAX_RETRIES, "{wanted:?}");
        // A new change of the wanted target starts over.
        st.plan_reopen(false, Some(&codec), false, now);
        assert!(st.plan_reopen(false, Some(&wanted), false, now).0);
    }
}
