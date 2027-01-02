//! Linux audio sink. Queueing, resampling and rate control stay in audio.rs.
use crate::audio::{media::Wrote, out_rate};
use crate::audio_diagnostics::{Diagnostics, WriterObservation};
use libloading::Library;
use std::ffi::{c_char, c_int, c_long, c_uint, c_ulong, c_void};
use std::sync::Arc;
use std::time::{Duration, Instant};
const SERVER_MS: u32 = 20;
#[repr(C)]
struct SampleSpec {
    format: c_int,
    rate: u32,
    channels: u8,
}

#[repr(C)]
struct BufferAttr {
    maxlength: u32,
    tlength: u32,
    prebuf: u32,
    minreq: u32,
    fragsize: u32,
}

const PA_STREAM_PLAYBACK: c_int = 1;
const PA_SAMPLE_S16LE: c_int = 3;

type PaNew = unsafe extern "C" fn(
    *const c_char,
    *const c_char,
    c_int,
    *const c_char,
    *const c_char,
    *const SampleSpec,
    *const c_void,
    *const BufferAttr,
    *mut c_int,
) -> *mut c_void;
type PaWrite = unsafe extern "C" fn(*mut c_void, *const c_void, usize, *mut c_int) -> c_int;
type PaLatency = unsafe extern "C" fn(*mut c_void, *mut c_int) -> u64;
type PaFree = unsafe extern "C" fn(*mut c_void);
type PaFlush = unsafe extern "C" fn(*mut c_void, *mut c_int) -> c_int;

type SndOpen = unsafe extern "C" fn(*mut *mut c_void, *const c_char, c_int, c_int) -> c_int;
type SndSetParams = unsafe extern "C" fn(*mut c_void, c_int, c_int, c_uint, c_uint, c_int, c_uint) -> c_int;
type SndWritei = unsafe extern "C" fn(*mut c_void, *const c_void, c_ulong) -> c_long;
type SndRecover = unsafe extern "C" fn(*mut c_void, c_int, c_int) -> c_int;
type SndDelay = unsafe extern "C" fn(*mut c_void, *mut c_long) -> c_int;
type SndClose = unsafe extern "C" fn(*mut c_void) -> c_int;
type SndControl = unsafe extern "C" fn(*mut c_void) -> c_int;
type SndAvail = unsafe extern "C" fn(*mut c_void) -> c_long;
type SndGetParams = unsafe extern "C" fn(*mut c_void, *mut c_ulong, *mut c_ulong) -> c_int;
type SndHwMalloc = unsafe extern "C" fn(*mut *mut c_void) -> c_int;
type SndHwFree = unsafe extern "C" fn(*mut c_void);
type SndHwCurrent = unsafe extern "C" fn(*mut c_void, *mut c_void) -> c_int;
type SndHwRate = unsafe extern "C" fn(*const c_void, *mut c_uint, *mut c_int) -> c_int;

/// Per-stream function pointers and timing. Missing optional ALSA queries never prevent playback.
#[derive(Default)]
pub(crate) struct Observation {
    writer: WriterObservation,
    avail: Option<SndAvail>,
    rate: Option<u32>,
    buffer: Option<u64>,
    period: Option<u64>,
    config_failures: u64,
    last_sample: Option<Instant>,
    /// True when this ALSA PCM targets a direct/non-PipeWire device (e.g. `hw:0,0`, BlueALSA, or native Brick chip).
    non_graph_alsa: bool,
    /// `snd_pcm_drop` and `snd_pcm_prepare`, or PulseAudio's flush: what is written and not yet played goes (`Sink::discard`).
    discard: Option<(SndControl, SndControl)>,
    flush: Option<PaFlush>,
    #[cfg(feature = "brick")]
    native_pause: Option<(SndControl, SndControl)>,
    #[cfg(feature = "brick")]
    device_name: Option<&'static str>,
    /// Actual target opened by the ALSA backend on BaseOS and PaperPlane (may differ from desired when a busy or missing
    /// output fell back to the built-in codec, so callers retry the desired route instead of getting stuck).
    #[cfg(feature = "brick")]
    opened_target: Option<crate::audio_target::AudioTarget>,
    /// Actual route key on the Brick (Bluetooth MAC or `None` for codec).
    #[cfg(feature = "brick")]
    opened_brick_route: Option<Option<String>>,
}
impl Observation {
    #[cfg(test)]
    pub(crate) fn non_graph_alsa() -> Self {
        Self { non_graph_alsa: true, ..Self::default() }
    }
    #[cfg(all(test, feature = "brick"))]
    pub(crate) fn with_native_pause(drain: SndControl, prepare: SndControl) -> Self {
        Self { non_graph_alsa: true, native_pause: Some((drain, prepare)), ..Self::default() }
    }
    #[cfg(all(test, feature = "brick"))]
    pub(crate) fn with_opened_target(target: crate::audio_target::AudioTarget) -> Self {
        Self { non_graph_alsa: true, opened_target: Some(target), ..Self::default() }
    }
    fn alsa(lib: &Library, pcm: *mut c_void) -> Self {
        let mut out = Self::default();
        // SAFETY: symbols are used only while the Sink retains this Library, on its owning writer.
        unsafe {
            out.avail = lib.get::<SndAvail>(b"snd_pcm_avail_update").ok().map(|s| *s);
            if let (Ok(drop), Ok(prepare)) = (lib.get::<SndControl>(b"snd_pcm_drop"), lib.get::<SndControl>(b"snd_pcm_prepare")) {
                out.discard = Some((*drop, *prepare));
            }
            if let Ok(get) = lib.get::<SndGetParams>(b"snd_pcm_get_params") {
                let (mut buffer, mut period) = (0, 0);
                if get(pcm, &mut buffer, &mut period) >= 0 && buffer != 0 && period != 0 {
                    out.buffer = Some(buffer as u64);
                    out.period = Some(period as u64);
                } else {
                    out.config_failures += 1;
                }
            } else {
                out.config_failures += 1;
            }
            let funcs = (
                lib.get::<SndHwMalloc>(b"snd_pcm_hw_params_malloc"),
                lib.get::<SndHwFree>(b"snd_pcm_hw_params_free"),
                lib.get::<SndHwCurrent>(b"snd_pcm_hw_params_current"),
                lib.get::<SndHwRate>(b"snd_pcm_hw_params_get_rate"),
            );
            if let (Ok(malloc), Ok(free), Ok(current), Ok(get_rate)) = funcs {
                let mut params = std::ptr::null_mut();
                if malloc(&mut params) >= 0 && !params.is_null() {
                    let (mut rate, mut direction) = (0, 0);
                    if current(pcm, params) >= 0 && get_rate(params, &mut rate, &mut direction) >= 0 && rate != 0 {
                        out.rate = Some(rate);
                    }
                    free(params);
                }
            }
            if out.rate.is_none() {
                out.config_failures += 1;
            }
        }
        out
    }
    fn sample(&mut self, pcm: *mut c_void, delay: SndDelay) {
        let Some(d) = self.writer.diagnostics.as_ref() else {
            return;
        };
        let now = Instant::now();
        if self.last_sample.is_some_and(|last| now.duration_since(last) < Duration::from_millis(100)) {
            return;
        }
        self.last_sample = Some(now);
        let mut frames = 0;
        let result = unsafe { delay(pcm, &mut frames) };
        d.alsa_delay(if result < 0 { Err(result as i64) } else { Ok(frames as i64) });
        if let Some(avail) = self.avail {
            let result = unsafe { avail(pcm) };
            d.alsa_avail(if result < 0 { Err(result as i64) } else { Ok(result as i64) });
        }
        // A missing optional avail symbol has no samples (None), rather than a successful zero.
    }
}
const SND_PCM_FORMAT_S16_LE: c_int = 2;
const SND_PCM_ACCESS_RW_INTERLEAVED: c_int = 3;
/// Buffer asked of the ALSA device while the graph runs at the game's small quantum (POCKET_CORE_ALSA_US overrides it).
const ALSA_LATENCY_US: c_uint = 10_000;
/// The same at ROCKNIX's 1024 (Bluetooth): PipeWire's ALSA plugin hands the graph what this buffer holds, and a buffer
/// shorter than one cycle (10 ms = 480 frames against 1024) left part of every cycle empty: the "extremely distorted"
/// games and the "quiet, distorted" menu sounds on Bluetooth headphones (2026-10-27). scripts/audio-bench at 1024:
/// 10 ms 340 dropouts in 7 s, 22, 27, 30 and 50 ms none; 32 ms keeps a cycle and two writer chunks.
const ALSA_CYCLE_US: c_uint = 32_000;

/// How much the ALSA device buffers: as little as the graph's cycle allows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Ring {
    /// `ALSA_LATENCY_US`, only while the graph runs at a quantum of 256 (the speaker, `audio_route`).
    Short,
    /// A whole cycle of ROCKNIX's 1024: 32 ms normally, 64 ms on H700 and RG556 for scheduling headroom.
    Cycle,
}

impl Ring {
    pub(crate) fn us(self) -> c_uint {
        match self {
            Ring::Short => ALSA_LATENCY_US,
            Ring::Cycle => cycle_latency_us(large_quantum()),
        }
    }
}
/// PipeWire graph quantum while a game plays on the native stream (POCKET_CORE_QUANTUM, 0 keeps
/// ROCKNIX's). ROCKNIX forces 1024 frames (21 ms per cycle) with /usr/sbin/quantum at boot and wake.
/// Mini V2, mGBA, 20 s each, total latency: pulse 119 ms; native 98 ms at 1024; 43 ms at 256 with
/// a 16 ms queue; no underruns in any run. Only on the speaker: on a Bluetooth sink ROCKNIX's stays
/// (`audio_route`, which sets it on a thread of its own and follows a change of output while the game plays).
const GAME_QUANTUM: u32 = 256;

/// The quantum a game asks for on the speaker: 0 (no change) on fixed-quantum devices (`Model::fixed_audio_quantum`),
/// else `POCKET_CORE_QUANTUM` if set, else 1024 on H700 (`Model::large_audio_quantum`) and 256 elsewhere.
/// `audio_route` leaves ROCKNIX's on Bluetooth; an explicit 0 requests no change.
pub(crate) fn game_quantum() -> u32 {
    let env_override = std::env::var("POCKET_CORE_QUANTUM").ok().and_then(|v| v.parse().ok());
    resolved_game_quantum(crate::device::current().model, env_override)
}

/// [`game_quantum`] with an explicit model and optional `POCKET_CORE_QUANTUM` override: fixed-quantum devices (RG556)
/// enforce 0 before any override so `ui_sound::game_ended` can never leave a forced quantum behind.
fn resolved_game_quantum(model: Option<crate::device::Model>, env_override: Option<u32>) -> u32 {
    if model.is_some_and(|m| m.fixed_audio_quantum()) {
        return 0;
    }
    env_override.unwrap_or_else(|| default_game_quantum(model.is_some_and(|m| m.large_audio_quantum())))
}

fn large_quantum() -> bool {
    crate::device::current().model.is_some_and(|m| m.large_audio_quantum())
}

fn cycle_latency_us(h700: bool) -> c_uint {
    // Match the threaded-ALSA reference's PCM reserve on Cortex-A53. A 32 ms client ring at a
    // 1024-frame graph cycle can still run dry without an ALSA EPIPE; the waveform bench catches it.
    if h700 { 64_000 } else { ALSA_CYCLE_US }
}

fn default_game_quantum(h700: bool) -> u32 {
    // At 1024, audio_route selects the cycle ring (64 ms on H700) and 48 ms software queue. This
    // quarters graph wakeups on Cortex-A53 and leaves room for a late core frame, as threaded ALSA does.
    if h700 { 1024 } else { GAME_QUANTUM }
}

/// Forces PipeWire's graph quantum to `frames` (`clock.force-quantum`); `restore_quantum` undoes it.
pub(crate) fn force_quantum(frames: u32) -> bool {
    crate::proc::status_with_timeout(
        std::process::Command::new("pw-metadata").args(["-n", "settings", "0", "clock.force-quantum", &frames.to_string()]),
        crate::proc::HELPER,
    )
    .is_ok_and(|s| s.success())
}

/// Puts ROCKNIX's quantum back, the way ROCKNIX sets it after a wake (its script toggles the value
/// so the driver picks it up). pocket-ui calls this too after every hosted game, in case
/// pocket-core died before it could.
pub fn restore_quantum() {
    let rocknix = std::path::Path::new("/usr/sbin/quantum");
    let _ = if rocknix.exists() {
        crate::proc::status_with_timeout(&mut std::process::Command::new(rocknix), crate::proc::HELPER)
    } else {
        crate::proc::status_with_timeout(
            std::process::Command::new("pw-metadata").args(["-n", "settings", "0", "clock.force-quantum", "0"]),
            crate::proc::HELPER,
        )
    };
}

/// Where the writer thread sends its chunks. pocket-ui's UI sounds (`ui_sound`) play through it too.
///
/// Dropping a sink closes the stream. That matters beyond tidiness: PipeWire's client library runs a thread
/// of its own for every stream, and a stream nobody closes keeps being woken by the graph at the quantum's
/// rate for as long as the process lives. A pocket-ui that played one menu sound and "closed" the output by
/// dropping the sink stayed at several percent of a CPU behind every game.
pub(crate) enum Sink {
    Pulse {
        _lib: Option<Library>,
        stream: *mut c_void,
        write: PaWrite,
        latency: PaLatency,
        free: PaFree,
        observation: Observation,
    },
    Alsa {
        _lib: Option<Library>,
        pcm: *mut c_void,
        writei: SndWritei,
        recover: SndRecover,
        delay: SndDelay,
        close: SndClose,
        ring: Ring,
        observation: Observation,
    },
}

// The handles are only ever used from the writer thread they are moved into.
unsafe impl Send for Sink {}

impl Drop for Sink {
    fn drop(&mut self) {
        // SAFETY: the handle came from the open call of the same library, which is still loaded (fields
        // drop after this), and it is closed exactly once, here.
        match self {
            // Null: closed already (`close`, the Brick's suspend).
            Sink::Pulse { stream, .. } | Sink::Alsa { pcm: stream, .. } if stream.is_null() => {}
            Sink::Pulse { stream, free, .. } => unsafe { free(*stream) },
            Sink::Alsa { pcm, close, .. } => unsafe {
                close(*pcm);
            },
        }
    }
}

impl Sink {
    /// Attach the same session object after every reopen so successful recoveries cannot disappear.
    pub(crate) fn observe(&mut self, diagnostics: Arc<Diagnostics>) {
        match self {
            Sink::Pulse { observation, .. } => observation.writer.attach(diagnostics, "pulse"),
            Sink::Alsa { observation, .. } => {
                diagnostics.alsa_config(observation.rate, observation.buffer, observation.period, observation.config_failures);
                diagnostics.alsa_avail_supported(observation.avail.is_some());
                observation.writer.attach(diagnostics, "alsa");
            }
        }
    }
    /// Closes the stream now and leaves this sink empty: writes fail until it is replaced (`Audio::hold`). The Brick's
    /// kernel suspends a PCM that is open across `mem` and the first write after the wake fails (-ESTRPIPE, then -EPIPE),
    /// so nothing of ours stays open while it sleeps (docs/TRIMUI-BRICK-SLEEP.md).
    #[cfg(feature = "brick")]
    pub(crate) fn close(&mut self) {
        match self {
            Sink::Pulse { stream, free, .. } if !stream.is_null() => unsafe { free(std::mem::replace(stream, std::ptr::null_mut())) },
            Sink::Alsa { pcm, close, .. } if !pcm.is_null() => unsafe {
                close(std::mem::replace(pcm, std::ptr::null_mut()));
            },
            _ => {}
        }
    }

    #[cfg(feature = "brick")]
    fn closed(&self) -> bool {
        match self {
            Sink::Pulse { stream, .. } => stream.is_null(),
            Sink::Alsa { pcm, .. } => pcm.is_null(),
        }
    }

    pub(crate) fn uses_graph(&self) -> bool {
        matches!(self, Sink::Alsa { observation, .. } if !observation.non_graph_alsa)
    }

    /// Which PipeWire layer this opened sink proves healthy, if any. Direct non-graph ALSA sinks
    /// (for example `hw:0,0`, BlueALSA, or native Brick PCM) do not touch PipeWire and return `None`.
    pub(crate) fn pipewire_health(&self) -> Option<crate::audio_route::PipeWireHealth> {
        match self {
            Sink::Pulse { .. } => Some(crate::audio_route::PipeWireHealth::Pulse),
            Sink::Alsa { .. } if self.uses_graph() => Some(crate::audio_route::PipeWireHealth::Graph),
            Sink::Alsa { .. } => None,
        }
    }
    /// `ring`: see [`Ring`]; the pulse path has its own buffering.
    pub(crate) fn open(ring: Ring) -> Option<Sink> {
        match std::env::var("POCKET_CORE_AUDIO").as_deref() {
            Ok("pulse") => Self::pulse(),
            Ok("alsa") => Self::alsa(ring),
            _ => Self::alsa(ring).or_else(Self::pulse),
        }
    }

    /// The ALSA buffer this stream has; None on the pulse path.
    pub(crate) fn ring(&self) -> Option<Ring> {
        match self {
            Sink::Alsa { ring, .. } => Some(*ring),
            Sink::Pulse { .. } => None,
        }
    }

    fn pulse() -> Option<Sink> {
        let lib = unsafe { Library::new("libpulse-simple.so.0") }.ok()?;
        let (new, write, latency, free) = unsafe {
            (
                *lib.get::<PaNew>(b"pa_simple_new").ok()?,
                *lib.get::<PaWrite>(b"pa_simple_write").ok()?,
                *lib.get::<PaLatency>(b"pa_simple_get_latency").ok()?,
                *lib.get::<PaFree>(b"pa_simple_free").ok()?,
            )
        };
        let spec = SampleSpec {
            format: PA_SAMPLE_S16LE,
            rate: out_rate(),
            channels: 2,
        };
        let server_bytes = out_rate() * 4 * SERVER_MS / 1000;
        let attr = BufferAttr {
            maxlength: u32::MAX,
            tlength: server_bytes,
            prebuf: u32::MAX,
            minreq: u32::MAX,
            fragsize: u32::MAX,
        };
        let mut err = 0;
        let stream = unsafe {
            new(
                std::ptr::null(),
                c"pocket-core".as_ptr(),
                PA_STREAM_PLAYBACK,
                std::ptr::null(),
                c"game".as_ptr(),
                &spec,
                std::ptr::null(),
                &attr,
                &mut err,
            )
        };
        // SAFETY: the symbol is used only while the Sink keeps this library.
        let flush = unsafe { lib.get::<PaFlush>(b"pa_simple_flush") }.ok().map(|f| *f);
        (!stream.is_null()).then(|| Sink::Pulse {
            _lib: Some(lib),
            stream,
            write,
            latency,
            free,
            observation: Observation { flush, ..Observation::default() },
        })
    }

    fn alsa(ring: Ring) -> Option<Sink> {
        let lib = unsafe { Library::new("libasound.so.2") }.ok()?;
        let (open, set_params, writei, recover, delay, close) = unsafe {
            (
                *lib.get::<SndOpen>(b"snd_pcm_open").ok()?,
                *lib.get::<SndSetParams>(b"snd_pcm_set_params").ok()?,
                *lib.get::<SndWritei>(b"snd_pcm_writei").ok()?,
                *lib.get::<SndRecover>(b"snd_pcm_recover").ok()?,
                *lib.get::<SndDelay>(b"snd_pcm_delay").ok()?,
                *lib.get::<SndClose>(b"snd_pcm_close").ok()?,
            )
        };
        #[cfg(not(feature = "brick"))]
        let device = std::ffi::CString::new(std::env::var("POCKET_CORE_ALSA_DEVICE").unwrap_or_else(|_| "pipewire".into())).ok()?;
        // Brick, BaseOS, PaperPlane: pick Bluetooth, HDMI, USB-C audio (BaseOS only), or "pipewire" at every open.
        #[cfg(feature = "brick")]
        let (device_str, actual_target, actual_brick_route) = {
            let env_dev = std::env::var("POCKET_CORE_ALSA_DEVICE").ok();
            if let Some(desired) = crate::audio_target::active_target() {
                (target_device(&desired, crate::paperplane::host(), env_dev), Some(desired), None)
            } else {
                let bt = crate::audio_route::brick_route();
                let dev = brick_device(bt.as_deref(), env_dev);
                let opened = crate::audio_route::route_file_host().then(|| {
                    dev.strip_prefix("pocket_bt:DEV=").map(str::to_string)
                });
                (dev, None, opened)
            }
        };
        #[cfg(feature = "brick")]
        let device = std::ffi::CString::new(device_str).ok()?;
        let latency_us = std::env::var("POCKET_CORE_ALSA_US").ok().and_then(|v| v.parse().ok()).unwrap_or(ring.us());
        let try_open = |dev: &std::ffi::CString| -> Option<*mut c_void> {
            let mut pcm = std::ptr::null_mut();
            // The pipewire plugin names the stream after the program; PIPEWIRE_PROPS could name it, not needed.
            let opened = unsafe { open(&mut pcm, dev.as_ptr(), 0, 0) };
            if opened < 0 || pcm.is_null() {
                alsa_failed_once("open", &dev.to_string_lossy(), opened);
                return None;
            }
            let params = unsafe { set_params(pcm, SND_PCM_FORMAT_S16_LE, SND_PCM_ACCESS_RW_INTERLEAVED, 2, out_rate(), 1, latency_us) };
            if params < 0 {
                alsa_failed_once("set up", &dev.to_string_lossy(), params);
                unsafe { close(pcm) };
                return None;
            }
            Some(pcm)
        };
        #[cfg(not(feature = "brick"))]
        let pcm = try_open(&device)?;
        #[cfg(feature = "brick")]
        let (device, pcm, actual_target) = open_or_codec(device, actual_target, try_open)?;
        #[allow(unused_mut)]
        let mut observation = Observation::alsa(&lib, pcm);
        #[cfg(not(feature = "brick"))]
        {
            observation.non_graph_alsa = device.to_bytes() != b"pipewire";
        }
        #[cfg(feature = "brick")]
        {
            observation.non_graph_alsa = crate::audio_route::native_alsa_host() || device.to_bytes() != b"pipewire";
            observation.opened_target = actual_target;
            observation.opened_brick_route = actual_brick_route;
            observation.device_name = if device.to_bytes().starts_with(b"pocket_bt:") {
                Some("bluetooth (bluealsa)")
            } else if device.to_bytes().starts_with(b"pocket_usb:") {
                Some("usb (alsa)")
            } else if device.to_bytes() == LOOPBACK_DEVICE.as_bytes() {
                Some("bluetooth (loopback)")
            } else if device.to_bytes() == HDMI_DEVICE.as_bytes() {
                Some("hdmi (alsa)")
            } else if device.to_bytes() != b"pipewire" {
                Some("alsa")
            } else {
                Some("pipewire (alsa)")
            };
        }
        #[cfg(feature = "brick")]
        if logs_alsa_chain() {
            log_alsa_chain_once(&lib, pcm, &device.to_string_lossy());
        }
        // Brick's "pipewire" name is its native chip, not a PipeWire graph.
        // BlueALSA keeps its existing streaming/pause behaviour.
        #[cfg(feature = "brick")]
        if !device.to_bytes().starts_with(b"pocket_bt:") {
            unsafe {
                if let (Ok(drain), Ok(prepare)) = (lib.get::<SndControl>(b"snd_pcm_drain"), lib.get::<SndControl>(b"snd_pcm_prepare")) {
                    observation.native_pause = Some((*drain, *prepare));
                }
            }
        }
        Some(Sink::Alsa {
            _lib: Some(lib),
            pcm,
            writei,
            recover,
            delay,
            close,
            ring,
            observation,
        })
    }

    #[cfg(not(feature = "brick"))]
    pub fn name(&self) -> &'static str {
        match self {
            Sink::Pulse { .. } => "pulse",
            Sink::Alsa { .. } => "pipewire (alsa)",
        }
    }

    #[cfg(feature = "brick")]
    pub fn name(&self) -> &'static str {
        match self {
            Sink::Pulse { .. } => "pulse",
            Sink::Alsa { observation, .. } => observation.device_name.unwrap_or_else(|| {
                if crate::audio_route::brick_route().is_some() {
                    "bluetooth (bluealsa)"
                } else if std::env::var("POCKET_CORE_ALSA_DEVICE").is_ok_and(|d| d != "pipewire") {
                    "alsa"
                } else {
                    "pipewire (alsa)"
                }
            }),
        }
    }

    /// The native chip needs no graph-linking writes before the game queue is
    /// ready. Its prepared PCM stays stopped until the first startup prefill.
    #[cfg(feature = "brick")]
    pub(crate) fn is_native_brick_pcm(&self) -> bool {
        matches!(self, Sink::Alsa { observation, .. } if observation.native_pause.is_some())
    }

    #[cfg(feature = "brick")]
    pub(crate) fn is_alsa(&self) -> bool {
        matches!(self, Sink::Alsa { .. })
    }

    /// Actual target opened by the ALSA backend on BaseOS and PaperPlane (may be `Codec` when a busy or missing output
    /// fell back to `pipewire`), separated from the desired route. None on every other host.
    #[cfg(feature = "brick")]
    pub(crate) fn opened_target(&self) -> Option<crate::audio_target::AudioTarget> {
        match self {
            Sink::Alsa { observation, .. } => observation.opened_target.clone(),
            Sink::Pulse { .. } => None,
        }
    }

    /// Actual destination opened by the backend on BaseOS, PaperPlane and the Brick (`ui_sound::MixerOutput`).
    #[cfg(feature = "brick")]
    pub(crate) fn opened_route(&self) -> Option<Option<String>> {
        match self {
            Sink::Alsa { observation, .. } => {
                if let Some(ref target) = observation.opened_target {
                    Some(Some(target.route_key()))
                } else {
                    observation.opened_brick_route.clone()
                }
            }
            Sink::Pulse { .. } => None,
        }
    }

    /// Finish the pause fade, then leave the native Brick PCM prepared with its
    /// clock stopped. A menu needs no continuously running stream of silence.
    /// Pulse/BlueALSA retain their streaming policy. Game buffer sizes stay fixed.
    #[cfg(feature = "brick")]
    pub(crate) fn park_after_pause(&mut self) -> bool {
        let Sink::Alsa { pcm, recover, observation, .. } = self else { return false };
        let Some((drain, prepare)) = observation.native_pause else { return false };
        if pcm.is_null() { return false; }
        for operation in [drain, prepare] {
            let result = unsafe { operation(*pcm) };
            if result < 0 {
                // Preserve real PCM failures even on the pause-control path.
                if let Some(d) = &observation.writer.diagnostics { d.alsa_write_error(result as i64); }
                let failed = unsafe { recover(*pcm, result, 1) } < 0;
                if let Some(d) = &observation.writer.diagnostics { d.alsa_recover(failed); }
                return false;
            }
        }
        true
    }

    /// Blocks until the output has room; false when the stream is gone.
    pub(crate) fn write(&mut self, samples: &[i16]) -> bool {
        #[cfg(feature = "brick")]
        if self.closed() {
            return false;
        }
        match self {
            Sink::Pulse {
                stream, write, observation, ..
            } => {
                let started = observation.writer.begin();
                let mut err = 0;
                let success = unsafe { write(*stream, samples.as_ptr() as *const c_void, samples.len() * 2, &mut err) >= 0 };
                if success {
                    if let Some(d) = &observation.writer.diagnostics {
                        d.accepted_frames((samples.len() / 2) as u64);
                    }
                }
                observation.writer.finish(started, success);
                success
            }
            Sink::Alsa {
                pcm,
                writei,
                recover,
                delay,
                observation,
                ..
            } => {
                let started = observation.writer.begin();
                let success = write_alsa(*pcm, *writei, *recover, samples, observation.writer.diagnostics.as_deref());
                observation.writer.finish(started, success);
                observation.sample(*pcm, *delay);
                success
            }
        }
    }

    /// Audio written but not yet played, in µs.
    pub(crate) fn latency_us(&mut self) -> u64 {
        match self {
            Sink::Pulse { stream, latency, .. } => {
                let mut err = 0;
                unsafe { latency(*stream, &mut err) }
            }
            Sink::Alsa { pcm, delay, observation, .. } => {
                let mut frames: c_long = 0;
                let result = unsafe { delay(*pcm, &mut frames) };
                if result < 0 {
                    // The rate-control query also used to hide these failures behind a zero latency.
                    // Preserve that playback fallback, but retain every failed query in the evidence.
                    if let Some(d) = &observation.writer.diagnostics {
                        d.alsa_delay(Err(result as i64));
                    }
                    return 0;
                }
                frames.max(0) as u64 * 1_000_000 / out_rate() as u64
            }
        }
    }

    /// `write` for films and music: how many frames the driver took, and why it ended there. `wanted` is asked before every part and
    /// after every recovery of the driver; when it says no, the rest stays unwritten.
    pub(crate) fn write_while(&mut self, samples: &[i16], wanted: &dyn Fn() -> bool) -> (usize, Wrote) {
        #[cfg(feature = "brick")]
        if self.closed() {
            return (0, Wrote::Failed);
        }
        match self {
            Sink::Pulse { .. } if !wanted() => (0, Wrote::Unwanted),
            Sink::Pulse { .. } => if self.write(samples) { (samples.len() / 2, Wrote::All) } else { (0, Wrote::Failed) },
            Sink::Alsa { pcm, writei, recover, observation, .. } => {
                write_alsa_while(*pcm, *writei, *recover, samples, observation.writer.diagnostics.as_deref(), wanted)
            }
        }
    }

    /// Audio written but not yet played, in µs; None when the driver doesn't say.
    pub(crate) fn known_latency_us(&mut self) -> Option<u64> {
        #[cfg(feature = "brick")]
        if self.closed() {
            return None;
        }
        match self {
            Sink::Pulse { stream, latency, .. } => {
                let mut err = 0;
                // SAFETY: the stream is open, and this thread owns it.
                let us = unsafe { latency(*stream, &mut err) };
                (us != u64::MAX).then_some(us)
            }
            Sink::Alsa { pcm, delay, .. } => {
                let mut frames: c_long = 0;
                // SAFETY: as above.
                let result = unsafe { delay(*pcm, &mut frames) };
                (result >= 0).then(|| frames.max(0) as u64 * 1_000_000 / u64::from(out_rate()))
            }
        }
    }

    /// Throws away what is written and not yet played. False: the driver didn't confirm it, only closing the stream does then.
    pub(crate) fn discard(&mut self) -> bool {
        #[cfg(feature = "brick")]
        if self.closed() {
            return true;
        }
        match self {
            Sink::Pulse { stream, observation, .. } => {
                let mut err = 0;
                // SAFETY: the stream is open, and this thread owns it.
                observation.flush.is_some_and(|flush| unsafe { flush(*stream, &mut err) } >= 0)
            }
            Sink::Alsa { pcm, observation, .. } => {
                // SAFETY: as above.
                observation.discard.is_some_and(|(drop, prepare)| unsafe { drop(*pcm) >= 0 && prepare(*pcm) >= 0 })
            }
        }
    }
}

/// Maximum consecutive ALSA recoveries on one chunk without writing a single frame.
/// Guards against a wedged PCM after suspend returning -EPIPE/-ESTRPIPE forever even
/// when `snd_pcm_recover` returns 0, letting the writer cleanly reopen the stream.
const MAX_WRITE_RECOVERIES: u32 = 4;

fn write_alsa(pcm: *mut c_void, writei: SndWritei, recover: SndRecover, samples: &[i16], diagnostics: Option<&Diagnostics>) -> bool {
    write_alsa_while(pcm, writei, recover, samples, diagnostics, &|| true).1 == Wrote::All
}

/// Writes `samples` part by part as long as they are `wanted`, and counts the frames the driver took.
fn write_alsa_while(
    pcm: *mut c_void, writei: SndWritei, recover: SndRecover, samples: &[i16], diagnostics: Option<&Diagnostics>, wanted: &dyn Fn() -> bool,
) -> (usize, Wrote) {
    let mut rest = samples;
    let mut consecutive_recoveries = 0u32;
    while !rest.is_empty() {
        let taken = (samples.len() - rest.len()) / 2;
        if !wanted() {
            return (taken, Wrote::Unwanted);
        }
        let requested = rest.len() / 2;
        let n = unsafe { writei(pcm, rest.as_ptr() as *const c_void, requested as c_ulong) };
        if n < 0 {
            if let Some(d) = diagnostics {
                d.alsa_write_error(n as i64);
            }
            // -ENODEV: hot-unplugged USB audio device is gone; return immediately so the writer closes and reopens.
            if n == -(libc::ENODEV as c_long) {
                return (taken, Wrote::Failed);
            }
            consecutive_recoveries += 1;
            if consecutive_recoveries > MAX_WRITE_RECOVERIES {
                return (taken, Wrote::Failed);
            }
            // An xrun (-EPIPE) or a suspend (-ESTRPIPE): count even a silent successful recovery, then retry the chunk.
            let failed = unsafe { recover(pcm, n as c_int, 1) } < 0;
            if let Some(d) = diagnostics {
                d.alsa_recover(failed);
            }
            if failed {
                return (taken, Wrote::Failed);
            }
            continue;
        }
        if n == 0 {
            if let Some(d) = diagnostics {
                d.alsa_zero_write();
            }
            // No progress must reopen through the caller, rather than spin forever on this writer.
            return (taken, Wrote::Failed);
        }
        if n as usize > requested {
            if let Some(d) = diagnostics {
                d.alsa_write_error(n as i64);
            }
            return (taken, Wrote::Failed);
        }
        consecutive_recoveries = 0;
        if let Some(d) = diagnostics {
            d.accepted_frames(n as u64);
            if (n as usize) < requested {
                d.alsa_short_write();
            }
        }
        rest = &rest[n as usize * 2..];
    }
    (samples.len() / 2, Wrote::All)
}

/// The first ALSA open or setup that fails in this process, with its error (`-16` busy: another program holds the chip;
/// `-38` not implemented: e.g. a dmix on a kernel without System V IPC). A silent handheld starts with this line in the log.
/// Once per process: the UI mixer tries again at every sound.
fn alsa_failed_once(what: &str, device: &str, code: c_int) {
    static DONE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    if !DONE.swap(true, std::sync::atomic::Ordering::Relaxed) {
        eprintln!("{}", alsa_failure_line(what, device, code));
    }
}

fn alsa_failure_line(what: &str, device: &str, code: c_int) -> String {
    let why = match -code {
        16 => " (busy: another program has the sound chip)",
        38 => " (not implemented by this kernel)",
        2 => " (no such device or ALSA config)",
        _ => "",
    };
    format!("audio: ALSA could not {what} \"{device}\": error {code}{why}")
}

/// Hosts whose sound goes to the chip through the card's own ALSA setup: the log then says once which chain it opened.
#[cfg(feature = "brick")]
fn logs_alsa_chain() -> bool {
    crate::darkos::host() || crate::card_host::here()
}

/// dArkOS (docs/DARKOS.md): what ALSA built behind the device, once per program, in the log the tester sends back. Its
/// `default` is plug, softvol and a dmix at 44.1 kHz; a rate converter in that chain would be alsa-lib's linear one.
#[cfg(feature = "brick")]
fn log_alsa_chain_once(lib: &Library, pcm: *mut c_void, device: &str) {
    static DONE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    if DONE.swap(true, std::sync::atomic::Ordering::Relaxed) {
        return;
    }
    type OutOpen = unsafe extern "C" fn(*mut *mut c_void) -> c_int;
    type Dump = unsafe extern "C" fn(*mut c_void, *mut c_void) -> c_int;
    type OutString = unsafe extern "C" fn(*mut c_void, *mut *mut c_char) -> usize;
    type OutClose = unsafe extern "C" fn(*mut c_void) -> c_int;
    // SAFETY: the symbols are alsa-lib's own, used on a PCM that is open; the buffer output is closed before returning.
    let chain = unsafe {
        let (Ok(open), Ok(dump), Ok(string), Ok(close)) = (
            lib.get::<OutOpen>(b"snd_output_buffer_open"),
            lib.get::<Dump>(b"snd_pcm_dump"),
            lib.get::<OutString>(b"snd_output_buffer_string"),
            lib.get::<OutClose>(b"snd_output_close"),
        ) else { return };
        let mut out = std::ptr::null_mut();
        if open(&mut out) < 0 || out.is_null() {
            return;
        }
        let mut text = std::ptr::null_mut();
        let chain = if dump(pcm, out) >= 0 {
            let n = string(out, &mut text);
            if text.is_null() { String::new() } else { String::from_utf8_lossy(std::slice::from_raw_parts(text as *const u8, n)).into_owned() }
        } else {
            String::new()
        };
        close(out);
        chain
    };
    eprintln!("{}", alsa_chain_line(device, out_rate(), &chain));
}

/// The log line for `log_alsa_chain_once`: the device, our rate, whether ALSA converts it, and the chain's PCMs.
#[cfg(feature = "brick")]
pub(crate) fn alsa_chain_line(device: &str, rate: u32, dump: &str) -> String {
    // "Plug PCM: Soft volume PCM", "Slave: Direct Stream Mixing PCM", ...: the PCMs in the order ALSA stacked them.
    let pcms: Vec<&str> = dump
        .lines()
        .filter(|l| !l.starts_with([' ', '\t']))
        .flat_map(|l| l.strip_prefix("Slave: ").unwrap_or(l).split(": "))
        .map(str::trim)
        .filter(|p| p.contains("PCM"))
        .collect();
    let converter = dump.lines().find_map(|l| l.trim().strip_prefix("Converter: ")).map(str::trim);
    let converts = dump.contains("Rate conversion PCM");
    format!(
        "audio out: ALSA {device:?} at {rate} Hz, rate converted by ALSA: {}; chain: {}",
        if converts { format!("YES ({})", converter.unwrap_or("unknown converter")) } else { "no".into() },
        if pcms.is_empty() { "(no dump)".into() } else { pcms.join(" > ") }
    )
}

/// The ALSA name Brick/BaseOS opens following strict priority:
/// Bluetooth (`pocket_bt:DEV=<mac>`) > HDMI (`pipewire`) > USB-C audio (`pocket_usb:CARD=<N>,DEV=<D>`) > codec (`pipewire`).
/// Only a plain Bluetooth MAC goes into the name so nothing can smuggle ALSA plugin arguments.
#[cfg(feature = "brick")]
pub(crate) fn brick_device_for(route: Option<&str>, usb: Option<(u32, u32)>, hdmi: bool, env: Option<String>) -> String {
    let address = route.filter(|a| a.len() == 17 && a.bytes().enumerate().all(|(i, b)| if i % 3 == 2 { b == b':' } else { b.is_ascii_hexdigit() }));
    if let Some(a) = address {
        return format!("pocket_bt:DEV={a}");
    }
    if let Some(override_dev) = env {
        return override_dev;
    }
    if !hdmi {
        if let Some((card, dev)) = usb {
            return format!("pocket_usb:CARD={card},DEV={dev}");
        }
    }
    "pipewire".into()
}

/// PaperPlane's PCMs besides "pipewire" (its asoundrc): one mixer each on the Bluetooth loopback and on the TV's sound card.
#[cfg(feature = "brick")]
const LOOPBACK_DEVICE: &str = "pocket_loop";
#[cfg(feature = "brick")]
const HDMI_DEVICE: &str = "pocket_hdmi";

/// The ALSA name for `target`. BaseOS switches "pipewire" itself between the speaker and HDMI, PaperPlane has a name for each.
#[cfg(feature = "brick")]
fn target_device(target: &crate::audio_target::AudioTarget, paperplane: bool, env: Option<String>) -> String {
    use crate::audio_target::{AudioTarget, BtSink};
    match target {
        AudioTarget::Bluetooth(BtSink::Loopback) => LOOPBACK_DEVICE.into(),
        AudioTarget::Bluetooth(BtSink::BlueAlsa(mac)) => brick_device_for(Some(mac), None, false, env),
        AudioTarget::Hdmi if paperplane => env.unwrap_or_else(|| HDMI_DEVICE.into()),
        AudioTarget::Hdmi => brick_device_for(None, None, true, env),
        AudioTarget::Usb { card, device } => brick_device_for(None, Some((*card, *device)), false, env),
        AudioTarget::Codec => brick_device_for(None, None, false, env),
    }
}

/// Opens `device`. A USB-C DAC, the Bluetooth loopback or the TV's sound that vanished or is busy falls back at once to the
/// built-in codec ("pipewire"). The target handed back is the one really opened, so callers can tell it from the wanted one.
#[cfg(feature = "brick")]
fn open_or_codec<P>(
    device: std::ffi::CString,
    target: Option<crate::audio_target::AudioTarget>,
    mut open: impl FnMut(&std::ffi::CString) -> Option<P>,
) -> Option<(std::ffi::CString, P, Option<crate::audio_target::AudioTarget>)> {
    if let Some(pcm) = open(&device) {
        return Some((device, pcm, target));
    }
    let name = device.to_bytes();
    if !(name.starts_with(b"pocket_usb:") || name == LOOPBACK_DEVICE.as_bytes() || name == HDMI_DEVICE.as_bytes()) {
        return None;
    }
    let codec = std::ffi::CString::new("pipewire").ok()?;
    let pcm = open(&codec)?;
    Some((codec, pcm, Some(crate::audio_target::AudioTarget::Codec)))
}

/// The ALSA name the Brick opens: "pocket_bt:DEV=<address>" (its asoundrc: BlueALSA behind a software volume) while a headset is the
/// route, else the given device or "pipewire" (the chip). Only a plain Bluetooth address goes into the name: anything else could add
/// arguments, so it counts as no headset.
#[cfg(feature = "brick")]
pub(crate) fn brick_device(route: Option<&str>, env: Option<String>) -> String {
    brick_device_for(route, None, false, env)
}

#[cfg(all(test, feature = "brick"))]
mod brick_tests {
    use super::brick_device;

    #[test]
    fn the_darkos_log_says_whether_alsa_converts_our_rate() {
        // snd_pcm_dump of dArkOS's `default` (plug > softvol > dmix 44.1 kHz), as alsa-lib prints it, abridged.
        let same = "Plug PCM: Soft volume PCM\nControl: Master\nIts setup is:\n  rate         : 44100\nSlave: Direct Stream Mixing PCM\nIts setup is:\n  rate         : 44100\nSlave: Hardware PCM card 0 'rockchip,rk817-codec' device 0 subdevice 0\n";
        let line = super::alsa_chain_line("default", 44_100, same);
        assert!(line.contains("rate converted by ALSA: no"), "{line}");
        assert!(line.contains("chain: Plug PCM > Soft volume PCM > Direct Stream Mixing PCM > Hardware PCM card 0"), "{line}");
        let converted = "Plug PCM: Rate conversion PCM (44100, sformat=S16_LE)\nConverter: linear-interpolation\nProtocol version: 10002\nIts setup is:\n  rate         : 48000\nSlave: Soft volume PCM\n";
        let line = super::alsa_chain_line("default", 48_000, converted);
        assert!(line.contains("rate converted by ALSA: YES (linear-interpolation)"), "{line}");
        assert!(super::alsa_chain_line("hw:0,0", 44_100, "").ends_with("chain: (no dump)"));
    }

    #[test]
    fn the_brick_opens_its_headphones_by_address_and_nothing_odd_goes_into_the_name() {
        assert_eq!(brick_device(Some("AA:BB:CC:DD:EE:0f"), None), "pocket_bt:DEV=AA:BB:CC:DD:EE:0f");
        assert_eq!(brick_device(None, None), "pipewire", "no headset: the chip");
        assert_eq!(brick_device(None, Some("hw:0".into())), "hw:0");
        assert_eq!(brick_device(Some("AA:BB:CC:DD:EE:FF,PROFILE=sco"), None), "pipewire", "an argument smuggled in: no headset");
        assert_eq!(brick_device(Some("AA-BB-CC-DD-EE-FF"), None), "pipewire");
    }

    #[test]
    fn baseos_audio_priority_and_brick_device_selection() {
        use super::brick_device_for;
        assert_eq!(
            brick_device_for(Some("AA:BB:CC:DD:EE:FF"), Some((3, 0)), true, None),
            "pocket_bt:DEV=AA:BB:CC:DD:EE:FF",
            "Bluetooth beats HDMI and USB"
        );
        assert_eq!(
            brick_device_for(None, Some((3, 0)), true, None),
            "pipewire",
            "HDMI beats USB (.asoundrc maps pipewire -> pocket_hdmi)"
        );
        assert_eq!(
            brick_device_for(None, Some((3, 0)), false, None),
            "pocket_usb:CARD=3,DEV=0",
            "USB beats built-in codec"
        );
        assert_eq!(
            brick_device_for(None, None, false, None),
            "pipewire",
            "built-in codec fallback"
        );
        assert_eq!(
            brick_device_for(None, Some((3, 0)), false, Some("hw:0,0".into())),
            "hw:0,0",
            "explicit env override stays respected"
        );
    }

    #[test]
    fn every_target_has_its_alsa_name_on_each_host() {
        use super::target_device;
        use crate::audio_target::{AudioTarget, BtSink};
        let mac = AudioTarget::Bluetooth(BtSink::BlueAlsa("AA:BB:CC:DD:EE:FF".into()));
        let usb = AudioTarget::Usb { card: 3, device: 0 };
        for (target, name) in [(&mac, "pocket_bt:DEV=AA:BB:CC:DD:EE:FF"), (&AudioTarget::Hdmi, "pipewire"),
                               (&usb, "pocket_usb:CARD=3,DEV=0"), (&AudioTarget::Codec, "pipewire")] {
            assert_eq!(target_device(target, false, None), name, "BaseOS");
        }
        for (target, name) in [(AudioTarget::Bluetooth(BtSink::Loopback), "pocket_loop"), (AudioTarget::Hdmi, "pocket_hdmi"),
                               (AudioTarget::Codec, "pipewire")] {
            assert_eq!(target_device(&target, true, None), name, "PaperPlane");
        }
    }

    #[test]
    fn an_output_that_does_not_open_falls_back_to_the_codec_and_says_so() {
        use super::open_or_codec;
        use crate::audio_target::{AudioTarget, BtSink};
        let open = |device: &str, target: AudioTarget, works: &[&str]| {
            let mut asked = Vec::new();
            let got = open_or_codec(std::ffi::CString::new(device).unwrap(), Some(target), |name| {
                let name = name.to_str().unwrap().to_string();
                asked.push(name.clone());
                works.contains(&name.as_str()).then_some(name)
            });
            (got.map(|(device, pcm, target)| {
                assert_eq!(device.to_str().unwrap(), pcm);
                (pcm, target.unwrap())
            }), asked)
        };
        for (device, target) in [("pocket_loop", AudioTarget::Bluetooth(BtSink::Loopback)), ("pocket_hdmi", AudioTarget::Hdmi),
                                 ("pocket_usb:CARD=3,DEV=0", AudioTarget::Usb { card: 3, device: 0 })] {
            assert_eq!(open(device, target.clone(), &[device, "pipewire"]), (Some((device.into(), target.clone())), vec![device.to_string()]));
            let (got, asked) = open(device, target.clone(), &["pipewire"]);
            assert_eq!(got, Some(("pipewire".into(), AudioTarget::Codec)), "{device}");
            assert_eq!(asked, [device, "pipewire"]);
            assert_eq!(open(device, target, &[]).0, None);
        }
        // BlueALSA and the codec itself have nothing to fall back to.
        for device in ["pocket_bt:DEV=AA:BB:CC:DD:EE:FF", "pipewire"] {
            assert_eq!(open(device, AudioTarget::Codec, &[]), (None, vec![device.to_string()]));
        }
    }

    #[test]
    fn write_alsa_fails_immediately_on_enodev_without_recovery_spin() {
        use std::ffi::c_void;
        use std::os::raw::{c_int, c_long, c_ulong};
        use std::sync::atomic::{AtomicUsize, Ordering};

        static RECOVERS: AtomicUsize = AtomicUsize::new(0);
        unsafe extern "C" fn mock_writei(_: *mut c_void, _: *const c_void, _: c_ulong) -> c_long {
            -(libc::ENODEV as c_long)
        }
        unsafe extern "C" fn mock_recover(_: *mut c_void, _: c_int, _: c_int) -> c_int {
            RECOVERS.fetch_add(1, Ordering::SeqCst);
            0
        }
        RECOVERS.store(0, Ordering::SeqCst);
        let samples = [0i16; 64];
        assert!(!super::write_alsa(std::ptr::null_mut(), mock_writei, mock_recover, &samples, None));
        assert_eq!(RECOVERS.load(Ordering::SeqCst), 0, "-ENODEV must bail out immediately without calling snd_pcm_recover");
    }
}

/// Linux already sizes its queue for the selected PipeWire quantum.
pub(crate) fn minimum_queue_ms() -> u32 {
    0
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::VecDeque;

    /// BaseOS on a RG40XX-V: no sound at all and no line saying why. The first failed open names the device and the
    /// reason.
    #[test]
    fn a_failed_alsa_open_says_which_device_and_why() {
        assert_eq!(alsa_failure_line("open", "pipewire", -38), "audio: ALSA could not open \"pipewire\": error -38 (not implemented by this kernel)");
        assert!(alsa_failure_line("open", "pipewire", -16).ends_with("(busy: another program has the sound chip)"));
        assert_eq!(alsa_failure_line("set up", "pocket_bt:DEV=AA:BB:CC:DD:EE:FF", -22), "audio: ALSA could not set up \"pocket_bt:DEV=AA:BB:CC:DD:EE:FF\": error -22");
    }


    /// The log names the ALSA chain on every host whose card brings its own ALSA setup, not on ROCKNIX or a TrimUI.
    #[cfg(feature = "brick")]
    #[test]
    fn alsa_chain_is_logged_per_host() {
        crate::paperplane::check_hosts(|h| assert_eq!(logs_alsa_chain(), matches!(h, "paperplane" | "baseos" | "darkos")));
    }

    /// 27.11.2026, RG556: crackling and odd sounds at the pause menu and going into and out of a game; nothing may force a
    /// quantum there (ROCKNIX's 1024 stays), and the long ring holds its cycle.
    #[test]
    fn the_rg556_never_forces_a_quantum_and_h700_keeps_its_1024() {
        use crate::device::Model;
        assert_eq!(resolved_game_quantum(Some(Model::Rg556), None), 0);
        assert_eq!(resolved_game_quantum(Some(Model::Rg556), Some(256)), 0, "fixed-quantum policy wins over env override");
        assert_eq!(crate::audio_route::game_quantum(crate::audio_route::Output::Speaker, 0), None, "0: no force, no restore");
        assert_eq!(resolved_game_quantum(Some(Model::H700(&crate::device_model::H700_BOARDS[0])), None), 1024);
        assert_eq!(resolved_game_quantum(Some(Model::MiniV2), None), 256);
        assert_eq!(resolved_game_quantum(Some(Model::MiniV2), Some(512)), 512);
        assert_eq!(resolved_game_quantum(None, None), 256);
        assert!(!crate::audio_route::short_quantum(Some(1024)), "ROCKNIX's 1024 takes the cycle ring");
    }

    #[test]
    fn h700_pcm_holds_a_graph_cycle_and_two_writer_chunks() {
        let quantum = default_game_quantum(true);
        assert!(!crate::audio_route::short_quantum(Some(quantum)), "the short ring cannot hold this cycle");
        let pcm_frames = cycle_latency_us(true) as usize * out_rate() as usize / 1_000_000;
        assert!(pcm_frames >= quantum as usize + 2 * crate::audio::CHUNK_FRAMES, "PCM must fit a graph cycle plus two writer chunks");
        assert!(pcm_frames >= quantum as usize * 2, "H700 PCM must hold two graph cycles");
        assert!(crate::audio_route::short_quantum(Some(default_game_quantum(false))), "other devices retain the measured small cycle");
    }

    struct FakePcm {
        writes: VecDeque<c_long>,
        recover_result: c_int,
        recover_silent: Vec<c_int>,
        write_calls: usize,
        delay_result: c_int,
        delay_frames: c_long,
        avail_result: c_long,
    }
    impl FakePcm {
        fn new(writes: &[c_long]) -> Self {
            Self {
                writes: writes.iter().copied().collect(),
                recover_result: 0,
                recover_silent: Vec::new(),
                write_calls: 0,
                delay_result: 0,
                delay_frames: 120,
                avail_result: 360,
            }
        }
    }
    unsafe extern "C" fn writei(pcm: *mut c_void, _: *const c_void, frames: c_ulong) -> c_long {
        let state = unsafe { &mut *pcm.cast::<FakePcm>() };
        state.write_calls += 1;
        state.writes.pop_front().unwrap_or(frames as c_long)
    }
    unsafe extern "C" fn recover(pcm: *mut c_void, _: c_int, silent: c_int) -> c_int {
        let state = unsafe { &mut *pcm.cast::<FakePcm>() };
        state.recover_silent.push(silent);
        state.recover_result
    }
    unsafe extern "C" fn delay(pcm: *mut c_void, frames: *mut c_long) -> c_int {
        let state = unsafe { &mut *pcm.cast::<FakePcm>() };
        unsafe {
            *frames = state.delay_frames;
        }
        state.delay_result
    }
    unsafe extern "C" fn avail(pcm: *mut c_void) -> c_long {
        unsafe { (*pcm.cast::<FakePcm>()).avail_result }
    }
    unsafe extern "C" fn close(_: *mut c_void) -> c_int {
        0
    }
    fn sink(state: &mut FakePcm, diagnostics: &Arc<Diagnostics>) -> Sink {
        let observation = Observation {
            avail: Some(avail),
            rate: Some(44100),
            buffer: Some(2048),
            period: Some(512),
            ..Observation::default()
        };
        let mut sink = Sink::Alsa {
            _lib: None,
            pcm: std::ptr::from_mut(state).cast(),
            writei,
            recover,
            delay,
            close,
            ring: Ring::Short,
            observation,
        };
        sink.observe(Arc::clone(diagnostics));
        sink
    }

    /// ALSA prints nothing with silent=1; the old producer-only summary still said zero underruns.
    /// The same accepted chunk and later reopen must retain evidence of that successful recovery.
    #[test]
    fn silent_epipe_recovery_is_counted_and_survives_reopen() {
        let diagnostics = Arc::new(Diagnostics::default());
        let mut state = FakePcm::new(&[-32, 2, 2]);
        {
            let mut sink = sink(&mut state, &diagnostics);
            assert!(sink.write(&[100; 8]));
        }
        assert_eq!(state.recover_silent, [1]);
        let mut next_state = FakePcm::new(&[]);
        {
            let mut sink = sink(&mut next_state, &diagnostics);
            assert!(sink.write(&[100; 8]));
        }
        let snapshot = diagnostics.snapshot();
        let alsa = snapshot.alsa.unwrap();
        assert_eq!(snapshot.opens, 2);
        assert_eq!(snapshot.write_frames, 8);
        assert_eq!(snapshot.write_chunks, 2);
        assert_eq!(alsa.xrun_errors, 1);
        assert_eq!(alsa.write_errors, 1);
        assert_eq!(alsa.recover_calls, 1);
        assert_eq!(alsa.recover_failures, 0);
        assert_eq!(alsa.short_writes, 1);
        assert_eq!(alsa.pcm_rate, Some(44100)); // Negotiated value can differ from OUT_RATE.
        assert_eq!(alsa.buffer_frames, Some(2048));
        assert_eq!(alsa.period_frames, Some(512));
        assert_eq!(alsa.delay_frames.samples, 2);
        assert_eq!(alsa.avail_frames.latest, Some(360));
    }

    #[test]
    fn failed_recovery_and_queries_are_visible_without_inventing_zero_delay() {
        let diagnostics = Arc::new(Diagnostics::default());
        let mut state = FakePcm::new(&[-32]);
        state.recover_result = -5;
        state.delay_result = -32;
        state.avail_result = -32;
        let mut sink = sink(&mut state, &diagnostics);
        assert!(!sink.write(&[100; 8]));
        let snapshot = diagnostics.snapshot();
        let alsa = snapshot.alsa.unwrap();
        assert_eq!(snapshot.write_failures, 1);
        assert_eq!(snapshot.write_frames, 0);
        assert_eq!(alsa.recover_calls, 1);
        assert_eq!(alsa.recover_failures, 1);
        assert_eq!(alsa.xrun_errors, 1);
        assert_eq!(alsa.query_xrun_errors, 2); // Two error observations, not two extra physical xruns.
        assert_eq!(alsa.delay_frames.failures, 1);
        assert_eq!(alsa.avail_frames.failures, 1);
        assert_eq!(alsa.delay_frames.latest, None);
        assert_eq!(alsa.avail_frames.latest, None);
    }

    #[test]
    fn zero_progress_fails_once_instead_of_spinning_on_the_writer() {
        let diagnostics = Arc::new(Diagnostics::default());
        let mut state = FakePcm::new(&[0]);
        {
            let mut sink = sink(&mut state, &diagnostics);
            assert!(!sink.write(&[100; 8]));
        }
        assert_eq!(state.write_calls, 1);
        let snapshot = diagnostics.snapshot();
        assert_eq!(snapshot.write_failures, 1);
        assert_eq!(snapshot.alsa.unwrap().zero_writes, 1);
    }

    #[test]
    fn rate_control_delay_failures_are_counted_between_periodic_samples() {
        let diagnostics = Arc::new(Diagnostics::default());
        let mut state = FakePcm::new(&[]);
        let mut sink = sink(&mut state, &diagnostics);
        assert!(sink.write(&[100; 8]));
        state.delay_result = -32;
        assert_eq!(sink.latency_us(), 0); // Existing playback fallback remains unchanged.
        let alsa = diagnostics.snapshot().alsa.unwrap();
        assert_eq!(alsa.delay_frames.samples, 1);
        assert_eq!(alsa.delay_frames.failures, 1);
        assert_eq!(alsa.delay_frames.latest, Some(120));
        assert_eq!(alsa.query_xrun_errors, 1);
        assert_eq!(alsa.recover_calls, 0);
    }

    #[test]
    fn a_film_counts_what_the_driver_took_and_stops_when_its_sound_is_no_longer_wanted() {
        use std::cell::Cell;
        let diagnostics = Arc::new(Diagnostics::default());
        let write = |writes: &[c_long], stop_after: usize| {
            let mut state = FakePcm::new(writes);
            let asked = Cell::new(0);
            let got = sink(&mut state, &diagnostics).write_while(&[100; 20], &|| {
                asked.set(asked.get() + 1);
                asked.get() <= stop_after
            });
            (got, state.write_calls)
        };
        let always = usize::MAX;
        assert_eq!(write(&[3, 7], always), ((10, Wrote::All), 2));
        assert_eq!(write(&[3, -19], always), ((3, Wrote::Failed), 2), "what it took before the device went counts");
        assert_eq!(write(&[3, 0], always), ((3, Wrote::Failed), 2));
        assert_eq!(write(&[3, 7], 1), ((3, Wrote::Unwanted), 1), "between two parts");
        assert_eq!(write(&[-32, 10], 1), ((0, Wrote::Unwanted), 1), "after a recovery");
        assert_eq!(write(&[10], 0), ((0, Wrote::Unwanted), 0));
    }

    #[test]
    fn a_film_hears_that_the_latency_is_unknown_and_not_that_it_is_zero() {
        let diagnostics = Arc::new(Diagnostics::default());
        let mut state = FakePcm::new(&[]);
        let mut sink = sink(&mut state, &diagnostics);
        assert_eq!(sink.known_latency_us(), Some(120 * 1_000_000 / u64::from(out_rate())));
        state.delay_result = -32;
        assert_eq!(sink.known_latency_us(), None);
        assert_eq!(sink.latency_us(), 0, "a game's rate control still gets its zero");
    }

    #[test]
    fn only_a_driver_that_confirms_it_has_thrown_the_sound_away() {
        unsafe extern "C" fn works(_: *mut c_void) -> c_int { 0 }
        unsafe extern "C" fn fails(_: *mut c_void) -> c_int { -5 }
        let diagnostics = Arc::new(Diagnostics::default());
        let mut state = FakePcm::new(&[]);
        let mut sink = sink(&mut state, &diagnostics);
        let mut with = |calls: Option<(SndControl, SndControl)>| {
            let Sink::Alsa { observation, .. } = &mut sink else { unreachable!() };
            observation.discard = calls;
            sink.discard()
        };
        assert!(with(Some((works, works))));
        assert!(!with(Some((fails, works))) && !with(Some((works, fails))) && !with(None));
    }

    #[test]
    fn wedged_post_suspend_xrun_storm_fails_out_for_reopen_instead_of_spinning_forever() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        struct StuckPcm {
            write_calls: Arc<AtomicUsize>,
            recover_calls: Arc<AtomicUsize>,
        }
        unsafe extern "C" fn stuck_writei(pcm: *mut c_void, _: *const c_void, _: c_ulong) -> c_long {
            let state = unsafe { &*pcm.cast::<StuckPcm>() };
            let n = state.write_calls.fetch_add(1, Ordering::Relaxed) + 1;
            // Alternate -ESTRPIPE (-86) and -EPIPE (-32) as a wedged post-suspend PCM can do.
            if n % 2 == 1 { -86 } else { -32 }
        }
        unsafe extern "C" fn stuck_recover(pcm: *mut c_void, _: c_int, _: c_int) -> c_int {
            unsafe { (*pcm.cast::<StuckPcm>()).recover_calls.fetch_add(1, Ordering::Relaxed) };
            0
        }
        unsafe extern "C" fn stuck_delay(_: *mut c_void, frames: *mut c_long) -> c_int {
            unsafe { *frames = 0 };
            0
        }
        unsafe extern "C" fn stuck_close(pcm: *mut c_void) -> c_int {
            drop(unsafe { Box::from_raw(pcm.cast::<StuckPcm>()) });
            0
        }
        let diagnostics = Arc::new(Diagnostics::default());
        let write_calls = Arc::new(AtomicUsize::new(0));
        let recover_calls = Arc::new(AtomicUsize::new(0));
        let pcm = Box::into_raw(Box::new(StuckPcm {
            write_calls: Arc::clone(&write_calls),
            recover_calls: Arc::clone(&recover_calls),
        }))
        .cast();
        let mut s = Sink::Alsa {
            _lib: None,
            pcm,
            writei: stuck_writei,
            recover: stuck_recover,
            delay: stuck_delay,
            close: stuck_close,
            ring: Ring::Short,
            observation: Observation::default(),
        };
        s.observe(Arc::clone(&diagnostics));
        // Run on a helper thread with a bounded wait so a regression (infinite spin) fails fast and soundly.
        let (tx, rx) = std::sync::mpsc::channel();
        let handle = std::thread::spawn(move || {
            let ok = s.write(&[100; 8]);
            drop(s);
            let _ = tx.send(ok);
        });
        let ok = rx.recv_timeout(Duration::from_millis(500)).expect("write_alsa hung in an endless ALSA recovery storm");
        handle.join().unwrap();
        assert!(!ok, "a wedged PCM must fail so the writer reopens the stream");
        assert_eq!(write_calls.load(Ordering::Relaxed), MAX_WRITE_RECOVERIES as usize + 1);
        assert_eq!(recover_calls.load(Ordering::Relaxed), MAX_WRITE_RECOVERIES as usize);
        let alsa = diagnostics.snapshot().alsa.unwrap();
        assert_eq!(alsa.recover_calls, u64::from(MAX_WRITE_RECOVERIES));
        assert_eq!(alsa.write_errors, u64::from(MAX_WRITE_RECOVERIES) + 1);
    }

    #[test]
    fn forward_progress_resets_the_consecutive_alsa_recovery_limit() {
        let diagnostics = Arc::new(Diagnostics::default());
        // Three recoveries, then 2 frames written, then three more recoveries, then the remaining 2 frames.
        let mut state = FakePcm::new(&[-86, -32, -32, 2, -32, -32, -32, 2]);
        let mut s = sink(&mut state, &diagnostics);
        assert!(s.write(&[100; 8]), "recoveries separated by real frame progress must succeed");
        let alsa = diagnostics.snapshot().alsa.unwrap();
        assert_eq!(alsa.recover_calls, 6);
        assert_eq!(diagnostics.snapshot().write_frames, 4);
    }
}
