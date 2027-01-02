//! Where the sound goes, the Pocket's speaker or a Bluetooth sink (headphones, a speaker), and the PipeWire quantum
//! that suits it (docs/HOST.md "Bluetooth audio").
//!
//! - pocket-core normally lowers PipeWire's graph quantum from ROCKNIX's 1024 frames to 256 while a game plays;
//!   H700 keeps a 1024-frame cycle for scheduling headroom. This gives a short way to the speaker (`audio::GAME_QUANTUM`). A Bluetooth sink (`bluez_output.*`) is a driver of its own in the
//!   graph (PipeWire's bluez5 `media-sink.c`: `node.driver = true`) and sends A2DP packets whose size has nothing to
//!   do with the quantum ("the quantum and packet size aren't correlated"); its delay is "packet delay + codec
//!   internal delay + transport delay" and "doesn't depend on the quantum". So 256 gains nothing there and only makes
//!   the graph wake four times as often, with crackles when a cycle comes late; on Bluetooth ROCKNIX's quantum stays.
//!   On H700 that is no forced quantum at all (no `/usr/sbin/quantum`, `restore_quantum` sets 0): PipeWire derives
//!   512 frames from pocket-core's ALSA period. The codec is chosen per headphone in `bt_latency`.
//! - The default sink is what `pw-metadata -n default 0 default.audio.sink` says (about 11 ms on the Mini V2 under
//!   load). It is asked only when the kernel has a Bluetooth connection (`/sys/class/bluetooth/hci0:<handle>`, one per
//!   link, added and removed by the kernel's `hci_conn_add_sysfs`/`hci_conn_del_sysfs`): without one no Bluetooth
//!   sink can exist, and reading a directory costs microseconds. Missing data (no `pw-metadata`, it fails, odd
//!   output) counts as the speaker, which is what pocket-core did before.
//! - [`Keeper`]: a thread per game that sets the quantum for the output, follows a change while the game runs (every
//!   [`CHECK_EVERY`] it looks at the connections; for [`SETTLE`] after one came or went it asks for the default sink,
//!   since the sink appears a few seconds after the link), sets it again after a wake, and puts ROCKNIX's back at the
//!   end unless the next game keeps it (`keep`). Nothing of this runs on the emulation or UI thread, and none of it
//!   before the game's first frame: `Audio::open` only starts the thread.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Where PipeWire's default sink plays.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Output {
    /// The Pocket's own speaker (or anything that isn't Bluetooth: a USB or HDMI sink, or nothing known).
    Speaker,
    /// A Bluetooth sink: headphones or a speaker.
    Bluetooth,
}

/// The node name of the default sink in `pw-metadata -n default 0 default.audio.sink`'s output, e.g.
/// `update: id:0 key:'default.audio.sink' value:'{"name":"bluez_output.AA_BB.1"}' type:'Spa:String:JSON'`.
/// None for anything else (no such line, `default.configured.audio.sink` only, no name in the value).
pub fn default_sink_name(out: &str) -> Option<&str> {
    out.lines().find_map(|line| {
        let value = line.split_once("key:'default.audio.sink'")?.1.trim_start().strip_prefix("value:'")?;
        let value = &value[..value.find('\'')?];
        let name = value.split_once("\"name\"")?.1.trim_start().strip_prefix(':')?.trim_start().strip_prefix('"')?;
        let name = &name[..name.find('"')?];
        (!name.is_empty()).then_some(name)
    })
}

/// The output a sink plays on: Bluetooth for bluez5's sinks, the speaker for any other or none.
pub fn output_of(sink: Option<&str>) -> Output {
    match sink {
        Some(name) if name.starts_with("bluez_output.") => Output::Bluetooth,
        _ => Output::Speaker,
    }
}

/// Where the sound goes, as Quick settings tells it beside Volume (`sound_of`, read on a worker by `Hw::sound`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Sound {
    Speaker,
    /// The wired jack: the codec's `HiFi__Headphones__sink`.
    Headphones,
    Usb,
    Hdmi,
    /// A Bluetooth sink, with the device's name when BlueZ gave one.
    Bluetooth(Option<String>),
    /// PipeWire didn't say (no `pw-metadata` and no `pactl`, or no default sink): the row says so.
    Unknown,
}

impl Sound {
    /// Classifies this Quick settings sound destination into a [`RouteKind`].
    pub fn route_kind(&self) -> RouteKind {
        match self {
            Sound::Speaker => RouteKind::Speaker,
            Sound::Headphones => RouteKind::WiredHeadphones,
            Sound::Usb => RouteKind::UsbHeadphones,
            Sound::Hdmi => RouteKind::ExternalDisplay,
            Sound::Bluetooth(_) => RouteKind::BluetoothHeadphones,
            Sound::Unknown => RouteKind::Unknown,
        }
    }
}

/// Where the default sink `sink` plays. The wired jack is a sink of its own in ROCKNIX's UCM profile
/// (`..HiFi__Headphones__sink` next to `..HiFi__Speaker__sink`); it is the default only when something made it so.
pub fn sound_of(sink: Option<&str>) -> Sound {
    let Some(name) = sink else { return Sound::Unknown };
    let lower = name.to_ascii_lowercase();
    if lower.starts_with("bluez_output.") {
        Sound::Bluetooth(None)
    } else if lower.contains(".usb-") || lower.starts_with("alsa_output.usb") {
        Sound::Usb
    } else if lower.contains("hdmi") || lower.contains("displayport") {
        Sound::Hdmi
    } else if lower.contains("headphone") {
        Sound::Headphones
    } else {
        Sound::Speaker
    }
}

/// The device address of a `bluez_output.AC_80_0A_12_34_56.1` node, "AC:80:0A:12:34:56".
pub fn sink_address(sink: &str) -> Option<String> {
    let id = sink.strip_prefix("bluez_output.")?.split('.').next()?;
    let parts: Vec<&str> = id.split('_').collect();
    (parts.len() == 6 && parts.iter().all(|p| p.len() == 2 && p.bytes().all(|b| b.is_ascii_hexdigit())))
        .then(|| parts.join(":").to_ascii_uppercase())
}

/// The name PipeWire gives a node, from `pactl get-default-sink`'s one line.
fn pactl_default_sink(out: &str) -> Option<&str> {
    out.lines().map(str::trim).find(|l| !l.is_empty())
}

/// Where the sound goes now: two small helpers (and `bluetoothctl info` for a Bluetooth sink's name), so call it from
/// a worker, never the UI thread.
pub fn sound_now() -> Sound {
    let query = || -> Option<(String, bool)> {
        if let Some(s) = Real.default_sink() {
            return Some((s, false));
        }
        let out = crate::proc::run_with_timeout(std::process::Command::new("pactl").arg("get-default-sink"), crate::proc::HELPER)
            .ok()
            .filter(|o| o.status.success())?;
        pactl_default_sink(&String::from_utf8_lossy(&out.stdout)).map(|s| (s.to_string(), true))
    };
    #[allow(unused_mut)]
    let mut found = query();
    #[cfg(target_os = "linux")]
    {
        let note = |from_pactl: bool| {
            #[cfg(feature = "brick")]
            if native_alsa_host() {
                return;
            }
            note_pipewire_healthy_for(if from_pactl { PipeWireHealth::Pulse } else { PipeWireHealth::Graph });
        };
        if let Some((_, from_pactl)) = found {
            note(from_pactl);
        } else if recover_pipewire_if_dead("audio-route") {
            found = query();
            if let Some((_, from_pactl)) = found {
                note(from_pactl);
            }
        }
    }
    let sink = found.map(|(s, _)| s);
    match sound_of(sink.as_deref()) {
        Sound::Bluetooth(_) => Sound::Bluetooth(sink.as_deref().and_then(sink_address).and_then(|a| bluetooth_name(&a))),
        other => other,
    }
}

fn bluetooth_name(address: &str) -> Option<String> {
    let bt = ["/usr/bin/bluetoothctl", "/bin/bluetoothctl"].into_iter().find(|p| std::path::Path::new(p).exists())?;
    let out = crate::proc::run_with_timeout(std::process::Command::new(bt).args(["info", address]), crate::proc::HELPER).ok()?;
    crate::bluetooth::parse_info(&String::from_utf8_lossy(&out.stdout)).and_then(|d| d.name)
}

/// The quantum a game sets for `output`: `configured` (`POCKET_CORE_QUANTUM`, 256 by default) on the speaker, none on
/// Bluetooth (ROCKNIX's stays) or when it is 0.
pub fn game_quantum(output: Output, configured: u32) -> Option<u32> {
    (output == Output::Speaker && configured > 0).then_some(configured)
}

/// A short ALSA ring is allowed only for the small graph cycle it was measured with. A larger
/// configured quantum (including H700's 512) needs the cycle ring and queue from the first open.
pub(crate) fn short_quantum(quantum: Option<u32>) -> bool {
    quantum.is_some_and(|q| q > 0 && q <= SMALL_MAX)
}

/// The Bluetooth links among the names in `/sys/class/bluetooth` (`hci0:3585`; the adapters themselves, `hci0`, are
/// not links), sorted.
pub fn connections(names: impl IntoIterator<Item = String>) -> Vec<String> {
    let link = |n: &str| {
        n.split_once(':').is_some_and(|(hci, handle)| {
            hci.strip_prefix("hci").is_some_and(|i| !i.is_empty() && i.bytes().all(|b| b.is_ascii_digit()))
                && !handle.is_empty()
                && handle.bytes().all(|b| b.is_ascii_digit())
        })
    };
    let mut v: Vec<String> = names.into_iter().filter(|n| link(n)).collect();
    v.sort();
    v
}

/// Whether the default sink has to be asked: when there is a Bluetooth link, or the links couldn't be read (None).
fn may_be_bluetooth(links: &Option<Vec<String>>) -> bool {
    links.as_ref().is_none_or(|l| !l.is_empty())
}

/// How often a running game looks at the Bluetooth links.
pub const CHECK_EVERY: Duration = Duration::from_secs(2);
/// How long after a link came or went the default sink is asked at every check: WirePlumber makes a new Bluetooth
/// sink the default only once its audio profile is connected, a few seconds after the link.
pub const SETTLE: Duration = Duration::from_secs(16);

/// What the keeper reads and changes on the system; the tests give a fake.
pub trait System: Send + 'static {
    /// The names of the links in `/sys/class/bluetooth`, None when it can't be read.
    fn connections(&self) -> Option<Vec<String>>;
    /// The default sink's node name, None when `pw-metadata` is missing, fails or says something else.
    fn default_sink(&self) -> Option<String>;
    /// Forces the quantum; whether it worked.
    fn force(&self, frames: u32) -> bool;
    /// Puts ROCKNIX's quantum back.
    fn restore(&self);
}

/// The real system: sysfs, `pw-metadata`, `audio::force_quantum` and `audio::restore_quantum`.
pub struct Real;

/// The card runs its own BlueZ service, which names the connected headset in `$BRICK_RUN/bt-audio` (the route file), and
/// has no PipeWire: the standalone Brick and BaseOS on the H700 (`deploy/baseos/hwroot/usr/bin/brick-bluetooth`).
#[cfg(feature = "brick")]
pub fn route_file_host() -> bool {
    crate::device::brick() || crate::baseos::host()
}

/// No PipeWire and no systemd sound service at all: the sound goes straight to ALSA (the route-file hosts and dArkOS).
/// PipeWire recovery, quantum and `pw-metadata` work is skipped there; a stream to ALSA's "pipewire" name is the chip.
#[cfg(feature = "brick")]
pub fn native_alsa_host() -> bool {
    route_file_host() || crate::darkos::host() || crate::paperplane::host()
}

/// Cache for [`digital_route_gain_for`]: keyed by the concrete route / USB connection key plus
/// live mute, volume percentage, and softvol marker state so external `volume mute` / `volume 0`
/// takes effect on the very next PCM block even while the cache is warm and positive.
#[cfg(feature = "brick")]
static DIGITAL_GAIN_CACHE: std::sync::Mutex<Option<(std::time::Instant, String, bool, Option<u8>, bool, f32)>> =
    std::sync::Mutex::new(None);

/// Drops any cached digital route gain immediately (called on route transitions, stream opens,
/// and when `volume restore` starts/completes).
#[cfg(feature = "brick")]
pub fn invalidate_digital_route_gain_cache() {
    if let Ok(mut guard) = DIGITAL_GAIN_CACHE.lock() {
        *guard = None;
    }
}

/// The TV's sound on BaseOS goes straight to the HDMI PCM (`hw:ahubhdmi,0`), which has no mixer: the volume shim only
/// switches the speaker's codec off there. So the samples themselves carry the volume and mute while the route note
/// (`$BASEOS_RUN/audio-route`, written by baseos-hdmi) says `ahubhdmi`: the same curve as the speaker's (0 dB at 100 %,
/// 1.5 dB a lineout step down to -22.5 dB at 50 %, 0.74 dB a percent below), true zeros when muted or at 0 %.
/// On USB-C audio, mute/0 % are ALWAYS digital zeros (even for hardware-mixer DACs), and every new USB attachment
/// stays silent (0.0) until `volume` confirms mixer initialization for that exact connection in `$RUN/usb-mixer`.
/// PaperPlane's HDMI PCM has no mixer either ([`paperplane_gain_in`]).
/// 1.0 on the speaker, on Bluetooth (BlueALSA and PaperPlane's relay have their own control), and on every other host.
#[cfg(feature = "brick")]
pub fn digital_route_gain() -> f32 {
    digital_route_gain_for(None)
}

/// Same as [`digital_route_gain`], bound to the stream's actually opened target when known.
#[cfg(feature = "brick")]
pub fn digital_route_gain_for(opened: Option<&crate::audio_target::AudioTarget>) -> f32 {
    let env = |k: &str, d: &str| std::path::PathBuf::from(std::env::var(k).ok().filter(|v| !v.is_empty()).unwrap_or_else(|| d.into()));
    if crate::paperplane::host() {
        let on_tv = match opened {
            Some(target) => *target == crate::audio_target::AudioTarget::Hdmi,
            None => crate::audio_target::active_target() == Some(crate::audio_target::AudioTarget::Hdmi),
        };
        // The codec's mixer or the relay has the level: scaling here as well would lower the sound twice.
        return if on_tv { paperplane_gain_in(&env("BRICK_STATE", "/storage/.config/pocket-ui"), &env("XDG_RUNTIME_DIR", "/run/pocket-ui")) } else { 1.0 };
    }
    if !crate::baseos::host() {
        return 1.0;
    }
    let run = env("BASEOS_RUN", "/tmp/pocket-ui-baseos");
    let state = env("BASEOS_STATE", "/tmp");
    let live_usb = crate::baseos::usb_audio_card();
    let cache_key = match opened {
        Some(crate::audio_target::AudioTarget::Codec) => return 1.0,
        Some(crate::audio_target::AudioTarget::Bluetooth(_)) => return 1.0,
        Some(crate::audio_target::AudioTarget::Hdmi) => "hdmi".to_string(),
        Some(crate::audio_target::AudioTarget::Usb { card, device }) => match &live_usb {
            Some(u) if u.card == *card && u.device == *device => format!("usb:{}", u.conn_key),
            // Stream is opened on a USB card that is already gone: silence immediately.
            _ => return 0.0,
        },
        None => match &live_usb {
            Some(u) => format!("live:usb:{}", u.conn_key),
            None => "live:non-usb".to_string(),
        },
    };
    // Always check mute flag and volume level fresh BEFORE returning any cached positive gain so an
    // external `volume mute` or `volume 0` silences the very next PCM block immediately.
    let muted = state.join("baseos-muted").exists();
    let pct = read_baseos_volume(&state);
    let has_softvol = live_usb.is_some() && run.join("usb-softvol").exists();
    if muted || pct == Some(0) {
        let mut cache = DIGITAL_GAIN_CACHE.lock().unwrap_or_else(|e| e.into_inner());
        *cache = Some((std::time::Instant::now(), cache_key, muted, pct, has_softvol, 0.0));
        return 0.0;
    }
    let mut cache = DIGITAL_GAIN_CACHE.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((at, ref key, cached_muted, cached_pct, cached_softvol, g)) = *cache {
        // Never cache 0.0 on USB for 100 ms so confirmed mixer init unmutes promptly; keep short 100 ms
        // cache only while route key, live mute, volume level, and softvol marker all still match.
        let ttl = if key.contains("usb:") && g == 0.0 {
            std::time::Duration::from_millis(5)
        } else {
            std::time::Duration::from_millis(100)
        };
        if *key == cache_key
            && cached_muted == muted
            && cached_pct == pct
            && cached_softvol == has_softvol
            && at.elapsed() < ttl
        {
            return g;
        }
    }
    let g = match opened {
        Some(crate::audio_target::AudioTarget::Hdmi) => hdmi_gain(pct, muted),
        Some(crate::audio_target::AudioTarget::Usb { .. }) => usb_route_gain_in(&run, &state, live_usb.as_ref()),
        _ => route_gain_in_with(&run, &state, live_usb.as_ref()),
    };
    *cache = Some((std::time::Instant::now(), cache_key, muted, pct, has_softvol, g));
    g
}

/// PaperPlane's sound over HDMI, from the files its `volume` script keeps: the saved level in `state`, true zeros at 0 %
/// or while `muted` lies in `run`. While `volume` holds the headphones' level, the level of the other outputs waits in
/// `volume-speaker`. No valid level: the script's own 5 %.
#[cfg(feature = "brick")]
fn paperplane_gain_in(state: &std::path::Path, run: &std::path::Path) -> f32 {
    let saved = std::fs::read_to_string(state.join("volume-speaker")).or_else(|_| std::fs::read_to_string(state.join("volume")));
    let pct = saved.ok().and_then(|v| v.trim().parse::<u8>().ok()).filter(|p| *p <= 100).unwrap_or(5);
    hdmi_gain(Some(pct), run.join("muted").exists())
}

#[cfg(feature = "brick")]
pub(crate) fn read_baseos_volume(state: &std::path::Path) -> Option<u8> {
    std::fs::read_to_string(state.join("baseos-volume"))
        .ok()
        .and_then(|v| v.trim().parse::<u32>().ok())
        .map(|p| p.min(100) as u8)
}

/// Evaluates USB-C gain strictly bound to `usb.conn_key`:
/// 1. Mute or 0 % ALWAYS produces digital 0.0 (before any hardware-mixer exception).
/// 2. Confirmed `hw <conn_key>` in `$RUN/usb-mixer` (without `$RUN/usb-softvol`) returns 1.0.
/// 3. Confirmed `softvol <conn_key>` in `$RUN/usb-mixer` scales by the logarithmic volume curve.
/// 4. Missing, unreadable, or mismatched `$RUN/usb-mixer` (uninitialized or different USB DAC)
///    returns 0.0 so new USB streams stay silent until mixer initialization completes.
#[cfg(feature = "brick")]
pub(crate) fn usb_route_gain_in(run: &std::path::Path, state: &std::path::Path, usb: Option<&crate::baseos::UsbAudioCard>) -> f32 {
    let Some(usb) = usb else {
        return 0.0;
    };
    let muted = state.join("baseos-muted").exists();
    let pct = read_baseos_volume(state);
    if muted || pct == Some(0) {
        return 0.0;
    }
    match crate::baseos::usb_mixer_mode(run, &usb.conn_key).as_deref() {
        Some("hw") if !run.join("usb-softvol").exists() => 1.0,
        Some(_) => hdmi_gain(pct, muted),
        None => 0.0,
    }
}

/// [`digital_route_gain`] for the route note in `run` and the volume files in `state`.
/// Scales samples for HDMI (`ahubhdmi`) and enforces mute/0%/mixer-init protection on USB-C DACs.
#[cfg(feature = "brick")]
fn route_gain_in(run: &std::path::Path, state: &std::path::Path) -> f32 {
    let usb = crate::baseos::usb_audio_card();
    route_gain_in_with(run, state, usb.as_ref())
}

#[cfg(feature = "brick")]
fn route_gain_in_with(run: &std::path::Path, state: &std::path::Path, usb: Option<&crate::baseos::UsbAudioCard>) -> f32 {
    if brick_route_in(run).is_some() {
        return 1.0;
    }
    let route = std::fs::read_to_string(run.join("audio-route")).unwrap_or_default();
    if route.trim() == "ahubhdmi" {
        return hdmi_gain(read_baseos_volume(state), state.join("baseos-muted").exists());
    }
    if let Some(card) = usb {
        return usb_route_gain_in(run, state, Some(card));
    }
    1.0
}

/// The speaker's curve (deploy/baseos/hwroot/usr/bin/volume) as a linear factor; no saved level yet: the shim's 60 %.
#[cfg(feature = "brick")]
fn hdmi_gain(pct: Option<u8>, muted: bool) -> f32 {
    let pct = u32::from(pct.unwrap_or(60));
    if muted || pct == 0 {
        return 0.0;
    }
    let db = if pct >= 50 {
        let lo = (pct * 31 + 50) / 100;
        -1.5 * (31.0 - lo as f32)
    } else {
        -22.5 - 0.74 * (50 - pct) as f32
    };
    10f32.powf(db / 20.0)
}

/// One open stream holds the sound chip: BaseOS's ALSA has no dmix (its kernel has no System V IPC, deploy/baseos/asoundrc),
/// so the pause menu's sounds can only play once the game's stream is closed, and a game only opens once the menu's is.
/// The Brick mixes through dmix and keeps its stream open across a pause.
#[cfg(feature = "brick")]
pub fn exclusive_pcm_host() -> bool {
    crate::baseos::host()
}

/// The Brick has no PipeWire: its Bluetooth service writes the headset's address to `$BRICK_RUN/bt-audio` while the sound goes
/// to it (BlueALSA behind ALSA's "pipewire" name, `deploy/brick/hwroot/usr/bin/brick-bluetooth`). That file is the "link" and the
/// "default sink" here, so the keeper follows a headset as it does PipeWire's.
#[cfg(feature = "brick")]
pub fn brick_route() -> Option<String> {
    brick_route_in(std::path::Path::new(&std::env::var("BRICK_RUN").unwrap_or_else(|_| "/tmp/pocket-ui".into())))
}

#[cfg(feature = "brick")]
fn brick_route_in(run: &std::path::Path) -> Option<String> {
    let text = std::fs::read_to_string(run.join("bt-audio")).ok()?;
    let address = text.trim();
    crate::baseos::valid_bt_mac(address).then(|| address.to_string())
}

/// The sink name `output_of` reads as Bluetooth, for the Brick's route file's address.
#[cfg(feature = "brick")]
pub fn brick_sink(address: &str) -> String {
    format!("bluez_output.{}.1", address.replace(':', "_"))
}

/// The sink name for PaperPlane's Bluetooth loopback. It has no address: the relay picks the headphones.
#[cfg(feature = "brick")]
const LOOPBACK_SINK: &str = "bluez_output.loopback";

/// The sink name `sound_of` reads `target` from.
#[cfg(feature = "brick")]
fn target_sink(target: &crate::audio_target::AudioTarget, paperplane: bool) -> String {
    use crate::audio_target::{AudioTarget, BtSink};
    match target {
        AudioTarget::Bluetooth(BtSink::BlueAlsa(mac)) => brick_sink(mac),
        AudioTarget::Bluetooth(BtSink::Loopback) => LOOPBACK_SINK.into(),
        AudioTarget::Hdmi => if paperplane { "alsa_output.HDMI" } else { "alsa_output.ahubhdmi" }.into(),
        AudioTarget::Usb { card, .. } => format!("alsa_output.usb-baseos.card{card}"),
        AudioTarget::Codec => if paperplane { "alsa_output.Codec" } else { "alsa_output.audiocodec" }.into(),
    }
}

impl System for Real {
    fn connections(&self) -> Option<Vec<String>> {
        #[cfg(feature = "brick")]
        if route_file_host() {
            return Some(brick_route().into_iter().collect());
        }
        // A connected controller is a link in sysfs too, but only headphones matter here.
        #[cfg(feature = "brick")]
        if crate::paperplane::host() {
            let headphones = crate::audio_target::active_target().is_some_and(|t| t.is_bluetooth());
            return Some(headphones.then(|| LOOPBACK_SINK.to_string()).into_iter().collect());
        }
        let dir = std::fs::read_dir("/sys/class/bluetooth").ok()?;
        Some(connections(dir.filter_map(|e| e.ok()?.file_name().into_string().ok())))
    }

    fn default_sink(&self) -> Option<String> {
        self.sink_answer().flatten()
    }

    fn force(&self, frames: u32) -> bool {
        crate::audio::force_quantum(frames)
    }

    fn restore(&self) {
        crate::audio::restore_quantum()
    }
}

impl Real {
    /// The default sink's node name as PipeWire answered (`Some(None)`: it answered, with no sink it names), or `None`
    /// when it could not be asked (`pw-metadata` missing, failed or timed out).
    pub fn sink_answer(&self) -> Option<Option<String>> {
        #[cfg(feature = "brick")]
        if let Some(target) = crate::audio_target::active_target() {
            return Some(Some(target_sink(&target, crate::paperplane::host())));
        }
        #[cfg(feature = "brick")]
        if route_file_host() {
            return Some(Some(brick_route().map_or_else(|| "alsa_output.audiocodec".into(), |a| brick_sink(&a))));
        }
        // dArkOS plays through one ALSA device, whatever it leads to: nothing there to ask.
        #[cfg(feature = "brick")]
        if native_alsa_host() {
            return Some(Some("alsa_output.darkos".into()));
        }
        let out = crate::proc::run_with_timeout(
            std::process::Command::new("pw-metadata").args(["-n", "default", "0", "default.audio.sink"]),
            crate::proc::HELPER,
        )
        .ok()
        .filter(|o| o.status.success())?;
        Some(default_sink_name(&String::from_utf8_lossy(&out.stdout)).map(str::to_string))
    }
}

/// How long a connect or disconnect from the pause menu waits for the sound to follow (`settle_sink`): WirePlumber makes a
/// new Bluetooth sink the default once its audio profile is up, usually within two or three seconds.
pub const SINK_FOLLOWS_WITHIN: Duration = Duration::from_secs(6);

/// Waits until the default sink plays on the Bluetooth device at `address` (`connected`) or no longer does, asking
/// `sink` every `every`, for at most `within`. Whether it got there. `sink` gives the default sink's node name as
/// answered (`Some(None)`: no sink named), or `None` when it could not be asked: that is no answer either way, so it
/// is asked again within the time left (a failed ask is never taken for headphones that went).
pub fn settle_sink(address: &str, connected: bool, within: Duration, every: Duration, mut sink: impl FnMut() -> Option<Option<String>>) -> bool {
    let until = Instant::now() + within;
    loop {
        if let Some(answer) = sink() {
            let on_it = answer.as_deref().and_then(sink_address).is_some_and(|a| a.eq_ignore_ascii_case(address));
            if on_it == connected {
                return true;
            }
        }
        let left = until.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return false;
        }
        std::thread::sleep(every.min(left));
    }
}

/// `settle_sink` on the real system (`pw-metadata`; the Brick's route file), up to `SINK_FOLLOWS_WITHIN`.
pub fn settle_real(address: &str, connected: bool) -> bool {
    // The loopback names no address: whatever headphones the relay has are the ones that were asked for.
    #[cfg(feature = "brick")]
    if crate::paperplane::host() {
        return settle_sink(address, connected, SINK_FOLLOWS_WITHIN, Duration::from_millis(250), || {
            Some(crate::audio_target::active_target().filter(|t| t.is_bluetooth()).map(|_| brick_sink(address)))
        });
    }
    settle_sink(address, connected, SINK_FOLLOWS_WITHIN, Duration::from_millis(250), || Real.sink_answer())
}

/// The output now, asking PipeWire only when there is a Bluetooth link (UI sounds on the shelf).
pub fn current(sys: &impl System) -> Output {
    // Android's handheld view (android/handheld): Android routes the sound and says where it goes (`platform::is_speaker`,
    // the Mobile view's `android_route`); there is no /sys/class/bluetooth to read and no PipeWire to ask.
    #[cfg(target_os = "android")]
    {
        let _ = sys;
        if crate::platform::is_speaker() { Output::Speaker } else { Output::Bluetooth }
    }
    #[cfg(not(target_os = "android"))]
    {
        if may_be_bluetooth(&sys.connections()) {
            output_of(sys.default_sink().as_deref())
        } else {
            Output::Speaker
        }
    }
}

/// The keeper's state: what it set, and what it last saw. Driven by [`Keeper`]'s thread, and by the tests directly.
/// The largest quantum `audio::Ring::Short` (10 ms, 480 frames, less two writer chunks of margin) is used under.
const SMALL_MAX: u32 = 256;

pub struct Router<S: System> {
    sys: S,
    /// The quantum asked for on the speaker (`POCKET_CORE_QUANTUM`); 0 never sets one (the pulse path, or turned off).
    frames: u32,
    output: Output,
    /// This game changed the quantum and has to put ROCKNIX's back.
    forced: bool,
    /// The next game takes over (`keep`): nothing is changed any more, nothing put back.
    kept: bool,
    /// pocket-ui started this game and puts ROCKNIX's quantum back itself when it ends (`POCKET_CORE_QUANTUM_OWNER`,
    /// `ui_sound::game_ended`), in order with its own and never under a sound; the end of the game leaves it.
    owner_restores: bool,
    links: Option<Vec<String>>,
    /// When the links last changed (or the game started with one), for `SETTLE`.
    changed: Option<Instant>,
    bluetooth: Arc<AtomicBool>,
    /// The graph runs at the small quantum this game forced (the speaker); false while ROCKNIX's (or a Bluetooth
    /// sink's) runs. The writer sizes its ALSA buffer by it (`audio::Ring`).
    small: Arc<AtomicBool>,
}

impl<S: System> Router<S> {
    /// Looks at the output once and sets the quantum for it. `bluetooth` mirrors `output() == Bluetooth`.
    pub fn start(sys: S, frames: u32, bluetooth: Arc<AtomicBool>, small: Arc<AtomicBool>, now: Instant) -> Router<S> {
        let links = sys.connections();
        // A link at the start may be headphones still connecting: watched for `SETTLE` like a new one.
        let changed = links.as_ref().is_some_and(|l| !l.is_empty()).then_some(now);
        let mut r = Router { sys, frames, output: Output::Speaker, forced: false, kept: false, owner_restores: false, links, changed, bluetooth, small };
        let output = r.ask();
        r.apply(output, true);
        r
    }

    pub fn output(&self) -> Output {
        self.output
    }

    /// Asks for the default sink when it can be Bluetooth.
    fn ask(&self) -> Output {
        if may_be_bluetooth(&self.links) {
            output_of(self.sys.default_sink().as_deref())
        } else {
            Output::Speaker
        }
    }

    /// Sets the quantum for `output`: forces it on the speaker (again, when `again`: after a wake ROCKNIX has put 1024
    /// back), puts ROCKNIX's back when it moved to Bluetooth.
    fn apply(&mut self, output: Output, again: bool) {
        if output != self.output {
            println!("audio: output {output:?}");
        }
        self.output = output;
        self.bluetooth.store(output == Output::Bluetooth, Ordering::Relaxed);
        let wanted = game_quantum(output, self.frames);
        // Before the quantum goes up, so the writer's larger buffer is (nearly) there when the first long cycle comes.
        if wanted.is_none() {
            self.small.store(false, Ordering::Relaxed);
        }
        // Whether the small quantum runs now: after a wake ROCKNIX's 1024 is back whatever `forced` remembers, so a
        // force that fails then must not leave `small` set (audit 2026-10-28).
        let mut runs = self.forced;
        match wanted {
            Some(q) if again || !self.forced => {
                runs = self.sys.force(q);
                self.forced |= runs;
            }
            Some(_) => {}
            None if self.forced => {
                self.sys.restore();
                self.forced = false;
            }
            None => {}
        }
        // After it came down (a failed `force` leaves ROCKNIX's). Only a quantum the short buffer holds counts: 10 ms
        // is 480 frames, so POCKET_CORE_QUANTUM=512 gets the cycle's buffer.
        self.small.store(short_quantum(wanted) && runs, Ordering::Relaxed);
    }

    /// Every `CHECK_EVERY`: follows a Bluetooth sink that came or went.
    pub fn tick(&mut self, now: Instant) {
        if self.kept {
            return;
        }
        let links = self.sys.connections();
        if links != self.links {
            self.links = links;
            self.changed = Some(now);
        }
        if self.changed.is_some_and(|t| now.duration_since(t) < SETTLE) {
            let output = self.ask();
            if output != self.output {
                self.apply(output, false);
            }
        }
    }

    /// After a wake: the links and the sink may have changed, and ROCKNIX's wake hook has put its quantum back.
    pub fn wake(&mut self, now: Instant) {
        if self.kept {
            return;
        }
        let links = self.sys.connections();
        if links != self.links {
            self.links = links;
            self.changed = Some(now);
        }
        let output = self.ask();
        self.apply(output, true);
    }

    /// The next game (fast switching) sets its own quantum and must not have this one put back under it.
    pub fn keep(&mut self) {
        self.kept = true;
    }

    /// The game ends: ROCKNIX's quantum back if this game changed it.
    pub fn stop(&mut self) {
        if self.forced && !self.kept && !self.owner_restores {
            self.sys.restore();
            self.forced = false;
        }
    }
}

enum Cmd {
    Wake,
    Keep,
    Stop,
}

/// How long dropping a keeper waits for it to put the quantum back: a `pw-metadata` in flight and the restore each
/// have `proc::HELPER`; normally it is a few ms.
const STOP_WAIT: Duration = Duration::from_secs(7);

/// The thread that keeps the quantum right for the output while a game plays (see the module). Dropping it puts
/// ROCKNIX's quantum back (unless `keep`) and waits for that.
pub struct Keeper {
    tx: mpsc::Sender<Cmd>,
    done: mpsc::Receiver<()>,
    bluetooth: Arc<AtomicBool>,
    small: Arc<AtomicBool>,
    /// The first look is done (`Router::start` returned): `small` means something.
    decided: Arc<AtomicBool>,
}

impl Keeper {
    /// `frames`: the quantum for the speaker, 0 for none (the output is still followed, for Pixel Path).
    pub fn spawn(frames: u32) -> Keeper {
        Self::spawn_owned(Real, frames, CHECK_EVERY, std::env::var("POCKET_CORE_QUANTUM_OWNER").is_ok_and(|v| v == "pocket-ui"))
    }

    pub fn spawn_with<S: System>(sys: S, frames: u32, every: Duration) -> Keeper {
        Self::spawn_owned(sys, frames, every, false)
    }

    /// `owner_restores`: see `Router::owner_restores`.
    fn spawn_owned<S: System>(sys: S, frames: u32, every: Duration, owner_restores: bool) -> Keeper {
        let (tx, rx) = mpsc::channel();
        let (done_tx, done) = mpsc::channel();
        // Reads "speaker" until the first look is done.
        let bluetooth = Arc::new(AtomicBool::new(false));
        let (small, decided) = (Arc::new(AtomicBool::new(false)), Arc::new(AtomicBool::new(false)));
        let (flag, small_flag, decided_flag) = (bluetooth.clone(), small.clone(), decided.clone());
        // If the thread can't start, the channels close: nothing is set, and dropping returns at once.
        let spawned = std::thread::Builder::new().name("audio-route".into()).spawn(move || {
            let mut r = Router::start(sys, frames, flag, small_flag, Instant::now());
            r.owner_restores = owner_restores;
            decided_flag.store(true, Ordering::Relaxed);
            loop {
                match rx.recv_timeout(every) {
                    Ok(Cmd::Wake) => r.wake(Instant::now()),
                    Ok(Cmd::Keep) => r.keep(),
                    Ok(Cmd::Stop) | Err(RecvTimeoutError::Disconnected) => break,
                    Err(RecvTimeoutError::Timeout) => r.tick(Instant::now()),
                }
            }
            r.stop();
            let _ = done_tx.send(());
        });
        if spawned.is_err() {
            decided.store(true, Ordering::Relaxed);
        }
        Keeper {
            tx,
            done,
            bluetooth,
            small,
            decided,
        }
    }

    /// The sound goes to Bluetooth (as last seen; false until the first look is done).
    pub fn bluetooth(&self) -> bool {
        self.bluetooth.load(Ordering::Relaxed)
    }

    /// Whether the graph runs at the small quantum this game set (see `Router::small`; false until the first look is
    /// done), for the writer thread: it sizes its ALSA buffer by it (`audio::Ring`).
    pub(crate) fn small_flag(&self) -> Arc<AtomicBool> {
        self.small.clone()
    }

    /// Where the sound goes as last seen, for the writer thread: on the Brick a change opens the stream again (its ALSA name points
    /// somewhere else then; there is no quantum to tell it).
    #[cfg(feature = "brick")]
    pub(crate) fn bluetooth_flag(&self) -> Arc<AtomicBool> {
        self.bluetooth.clone()
    }

    /// Set once the first look at the output is done and `small_flag` means something.
    pub(crate) fn decided_flag(&self) -> Arc<AtomicBool> {
        self.decided.clone()
    }

    /// After a wake (`Audio::reassert_quantum`).
    pub fn wake(&self) {
        let _ = self.tx.send(Cmd::Wake);
    }

    /// Returns a non-blocking wake handle for the audio writer thread so a reopened stream re-syncs
    /// PipeWire quantum and `small` ring policy after a sound-server restart.
    #[cfg(target_os = "linux")]
    pub(crate) fn waker(&self) -> impl Fn() + Send + 'static {
        let tx = self.tx.clone();
        move || {
            let _ = tx.send(Cmd::Wake);
        }
    }

    /// See [`Router::keep`].
    pub fn keep(&self) {
        let _ = self.tx.send(Cmd::Keep);
    }
}

impl Drop for Keeper {
    fn drop(&mut self) {
        let _ = self.tx.send(Cmd::Stop);
        let _ = self.done.recv_timeout(STOP_WAIT);
    }
}

// ---- headphone disconnect detection (Linux / Brick) --------------------------------------------------------

/// Output classes relevant to headphone disconnect auto-pause.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RouteKind {
    Speaker,
    WiredHeadphones,
    BluetoothHeadphones,
    UsbHeadphones,
    ExternalDisplay,
    Unknown,
}

impl RouteKind {
    /// Whether this output routes sound privately to headphones or a personal audio device.
    pub fn is_headphones(self) -> bool {
        matches!(self, Self::WiredHeadphones | Self::BluetoothHeadphones | Self::UsbHeadphones)
    }
}

/// Classifies a PipeWire or ALSA sink name into a [`RouteKind`].
pub fn route_kind_of_sink(sink: Option<&str>) -> RouteKind {
    match sound_of(sink) {
        Sound::Speaker => RouteKind::Speaker,
        Sound::Headphones => RouteKind::WiredHeadphones,
        Sound::Bluetooth(_) => RouteKind::BluetoothHeadphones,
        Sound::Usb => RouteKind::UsbHeadphones,
        Sound::Hdmi => RouteKind::ExternalDisplay,
        Sound::Unknown => RouteKind::Unknown,
    }
}

/// Combines the active sink route with a kernel wired-jack signal (`Some(true)` plugged in, `Some(false)` unplugged).
/// On devices where the 3.5 mm jack shares one codec sink (such as the TrimUI Brick), the jack state still identifies
/// wired headphones cleanly. When the kernel explicitly reports the 3.5 mm jack unplugged, a stale wired-headphone sink
/// does not count as connected headphones, while Bluetooth or USB headphones take precedence when active.
pub fn effective_route(sink: RouteKind, wired_jack: Option<bool>) -> RouteKind {
    match sink {
        RouteKind::BluetoothHeadphones => RouteKind::BluetoothHeadphones,
        RouteKind::UsbHeadphones => RouteKind::UsbHeadphones,
        RouteKind::WiredHeadphones => if wired_jack == Some(false) { RouteKind::Speaker } else { RouteKind::WiredHeadphones },
        RouteKind::ExternalDisplay => RouteKind::ExternalDisplay,
        RouteKind::Speaker => if wired_jack == Some(true) { RouteKind::WiredHeadphones } else { RouteKind::Speaker },
        RouteKind::Unknown => match wired_jack {
            Some(true) => RouteKind::WiredHeadphones,
            Some(false) => RouteKind::Speaker,
            None => RouteKind::Unknown,
        },
    }
}

/// State machine that fires once only when active headphones (wired, Bluetooth, or USB) disconnect and
/// audio falls back to the built-in speaker.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DisconnectTracker {
    last: Option<RouteKind>,
}

impl DisconnectTracker {
    pub fn new(initial: RouteKind) -> Self {
        let mut tracker = Self::default();
        tracker.reset(initial);
        tracker
    }

    /// Updates the baseline route without triggering (e.g. at game start or wake from sleep).
    pub fn reset(&mut self, current: RouteKind) {
        self.last = (current != RouteKind::Unknown).then_some(current);
    }

    /// Observes `next`; returns `true` only on a headphones -> built-in speaker disconnect transition.
    pub fn observe(&mut self, next: RouteKind) -> bool {
        if next == RouteKind::Unknown {
            return false;
        }
        let disconnected = self.last.is_some_and(RouteKind::is_headphones) && next == RouteKind::Speaker;
        self.last = Some(next);
        disconnected
    }
}

/// Parses `/sys/class/switch/h2w/state` (Allwinner/TrimUI Brick/H700 wired headset switch): `"0"` = unplugged,
/// positive integer (`"1"`, `"2"`, ...) = wired headphones/headset inserted.
pub fn parse_h2w_state(text: &str) -> Option<bool> {
    text.trim().parse::<u32>().ok().map(|v| v > 0)
}

/// Parses `/sys/class/extcon/*/state` lines for a wired headphone or line-out cable (`HEADPHONE=1`, `LINE-OUT=1`).
pub fn parse_extcon_state(text: &str) -> Option<bool> {
    let mut found = None;
    for line in text.lines() {
        let Some((key, val)) = line.trim().split_once('=') else { continue };
        let key = key.trim();
        if matches!(key, "HEADPHONE" | "HEADSET" | "LINE-OUT") {
            let on = match val.trim() {
                "1" => true,
                "0" => false,
                _ => continue,
            };
            found = Some(found.unwrap_or(false) || on);
        }
    }
    found
}

/// Reads the kernel wired 3.5 mm headphone jack state below `root` (`/` on the device, temp dir in tests):
/// checks `sys/class/switch/h2w/state`, `sys/class/extcon/*/state`, and (on Linux with `root == "/"`) non-virtual
/// `/dev/input/event*` codec jack switches advertising `SW_HEADPHONE_INSERT`.
pub fn wired_jack_in(root: &std::path::Path) -> Option<bool> {
    if let Ok(text) = std::fs::read_to_string(root.join("sys/class/switch/h2w/state")) {
        if let Some(state) = parse_h2w_state(&text) {
            return Some(state);
        }
    }
    if let Ok(entries) = std::fs::read_dir(root.join("sys/class/extcon")) {
        let mut found = None;
        for entry in entries.flatten() {
            if let Ok(text) = std::fs::read_to_string(entry.path().join("state")) {
                if let Some(on) = parse_extcon_state(&text) {
                    found = Some(found.unwrap_or(false) || on);
                }
            }
        }
        if found.is_some() {
            return found;
        }
    }
    #[cfg(target_os = "linux")]
    if root == std::path::Path::new("/") {
        if let Some(state) = linux_evdev_jack_now() {
            return Some(state);
        }
    }
    None
}

/// Checks non-virtual `/dev/input/event*` devices advertising `SW_HEADPHONE_INSERT` (bit 2 of `capabilities/sw`).
/// Skips `/sys/devices/virtual/` so virtual controller jacks (such as InputPlumber's DualSense jack) are never read.
#[cfg(target_os = "linux")]
fn linux_evdev_jack_now() -> Option<bool> {
    let mut nodes: Vec<String> = std::fs::read_dir("/sys/class/input")
        .ok()?
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| n.starts_with("event"))
        .collect();
    nodes.sort_by_key(|n| (n["event".len()..].parse::<u32>().unwrap_or(u32::MAX), n.clone()));
    let mut found = None;
    for node in nodes {
        let dev_path = format!("/sys/class/input/{node}/device");
        let Ok(canon) = std::fs::canonicalize(&dev_path) else { continue };
        if canon.starts_with("/sys/devices/virtual/") {
            continue;
        }
        let Ok(caps) = std::fs::read_to_string(format!("{dev_path}/capabilities/sw")) else { continue };
        let Some(low) = caps.split_whitespace().last().and_then(|w| u64::from_str_radix(w, 16).ok()) else { continue };
        // SW_HEADPHONE_INSERT is bit 2 (0x04), SW_LINEOUT_INSERT is bit 6 (0x40).
        if low & (1 << 2 | 1 << 6) == 0 {
            continue;
        }
        if let Ok(dev) = evdev::Device::open(format!("/dev/input/{node}")) {
            if let Ok(sw) = dev.get_switch_state() {
                let on = sw.contains(evdev::SwitchCode::SW_HEADPHONE_INSERT)
                    || sw.contains(evdev::SwitchCode::SW_LINEOUT_INSERT);
                found = Some(found.unwrap_or(false) || on);
            }
        }
    }
    found
}

#[cfg(feature = "brick")]
fn target_route_kind(target: &crate::audio_target::AudioTarget) -> RouteKind {
    match target {
        crate::audio_target::AudioTarget::Bluetooth(_) => RouteKind::BluetoothHeadphones,
        crate::audio_target::AudioTarget::Hdmi => RouteKind::ExternalDisplay,
        crate::audio_target::AudioTarget::Usb { .. } => RouteKind::UsbHeadphones,
        crate::audio_target::AudioTarget::Codec => RouteKind::Speaker,
    }
}

/// Current live audio route kind on Linux/Brick (called from watcher threads, never the UI thread).
pub fn current_route_kind() -> RouteKind {
    let jack = wired_jack_in(std::path::Path::new("/"));
    #[cfg(feature = "brick")]
    if let Some(target) = crate::audio_target::active_target() {
        return effective_route(target_route_kind(&target), jack);
    }
    #[cfg(feature = "brick")]
    if route_file_host() {
        let sink = if brick_route().is_some() { RouteKind::BluetoothHeadphones } else { RouteKind::Speaker };
        return effective_route(sink, jack);
    }
    let sink = route_kind_of_sink(Real.default_sink().as_deref());
    effective_route(sink, jack)
}

/// Which output is in use: see [`DisconnectWatch::output`].
fn current_output() -> String {
    #[cfg(feature = "brick")]
    if let Some(target) = crate::audio_target::active_target() {
        return target.route_key();
    }
    #[cfg(feature = "brick")]
    if route_file_host() {
        return brick_route().unwrap_or_default();
    }
    Real.default_sink().unwrap_or_default()
}

/// Polling cadence for lightweight sysfs/tmpfs headphone disconnect checks while a game plays.
const DISCONNECT_POLL: Duration = Duration::from_millis(250);

/// Background watcher active only during gameplay on Linux/Brick: invokes `on_disconnect` immediately
/// when headphones (wired 3.5 mm, USB, or Bluetooth) disconnect and output falls back to the speaker.
/// Dropping the watcher stops its threads and child process cleanly.
pub struct DisconnectWatch {
    stop: Arc<AtomicBool>,
    wake: Option<mpsc::Sender<()>>,
    #[cfg(target_os = "linux")]
    pw_pid: Arc<std::sync::atomic::AtomicI32>,
    threads: Vec<std::thread::JoinHandle<()>>,
    seen: Arc<std::sync::Mutex<DisconnectTracker>>,
    /// Which output it is, not only what kind: the sink's name, the tracked target's key or the Brick's Bluetooth address.
    name: Arc<std::sync::Mutex<String>>,
}

impl DisconnectWatch {
    /// The output the watcher saw last, its kind and which one it is, without asking the system now.
    pub fn output(&self) -> (RouteKind, String) {
        let kind = self.seen.lock().unwrap_or_else(|e| e.into_inner()).last.unwrap_or(RouteKind::Unknown);
        (kind, self.name.lock().unwrap_or_else(|e| e.into_inner()).clone())
    }

    /// Spawns the live Linux/Brick watcher: event-driven `pw-metadata -m` for PipeWire default sink changes
    /// plus a lightweight 250 ms watcher for kernel wired jack switches and Brick's Bluetooth route file.
    pub fn spawn(on_disconnect: impl Fn() + Send + Sync + 'static) -> Self {
        let stop = Arc::new(AtomicBool::new(false));
        let (wake, rx) = mpsc::channel();
        let on_disconnect: Arc<dyn Fn() + Send + Sync> = Arc::new(on_disconnect);
        let initial = current_route_kind();
        let tracker = Arc::new(std::sync::Mutex::new(DisconnectTracker::new(initial)));
        let seen = tracker.clone();
        let name = Arc::new(std::sync::Mutex::new(current_output()));
        let last_sink = Arc::new(std::sync::Mutex::new(match initial {
            RouteKind::BluetoothHeadphones | RouteKind::UsbHeadphones | RouteKind::ExternalDisplay | RouteKind::Speaker => initial,
            _ => RouteKind::Unknown,
        }));
        let mut threads = Vec::new();
        #[cfg(target_os = "linux")]
        let pw_pid = Arc::new(std::sync::atomic::AtomicI32::new(0));

        // 1. PipeWire event-driven sink monitor (non-Brick Linux): instant reaction to wired/USB/BT sink switch.
        #[cfg(target_os = "linux")]
        {
            #[cfg(feature = "brick")]
            let use_pw = !route_file_host() && !crate::audio_target::tracked_host();
            #[cfg(not(feature = "brick"))]
            let use_pw = true;
            if use_pw {
                let (stop_pw, tracker_pw, sink_pw, cb_pw, pid_pw) =
                    (stop.clone(), tracker.clone(), last_sink.clone(), on_disconnect.clone(), pw_pid.clone());
                let name_pw = name.clone();
                #[cfg(test)]
                let test_gain_pw = crate::audio::current_test_gain_state();
                if let Ok(h) = std::thread::Builder::new().name("audio-disconnect-pw".into()).spawn(move || {
                    #[cfg(test)]
                    let _test_gain = crate::audio::bind_test_gain_state(test_gain_pw);
                    if stop_pw.load(Ordering::Acquire) {
                        return;
                    }
                    let mut cmd = std::process::Command::new("pw-metadata");
                    cmd.args(["-m", "-n", "default", "0", "default.audio.sink"])
                        .stdout(std::process::Stdio::piped())
                        .stderr(std::process::Stdio::null());
                    crate::control::die_with_parent(&mut cmd);
                    let Ok(mut child) = cmd.spawn() else { return };
                    pid_pw.store(child.id() as i32, Ordering::Release);
                    // Close the spawn/drop race: if Drop ran before pid_pw was visible, terminate now.
                    if stop_pw.load(Ordering::Acquire) {
                        let _ = child.kill();
                        let _ = child.wait();
                        pid_pw.store(0, Ordering::Release);
                        return;
                    }
                    if let Some(out) = child.stdout.take() {
                        use std::io::BufRead;
                        for line in std::io::BufReader::new(out).lines().map_while(Result::ok) {
                            if stop_pw.load(Ordering::Acquire) {
                                break;
                            }
                            if let Some(name) = default_sink_name(&line) {
                                *name_pw.lock().unwrap_or_else(|e| e.into_inner()) = name.to_string();
                                let sink_kind = route_kind_of_sink(Some(name));
                                *sink_pw.lock().unwrap_or_else(|e| e.into_inner()) = sink_kind;
                                let route = effective_route(sink_kind, wired_jack_in(std::path::Path::new("/")));
                                if tracker_pw.lock().unwrap_or_else(|e| e.into_inner()).observe(route) {
                                    cb_pw();
                                }
                            }
                        }
                    }
                    let _ = child.kill();
                    let _ = child.wait();
                    pid_pw.store(0, Ordering::Release);
                }) {
                    threads.push(h);
                }
            }
        }

        // 2. Lightweight wired-jack + Brick Bluetooth route poll (250 ms, sysfs/tmpfs only: no subprocess spawns).
        let (stop_poll, tracker_poll, sink_poll, cb_poll) = (stop.clone(), tracker, last_sink, on_disconnect);
        #[cfg(feature = "brick")]
        let name_poll = name.clone();
        #[cfg(test)]
        let test_gain_poll = crate::audio::current_test_gain_state();
        if let Ok(h) = std::thread::Builder::new().name("audio-disconnect-jack".into()).spawn(move || {
            #[cfg(test)]
            let _test_gain = crate::audio::bind_test_gain_state(test_gain_poll);
            #[cfg(feature = "brick")]
            let mut last_target = crate::audio_target::active_target();
            // A USB card that came or went before the game started, with no stream open to notice, is no change to the
            // loop below: its mixer is seen to here, for every emulator.
            #[cfg(feature = "brick")]
            crate::baseos::settle_volume();
            while !stop_poll.load(Ordering::Acquire) {
                match rx.recv_timeout(DISCONNECT_POLL) {
                    Ok(()) | Err(RecvTimeoutError::Disconnected) => break,
                    Err(RecvTimeoutError::Timeout) => {}
                }
                if stop_poll.load(Ordering::Acquire) {
                    break;
                }
                let jack = wired_jack_in(std::path::Path::new("/"));
                #[cfg(feature = "brick")]
                let sink = if let (Some(prev), Some(now)) = (last_target.as_mut(), crate::audio_target::active_target()) {
                    if now != *prev {
                        if prev.needs_volume_sync() || now.needs_volume_sync() {
                            crate::audio_target::sync_volume_async();
                        }
                        *prev = now;
                    } else {
                        crate::baseos::settle_volume();
                    }
                    crate::audio_target::follow_headphone_buttons(prev);
                    target_route_kind(prev)
                } else if route_file_host() {
                    if brick_route().is_some() { RouteKind::BluetoothHeadphones } else { RouteKind::Speaker }
                } else {
                    *sink_poll.lock().unwrap_or_else(|e| e.into_inner())
                };
                #[cfg(not(feature = "brick"))]
                let sink = *sink_poll.lock().unwrap_or_else(|e| e.into_inner());
                #[cfg(feature = "brick")]
                if last_target.is_some() || route_file_host() {
                    *name_poll.lock().unwrap_or_else(|e| e.into_inner()) = current_output();
                }
                let route = effective_route(sink, jack);
                if tracker_poll.lock().unwrap_or_else(|e| e.into_inner()).observe(route) {
                    cb_poll();
                }
            }
        }) {
            threads.push(h);
        }

        DisconnectWatch {
            stop,
            wake: Some(wake),
            #[cfg(target_os = "linux")]
            pw_pid,
            threads,
            seen,
            name,
        }
    }

    /// Testable watcher driven by a custom route source and poll interval (no real OS processes or sysfs).
    pub fn spawn_with(
        initial: RouteKind,
        every: Duration,
        mut probe: impl FnMut() -> RouteKind + Send + 'static,
        on_disconnect: impl Fn() + Send + 'static,
    ) -> Self {
        let stop = Arc::new(AtomicBool::new(false));
        let (wake, rx) = mpsc::channel();
        let stop_t = stop.clone();
        let mut threads = Vec::new();
        #[cfg(test)]
        let test_gain = crate::audio::current_test_gain_state();
        let tracker = Arc::new(std::sync::Mutex::new(DisconnectTracker::new(initial)));
        let seen = tracker.clone();
        if let Ok(h) = std::thread::Builder::new().name("audio-disconnect-test".into()).spawn(move || {
            #[cfg(test)]
            let _test_gain = crate::audio::bind_test_gain_state(test_gain);
            while !stop_t.load(Ordering::Acquire) {
                match rx.recv_timeout(every) {
                    Ok(()) | Err(RecvTimeoutError::Disconnected) => break,
                    Err(RecvTimeoutError::Timeout) => {}
                }
                if stop_t.load(Ordering::Acquire) {
                    break;
                }
                let disconnected = tracker.lock().unwrap_or_else(|e| e.into_inner()).observe(probe());
                if disconnected {
                    on_disconnect();
                }
            }
        }) {
            threads.push(h);
        }
        DisconnectWatch {
            stop,
            wake: Some(wake),
            #[cfg(target_os = "linux")]
            pw_pid: Arc::new(std::sync::atomic::AtomicI32::new(0)),
            threads,
            seen,
            name: Arc::default(),
        }
    }
}

impl Drop for DisconnectWatch {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        self.wake.take();
        #[cfg(target_os = "linux")]
        {
            let pid = self.pw_pid.swap(0, Ordering::AcqRel);
            if pid > 1 {
                // SAFETY: terminates only the pw-metadata child spawned by this watcher.
                unsafe { libc::kill(pid, libc::SIGTERM); }
            }
        }
        for h in self.threads.drain(..) {
            let _ = h.join();
        }
    }
}

// ---- PipeWire service recovery (ROCKNIX Linux) -------------------------------------------------------------

/// System systemd units that carry PipeWire and PulseAudio streams on ROCKNIX, in dependency order.
#[cfg(target_os = "linux")]
pub(crate) const PIPEWIRE_UNITS: [&str; 3] = ["pipewire.service", "wireplumber.service", "pipewire-pulse.service"];
/// Timeout for a single `systemctl show` health probe.
#[cfg(all(target_os = "linux", not(test)))]
const PW_QUERY_TIMEOUT: Duration = Duration::from_secs(2);
/// Timeout for a single `systemctl restart` recovery call.
#[cfg(all(target_os = "linux", not(test)))]
const PW_RESTART_TIMEOUT: Duration = Duration::from_secs(4);
/// Minimum interval between consecutive systemd health probes so failing polls never spam `systemctl`.
#[cfg(target_os = "linux")]
pub(crate) const PW_CHECK_COOLDOWN: Duration = Duration::from_secs(3);
/// Minimum interval between consecutive service restarts so a crash-looping daemon never spins.
#[cfg(target_os = "linux")]
pub(crate) const PW_RESTART_COOLDOWN: Duration = Duration::from_secs(15);
/// Maximum consecutive automatic restart attempts during a persistent outage before giving up until
/// audio open or `pactl` succeeds again.
#[cfg(target_os = "linux")]
pub(crate) const PW_MAX_CONSECUTIVE_RESTARTS: u32 = 3;
/// Total recovery budget for background workers (panel return, volume keeper, route probe).
pub(crate) const PW_BACKGROUND_RECOVERY_BUDGET: Duration = Duration::from_secs(6);

/// Observed systemd state of a PipeWire unit.
#[cfg(target_os = "linux")]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum UnitState {
    /// Unit exists and is running or starting.
    LoadedActive,
    /// Unit exists (`LoadState=loaded`) and is stopped/failed.
    LoadedDead,
    /// Unit is absent, masked, or systemd is unavailable on this host.
    NotPresent,
}

/// Parses `systemctl show -p LoadState,ActiveState --value <unit>` output.
#[cfg(target_os = "linux")]
pub(crate) fn parse_unit_state(stdout: &str) -> UnitState {
    let mut lines = stdout.lines().map(str::trim).filter(|l| !l.is_empty());
    let Some(load) = lines.next() else { return UnitState::NotPresent };
    let Some(active) = lines.next() else { return UnitState::NotPresent };
    if load != "loaded" {
        return UnitState::NotPresent;
    }
    match active {
        "active" | "activating" | "reloading" => UnitState::LoadedActive,
        "failed" | "inactive" | "deactivating" => UnitState::LoadedDead,
        _ => UnitState::NotPresent,
    }
}

/// Systemd abstraction for PipeWire recovery so unit tests can mock or point at a fake `systemctl`.
#[cfg(target_os = "linux")]
pub(crate) trait ServiceControl {
    fn unit_state(&self, unit: &str, timeout: Duration, stop: Option<&AtomicBool>) -> UnitState;
    fn restart(&self, unit: &str, timeout: Duration, stop: Option<&AtomicBool>) -> bool;
}

/// Real `systemctl` client bounded by strict helper timeouts (`crate::proc`) and optional stop flag.
#[cfg(target_os = "linux")]
pub(crate) struct SystemdControl {
    systemctl: std::ffi::OsString,
    query_timeout: Duration,
    restart_timeout: Duration,
}

#[cfg(target_os = "linux")]
impl SystemdControl {
    #[cfg(not(test))]
    fn system() -> Self {
        Self::with_timeouts("systemctl", PW_QUERY_TIMEOUT, PW_RESTART_TIMEOUT)
    }

    pub(crate) fn with_timeouts(systemctl: impl Into<std::ffi::OsString>, query_timeout: Duration, restart_timeout: Duration) -> Self {
        Self { systemctl: systemctl.into(), query_timeout, restart_timeout }
    }
}

#[cfg(target_os = "linux")]
impl ServiceControl for SystemdControl {
    fn unit_state(&self, unit: &str, timeout: Duration, stop: Option<&AtomicBool>) -> UnitState {
        let cap = self.query_timeout.min(timeout);
        if cap.is_zero() || stop.is_some_and(|s| s.load(Ordering::Relaxed)) {
            return UnitState::NotPresent;
        }
        let mut cmd = std::process::Command::new(&self.systemctl);
        cmd.args(["show", "-p", "LoadState,ActiveState", "--value", unit]);
        let res = match stop {
            Some(flag) => crate::proc::run_until(&mut cmd, cap, flag),
            None => crate::proc::run_with_timeout(&mut cmd, cap),
        };
        let Ok(out) = res else {
            return UnitState::NotPresent;
        };
        if !out.status.success() {
            return UnitState::NotPresent;
        }
        parse_unit_state(&String::from_utf8_lossy(&out.stdout))
    }

    fn restart(&self, unit: &str, timeout: Duration, stop: Option<&AtomicBool>) -> bool {
        let cap = self.restart_timeout.min(timeout);
        if cap.is_zero() || stop.is_some_and(|s| s.load(Ordering::Relaxed)) {
            return false;
        }
        let mut cmd = std::process::Command::new(&self.systemctl);
        cmd.args(["restart", unit]);
        let res = match stop {
            Some(flag) => crate::proc::status_until(&mut cmd, cap, flag),
            None => crate::proc::status_with_timeout(&mut cmd, cap),
        };
        res.is_ok_and(|s| s.success())
    }
}

#[cfg(all(target_os = "linux", not(test)))]
fn monotonic_ms() -> u64 {
    let mut ts = libc::timespec { tv_sec: 0, tv_nsec: 0 };
    // SAFETY: valid pointer to stack-allocated timespec.
    if unsafe { libc::clock_gettime(libc::CLOCK_MONOTONIC, &mut ts) } == 0 && ts.tv_sec >= 0 {
        (ts.tv_sec as u64)
            .saturating_mul(1000)
            .saturating_add((ts.tv_nsec.max(0) as u64) / 1_000_000)
    } else {
        0
    }
}

#[cfg(all(target_os = "linux", not(test)))]
fn default_recovery_state_path() -> std::path::PathBuf {
    if let Some(dir) = std::env::var_os("XDG_RUNTIME_DIR").filter(|d| !d.is_empty()) {
        let path = std::path::PathBuf::from(dir);
        if path.is_dir() {
            return path.join("pocket-ui-pipewire-recovery.state");
        }
    }
    std::env::temp_dir().join("pocket-ui-pipewire-recovery.state")
}

/// Which layer of the PipeWire stack proved healthy.
#[cfg(target_os = "linux")]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PipeWireHealth {
    /// Native PipeWire graph (`pipewire` ALSA plugin or `pw-metadata`): proves the core graph works,
    /// not `pipewire-pulse`.
    Graph,
    /// PulseAudio compatibility layer (`pactl` or Pulse sink): proves both the graph and `pipewire-pulse`.
    Pulse,
}

#[cfg(target_os = "linux")]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct RecoveryState {
    last_check_ms: Option<u64>,
    last_restart_ms: Option<u64>,
    consecutive_restarts: u32,
    /// True when the latest restart attempt only targeted `pipewire-pulse.service` while the core
    /// PipeWire graph stayed active; native graph opens must not clear that outage cap.
    pulse_only: bool,
}

#[cfg(target_os = "linux")]
impl RecoveryState {
    fn parse(text: &str, now_ms: u64) -> Self {
        let mut state = Self::default();
        for line in text.lines() {
            let Some((k, v)) = line.trim().split_once('=') else { continue };
            match k.trim() {
                "last_check_ms" => {
                    if let Ok(ms) = v.trim().parse::<u64>() {
                        if ms > now_ms {
                            // Monotonic clock epoch changed (e.g. reboot): discard stale state.
                            return Self::default();
                        }
                        state.last_check_ms = Some(ms);
                    }
                }
                "last_restart_ms" => {
                    if let Ok(ms) = v.trim().parse::<u64>() {
                        if ms > now_ms {
                            return Self::default();
                        }
                        state.last_restart_ms = Some(ms);
                    }
                }
                "consecutive_restarts" => {
                    if let Ok(n) = v.trim().parse::<u32>() {
                        state.consecutive_restarts = n;
                    }
                }
                "pulse_only" => {
                    state.pulse_only = matches!(v.trim(), "1" | "true");
                }
                _ => {}
            }
        }
        state
    }

    fn encode(&self) -> String {
        let mut out = String::new();
        if let Some(ms) = self.last_check_ms {
            out.push_str(&format!("last_check_ms={ms}\n"));
        }
        if let Some(ms) = self.last_restart_ms {
            out.push_str(&format!("last_restart_ms={ms}\n"));
        }
        out.push_str(&format!("consecutive_restarts={}\n", self.consecutive_restarts));
        if self.pulse_only {
            out.push_str("pulse_only=1\n");
        }
        out
    }
}

#[cfg(target_os = "linux")]
fn read_locked_file(file: &mut std::fs::File) -> String {
    use std::io::{Read, Seek, SeekFrom};
    let _ = file.seek(SeekFrom::Start(0));
    let mut text = String::new();
    let _ = file.read_to_string(&mut text);
    text
}

#[cfg(target_os = "linux")]
fn write_locked_file(file: &mut std::fs::File, content: &str) {
    use std::io::{Seek, SeekFrom, Write};
    let _ = file.seek(SeekFrom::Start(0));
    let _ = file.set_len(0);
    let _ = file.write_all(content.as_bytes());
    let _ = file.flush();
}

#[cfg(target_os = "linux")]
fn reset_consecutive_restarts_at(path: &std::path::Path, scope: PipeWireHealth) {
    // Fast read-only check so healthy polls do zero locking and zero disk writes.
    let Ok(text) = std::fs::read_to_string(path) else {
        return;
    };
    let preview = RecoveryState::parse(&text, u64::MAX);
    if preview.consecutive_restarts == 0 || (preview.pulse_only && scope == PipeWireHealth::Graph) {
        return;
    }
    let Ok(file) = std::fs::OpenOptions::new().read(true).write(true).open(path) else {
        return;
    };
    let Ok(Some(mut file)) = crate::fsutil::FlockGuard::try_lock(file) else {
        return;
    };
    let mut state = RecoveryState::parse(&read_locked_file(&mut file), u64::MAX);
    if state.consecutive_restarts > 0 && (!state.pulse_only || scope == PipeWireHealth::Pulse) {
        state.consecutive_restarts = 0;
        state.pulse_only = false;
        write_locked_file(&mut file, &state.encode());
    }
}

/// Cross-process lock, cooldown, and consecutive-restart cap for PipeWire service recovery.
/// Coordinates `pocket-ui` and `pocket-core` via a single `flock`-locked state file so two processes
/// never restart the same unit concurrently or spin forever on a broken audio service.
#[cfg(target_os = "linux")]
pub(crate) struct RecoveryGate {
    state_path: std::path::PathBuf,
    check_cooldown: Duration,
    restart_cooldown: Duration,
    max_consecutive_restarts: u32,
}

#[cfg(target_os = "linux")]
impl RecoveryGate {
    pub(crate) fn new(
        state_path: std::path::PathBuf,
        check_cooldown: Duration,
        restart_cooldown: Duration,
        max_consecutive_restarts: u32,
    ) -> Self {
        Self { state_path, check_cooldown, restart_cooldown, max_consecutive_restarts }
    }

    /// Checks `PIPEWIRE_UNITS` under the cross-process lock, cooldown, consecutive-restart cap, total time
    /// `budget`, and optional `stop` flag. Returns `true` when at least one dead unit was restarted.
    pub(crate) fn recover_at(
        &self,
        ctl: &impl ServiceControl,
        now_ms: u64,
        reason: &str,
        budget: Duration,
        stop: Option<&AtomicBool>,
    ) -> bool {
        if budget.is_zero() || stop.is_some_and(|s| s.load(Ordering::Relaxed)) {
            return false;
        }
        let Ok(file) = std::fs::OpenOptions::new().read(true).write(true).create(true).open(&self.state_path) else {
            return false;
        };
        let Ok(Some(mut file)) = crate::fsutil::FlockGuard::try_lock(file) else {
            return false;
        };
        let mut state = RecoveryState::parse(&read_locked_file(&mut file), now_ms);
        if state.consecutive_restarts >= self.max_consecutive_restarts {
            return false;
        }
        let restart_cd = self.restart_cooldown.as_millis() as u64;
        if state.last_restart_ms.is_some_and(|t| now_ms.saturating_sub(t) < restart_cd) {
            return false;
        }
        let check_cd = self.check_cooldown.as_millis() as u64;
        if state.last_check_ms.is_some_and(|t| now_ms.saturating_sub(t) < check_cd) {
            return false;
        }
        state.last_check_ms = Some(now_ms);
        write_locked_file(&mut file, &state.encode());
        let outcome = restart_dead_units(ctl, reason, &crate::proc::Budget::new(budget), stop);
        if outcome.attempted {
            state.last_restart_ms = Some(now_ms);
            state.consecutive_restarts = state.consecutive_restarts.saturating_add(1);
            state.pulse_only = outcome.pulse_only;
            write_locked_file(&mut file, &state.encode());
        }
        outcome.restarted
    }

    /// Clears the consecutive-restart cap once `pactl` or a Pulse stream succeeds again.
    #[cfg(test)]
    pub(crate) fn note_healthy(&self) {
        reset_consecutive_restarts_at(&self.state_path, PipeWireHealth::Pulse);
    }

    /// Clears the consecutive-restart cap for the given PipeWire health scope.
    #[cfg(test)]
    pub(crate) fn note_healthy_for(&self, scope: PipeWireHealth) {
        reset_consecutive_restarts_at(&self.state_path, scope);
    }
}

#[cfg(target_os = "linux")]
struct RestartOutcome {
    attempted: bool,
    restarted: bool,
    pulse_only: bool,
}

#[cfg(target_os = "linux")]
fn restart_dead_units(
    ctl: &impl ServiceControl,
    reason: &str,
    budget: &crate::proc::Budget,
    stop: Option<&AtomicBool>,
) -> RestartOutcome {
    let mut attempted = false;
    let mut saw_non_pulse = false;
    let mut restarted = Vec::new();
    for unit in PIPEWIRE_UNITS {
        if stop.is_some_and(|s| s.load(Ordering::Relaxed)) || budget.left().is_zero() {
            break;
        }
        if ctl.unit_state(unit, budget.left(), stop) == UnitState::LoadedDead {
            if stop.is_some_and(|s| s.load(Ordering::Relaxed)) || budget.left().is_zero() {
                break;
            }
            attempted = true;
            if unit != "pipewire-pulse.service" {
                saw_non_pulse = true;
            }
            println!("audio recovery: {unit} is down ({reason}); restarting");
            if ctl.restart(unit, budget.left(), stop) {
                restarted.push(unit);
            } else {
                eprintln!("audio recovery: failed to restart {unit}");
            }
        }
    }
    let pulse_only = attempted && !saw_non_pulse;
    if !restarted.is_empty() {
        println!("audio recovery: restarted {}", restarted.join(", "));
        RestartOutcome { attempted, restarted: true, pulse_only }
    } else {
        RestartOutcome { attempted, restarted: false, pulse_only }
    }
}

/// Checks whether ROCKNIX's PipeWire / `pipewire-pulse` system services died (for example after an HDMI
/// disconnect OOM crash) and restarts any dead unit under cross-process lock, cooldown, consecutive-restart
/// cap, and strict total budget. Never call on the UI thread.
pub fn recover_pipewire_if_dead(reason: &str) -> bool {
    recover_pipewire_if_dead_within(reason, PW_BACKGROUND_RECOVERY_BUDGET, None)
}

/// Like [`recover_pipewire_if_dead`], bounded by an explicit total `budget` and interruptible via `stop`.
pub fn recover_pipewire_if_dead_within(reason: &str, budget: Duration, stop: Option<&AtomicBool>) -> bool {
    #[cfg(not(target_os = "linux"))]
    {
        let _ = (reason, budget, stop);
        false
    }
    #[cfg(all(target_os = "linux", test))]
    {
        let _ = (reason, budget, stop);
        false
    }
    #[cfg(all(target_os = "linux", not(test)))]
    {
        #[cfg(feature = "brick")]
        if native_alsa_host() {
            return false;
        }
        let gate = RecoveryGate::new(
            default_recovery_state_path(),
            PW_CHECK_COOLDOWN,
            PW_RESTART_COOLDOWN,
            PW_MAX_CONSECUTIVE_RESTARTS,
        );
        gate.recover_at(&SystemdControl::system(), monotonic_ms(), reason, budget, stop)
    }
}

/// Resets the cross-process consecutive-restart counter once `pactl` or a Pulse stream succeeds again.
pub fn note_pipewire_healthy() {
    #[cfg(target_os = "linux")]
    note_pipewire_healthy_for(PipeWireHealth::Pulse);
}

/// Resets the cross-process consecutive-restart counter for a verified PipeWire layer.
#[cfg(target_os = "linux")]
pub(crate) fn note_pipewire_healthy_for(scope: PipeWireHealth) {
    #[cfg(not(test))]
    {
        reset_consecutive_restarts_at(&default_recovery_state_path(), scope);
    }
    #[cfg(test)]
    {
        let _ = scope;
    }
}

// ---- Stuck internal headphones route repair (ROCKNIX / Linux PipeWire) -------------------------------------

/// Outcome of probing PipeWire for a stuck internal headphone profile, sink, or port with the jack unplugged.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RouteRepairResult {
    /// PipeWire answered and the active route is already appropriate (speaker, plugged headphones, Bluetooth, USB, or HDMI).
    Healthy,
    /// PipeWire was stuck on an internal headphone route with the jack unplugged and was switched back to the speaker.
    Repaired,
    /// PipeWire (`pactl`) could not be reached (for example while `pipewire-pulse` is down).
    Unreachable,
}

/// PipeWire command needed to move off a stuck internal headphone route back to the built-in speaker.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SpeakerRouteRepair {
    /// Switch a split-profile UCM card (such as H700 `HiFi (Headphones)` to `HiFi (Speaker)`).
    SetCardProfile { card: String, profile: String },
    /// Switch the default sink to a sibling speaker sink on the same ALSA card.
    SetDefaultSink { sink: String },
    /// Switch an internal ALSA sink's active port from an unavailable headphone port to its speaker port.
    SetSinkPort { sink: String, port: String },
}

fn parse_availability_str(s: &str) -> Option<bool> {
    match s.trim().to_ascii_lowercase().as_str() {
        "available" | "yes" => Some(true),
        "not available" | "no" => Some(false),
        _ => None,
    }
}

fn parse_available_value(v: &serde_json::Value) -> Option<bool> {
    v.as_bool().or_else(|| v.as_str().and_then(parse_availability_str))
}

fn is_usb_or_bt_props(props: &serde_json::Value) -> bool {
    let bus = props["device.bus"].as_str().unwrap_or("");
    let api = props["device.api"].as_str().unwrap_or("");
    bus.eq_ignore_ascii_case("usb") || bus.eq_ignore_ascii_case("bluetooth") || api.eq_ignore_ascii_case("bluez5")
}

fn is_internal_alsa_sink(name: &str, sink_obj: Option<&serde_json::Value>) -> bool {
    if !name.starts_with("alsa_output.") {
        return false;
    }
    if matches!(sound_of(Some(name)), Sound::Bluetooth(_) | Sound::Usb | Sound::Hdmi | Sound::Unknown) {
        return false;
    }
    if let Some(obj) = sink_obj {
        if is_usb_or_bt_props(&obj["properties"]) {
            return false;
        }
    }
    true
}

fn is_input_port(name: &str, port: &serde_json::Value) -> bool {
    if port["direction"].as_str().is_some_and(|d| d.eq_ignore_ascii_case("input")) {
        return true;
    }
    if name.starts_with("[In]") {
        return true;
    }
    let lower = name.to_ascii_lowercase();
    lower.contains("mic") && !lower.contains("speaker") && !lower.contains("headphone")
}

fn is_headphone_port(name: &str, port: &serde_json::Value) -> bool {
    if is_input_port(name, port) {
        return false;
    }
    if port["type"].as_str().is_some_and(|t| t.eq_ignore_ascii_case("headphones") || t.eq_ignore_ascii_case("headset")) {
        return true;
    }
    let lower = name.to_ascii_lowercase();
    lower.contains("headphone") && !lower.contains("speaker")
}

fn is_speaker_port(name: &str, port: &serde_json::Value) -> bool {
    if is_input_port(name, port) {
        return false;
    }
    let lower = name.to_ascii_lowercase();
    let desc = port["description"].as_str().unwrap_or("").to_ascii_lowercase();
    if lower.contains("headphone") || lower.contains("headset") || lower.contains("hdmi") || lower.contains("displayport")
        || desc.contains("headphone") || desc.contains("headset") || desc.contains("hdmi") || desc.contains("displayport")
    {
        return false;
    }
    port["type"].as_str().is_some_and(|t| t.eq_ignore_ascii_case("speaker")) || lower.contains("speaker") || desc.contains("speaker")
}

fn card_matches_sink(card: &serde_json::Value, sink_name: &str, sink_obj: Option<&serde_json::Value>) -> bool {
    let Some(card_name) = card["name"].as_str() else { return false };
    if !card_name.starts_with("alsa_card.") {
        return false;
    }
    let lower_card = card_name.to_ascii_lowercase();
    if lower_card.contains(".usb-") || lower_card.starts_with("alsa_card.usb") || is_usb_or_bt_props(&card["properties"]) {
        return false;
    }
    if let Some(obj) = sink_obj {
        if obj["properties"]["device.name"].as_str() == Some(card_name) {
            return true;
        }
        if let (Some(sc), Some(cc)) = (obj["properties"]["alsa.card"].as_str(), card["properties"]["alsa.card"].as_str()) {
            if !sc.is_empty() && sc == cc {
                return true;
            }
        }
    }
    if let (Some(stem), Some(rest)) = (card_name.strip_prefix("alsa_card."), sink_name.strip_prefix("alsa_output.")) {
        if rest == stem || rest.starts_with(&format!("{stem}.")) {
            return true;
        }
    }
    false
}

fn sink_belongs_to_same_card(
    candidate_name: &str,
    candidate_obj: &serde_json::Value,
    cur_name: &str,
    cur_obj: Option<&serde_json::Value>,
    owning_card: Option<&serde_json::Value>,
) -> bool {
    if !is_internal_alsa_sink(candidate_name, Some(candidate_obj)) {
        return false;
    }
    if let Some(card) = owning_card {
        return card_matches_sink(card, candidate_name, Some(candidate_obj));
    }
    if let Some(cur) = cur_obj {
        if let (Some(a), Some(b)) = (cur["properties"]["alsa.card"].as_str(), candidate_obj["properties"]["alsa.card"].as_str()) {
            if !a.is_empty() && a == b {
                return true;
            }
        }
    }
    match (cur_name.rsplit_once('.'), candidate_name.rsplit_once('.')) {
        (Some((a, _)), Some((b, _))) => a == b,
        _ => false,
    }
}

fn port_availability(port: &serde_json::Value) -> Option<bool> {
    port.get("availability")
        .and_then(parse_available_value)
        .or_else(|| port.get("available").and_then(parse_available_value))
}

fn sink_active_port_obj<'a>(sink: &'a serde_json::Value) -> Option<(&'a str, &'a serde_json::Value)> {
    let active = sink["active_port"].as_str()?;
    let ports = sink["ports"].as_array()?;
    ports
        .iter()
        .find(|p| p["name"].as_str() == Some(active))
        .map(|p| (active, p))
}

fn sink_headphone_port_availability(sink: &serde_json::Value, sink_is_hp: bool) -> Option<bool> {
    if let Some((name, port)) = sink_active_port_obj(sink) {
        if is_headphone_port(name, port) || sink_is_hp {
            return port_availability(port);
        }
        return None;
    }
    if !sink_is_hp {
        return None;
    }
    let ports = sink["ports"].as_array()?;
    let mut found = None;
    for port in ports {
        let name = port["name"].as_str().unwrap_or("");
        if is_headphone_port(name, port) {
            match port_availability(port) {
                Some(true) => return Some(true),
                Some(false) => found = Some(false),
                None => {}
            }
        }
    }
    found
}

fn card_headphone_port_availability(card: &serde_json::Value, active_port: Option<&str>) -> Option<bool> {
    let check_port = |name: &str, port: &serde_json::Value| -> Option<bool> {
        if is_headphone_port(name, port) {
            port_availability(port)
        } else {
            None
        }
    };
    if let Some(map) = card["ports"].as_object() {
        if let Some(ap) = active_port {
            if let Some(port) = map.get(ap) {
                if let Some(avail) = check_port(ap, port) {
                    return Some(avail);
                }
            }
        }
        let mut found = None;
        for (name, port) in map {
            match check_port(name, port) {
                Some(true) => return Some(true),
                Some(false) => found = Some(false),
                None => {}
            }
        }
        return found;
    }
    if let Some(arr) = card["ports"].as_array() {
        if let Some(ap) = active_port {
            if let Some(port) = arr.iter().find(|p| p["name"].as_str() == Some(ap)) {
                if let Some(avail) = check_port(ap, port) {
                    return Some(avail);
                }
            }
        }
        let mut found = None;
        for port in arr {
            let name = port["name"].as_str().unwrap_or("");
            match check_port(name, port) {
                Some(true) => return Some(true),
                Some(false) => found = Some(false),
                None => {}
            }
        }
        return found;
    }
    None
}

fn is_headphone_profile_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower.contains("headphone") && !lower.contains("speaker")
}

fn split_ucm_profile(name: &str) -> (&str, Vec<String>) {
    let Some((verb, rest)) = name.split_once(" (") else {
        return (name.trim(), Vec::new());
    };
    let inner = rest.trim_end_matches(')');
    let extras = inner
        .split(',')
        .map(|t| t.trim().to_ascii_lowercase())
        .filter(|t| !t.is_empty() && !t.contains("headphone") && !t.contains("headset") && !t.contains("speaker"))
        .collect();
    (verb.trim(), extras)
}

fn pick_speaker_profile(card: &serde_json::Value, active_profile: &str) -> Option<String> {
    let profiles = card["profiles"].as_object()?;
    let (active_verb, active_extras) = split_ucm_profile(active_profile);
    let mut best: Option<((bool, bool, i32, i64), String)> = None;
    for (name, obj) in profiles {
        if name == active_profile {
            continue;
        }
        let lower = name.to_ascii_lowercase();
        if matches!(lower.as_str(), "off" | "pro-audio") {
            continue;
        }
        if obj.get("available").and_then(parse_available_value) == Some(false) {
            continue;
        }
        if obj["sinks"].as_u64() == Some(0) {
            continue;
        }
        if lower.contains("headphone") || lower.contains("headset") || lower.contains("hdmi") || lower.contains("displayport") {
            continue;
        }
        let (cand_verb, cand_extras) = split_ucm_profile(name);
        let same_verb = cand_verb.eq_ignore_ascii_case(active_verb);
        let explicit_speaker = lower.contains("speaker");
        let plain_verb = same_verb && !name.contains('(');
        if !explicit_speaker && !plain_verb {
            continue;
        }
        let matched = cand_extras.iter().filter(|e| active_extras.contains(e)).count() as i32;
        let mismatched = (cand_extras.len() as i32 - matched) + (active_extras.len() as i32 - matched);
        let priority = obj["priority"].as_i64().unwrap_or(0);
        let score = (same_verb, explicit_speaker, matched - mismatched, priority);
        if best.as_ref().is_none_or(|(best_score, _)| score > *best_score) {
            best = Some((score, name.clone()));
        }
    }
    best.map(|(_, name)| name)
}

#[cfg(target_os = "linux")]
fn find_speaker_sink_for_card(card: &serde_json::Value, sinks_json: &str) -> Option<String> {
    let sinks = serde_json::from_str::<serde_json::Value>(sinks_json).ok()?;
    let arr = sinks.as_array()?;
    let mut best: Option<((bool, bool, bool), String)> = None;
    for s in arr {
        let Some(name) = s["name"].as_str() else { continue };
        if !is_internal_alsa_sink(name, Some(s)) || sound_of(Some(name)) != Sound::Speaker {
            continue;
        }
        if !card_matches_sink(card, name, Some(s)) {
            continue;
        }
        if sink_active_port_obj(s).is_some_and(|(_, p)| port_availability(p) == Some(false)) {
            continue;
        }
        let lower = name.to_ascii_lowercase();
        let has_speaker_port = s["ports"]
            .as_array()
            .is_some_and(|ps| ps.iter().any(|p| p["name"].as_str().is_some_and(|n| is_speaker_port(n, p)) && port_availability(p) != Some(false)));
        let score = (name.ends_with(".HiFi__Speaker__sink"), lower.contains("speaker"), has_speaker_port);
        if best.as_ref().is_none_or(|(b, _)| score > *b) {
            best = Some((score, name.to_string()));
        }
    }
    best.map(|(_, name)| name)
}

/// Plans a PipeWire repair when the default sink is stuck on an internal wired-headphone profile, sink, or port
/// even though no headphones are plugged in (for example after ROCKNIX's `output_monitor` or `hdmi_sense` reacts
/// to HDMI disconnect on an H700 or other UCM handheld).
///
/// Safety guarantees:
/// - Never touches Bluetooth, USB, or HDMI/DisplayPort sinks.
/// - Never switches away from headphones when `wired_jack == Some(true)` or PipeWire reports the headphone port available.
/// - Requires positive proof that headphones are unplugged (`wired_jack == Some(false)`, headphone port `not available`,
///   or headphone card profile `available == false`); unknown jack state is left alone.
pub fn plan_speaker_route_repair(
    default_sink: &str,
    sinks_json: &str,
    cards_json: &str,
    wired_jack: Option<bool>,
) -> Option<SpeakerRouteRepair> {
    let default_sink = default_sink.trim();
    if default_sink.is_empty() || wired_jack == Some(true) {
        return None;
    }
    let sinks_val = serde_json::from_str::<serde_json::Value>(sinks_json).ok();
    let sinks_arr = sinks_val.as_ref().and_then(|v| v.as_array());
    let cur_sink = sinks_arr.and_then(|arr| arr.iter().find(|s| s["name"].as_str() == Some(default_sink)));
    if !is_internal_alsa_sink(default_sink, cur_sink) {
        return None;
    }

    let cards_val = serde_json::from_str::<serde_json::Value>(cards_json).ok();
    let cards_arr = cards_val.as_ref().and_then(|v| v.as_array());
    let owning_card = cards_arr.and_then(|arr| arr.iter().find(|c| card_matches_sink(c, default_sink, cur_sink)));

    let sink_is_hp = sound_of(Some(default_sink)) == Sound::Headphones;
    let active_port = cur_sink.and_then(|s| s["active_port"].as_str());
    let active_port_is_hp = cur_sink.and_then(sink_active_port_obj).is_some_and(|(n, p)| is_headphone_port(n, p));
    let active_profile = owning_card.and_then(|c| c["active_profile"].as_str());
    let active_profile_is_hp = active_profile.is_some_and(is_headphone_profile_name);

    if !sink_is_hp && !active_port_is_hp && !active_profile_is_hp {
        return None;
    }

    let sink_port_avail = cur_sink.and_then(|s| sink_headphone_port_availability(s, sink_is_hp));
    let card_hp_port_avail = owning_card.and_then(|c| card_headphone_port_availability(c, active_port));
    if sink_port_avail == Some(true) || card_hp_port_avail == Some(true) {
        return None;
    }
    let card_profile_unavail = match (owning_card, active_profile) {
        (Some(card), Some(prof)) if active_profile_is_hp => {
            card["profiles"].get(prof).and_then(|p| p.get("available")).and_then(parse_available_value) == Some(false)
        }
        _ => false,
    };

    let proven_unplugged = wired_jack == Some(false)
        || sink_port_avail == Some(false)
        || card_hp_port_avail == Some(false)
        || card_profile_unavail;
    if !proven_unplugged {
        return None;
    }

    // 1. Single sink with multiple ports: switch active port directly from headphones to speaker.
    if active_port_is_hp {
        if let Some(ports) = cur_sink.and_then(|s| s["ports"].as_array()) {
            let best_port = ports
                .iter()
                .filter_map(|p| {
                    let name = p["name"].as_str()?;
                    if Some(name) == active_port || !is_speaker_port(name, p) || port_availability(p) == Some(false) {
                        return None;
                    }
                    Some((p["priority"].as_i64().unwrap_or(0), name.to_string()))
                })
                .max_by_key(|(prio, _)| *prio);
            if let Some((_, port)) = best_port {
                return Some(SpeakerRouteRepair::SetSinkPort { sink: default_sink.to_string(), port });
            }
        }
    }

    // 2. Shared profile with a sibling speaker sink on the same card: switch default sink.
    if let Some(arr) = sinks_arr {
        let mut best_sink: Option<((bool, bool, bool), String)> = None;
        for s in arr {
            let Some(name) = s["name"].as_str() else { continue };
            if name == default_sink || sound_of(Some(name)) != Sound::Speaker {
                continue;
            }
            if !sink_belongs_to_same_card(name, s, default_sink, cur_sink, owning_card) {
                continue;
            }
            if sink_active_port_obj(s).is_some_and(|(_, p)| port_availability(p) == Some(false)) {
                continue;
            }
            let lower = name.to_ascii_lowercase();
            let has_speaker_port = s["ports"]
                .as_array()
                .is_some_and(|ps| ps.iter().any(|p| p["name"].as_str().is_some_and(|n| is_speaker_port(n, p)) && port_availability(p) != Some(false)));
            let score = (name.ends_with(".HiFi__Speaker__sink"), lower.contains("speaker"), has_speaker_port);
            if best_sink.as_ref().is_none_or(|(b, _)| score > *b) {
                best_sink = Some((score, name.to_string()));
            }
        }
        if let Some((_, sink)) = best_sink {
            return Some(SpeakerRouteRepair::SetDefaultSink { sink });
        }
    }

    // 3. Split UCM card profile (ConflictingDevice, e.g. H700 `HiFi (Headphones)` -> `HiFi (Speaker)`).
    if let (Some(card), Some(prof)) = (owning_card, active_profile) {
        if active_profile_is_hp {
            if let (Some(card_name), Some(profile)) = (card["name"].as_str(), pick_speaker_profile(card, prof)) {
                return Some(SpeakerRouteRepair::SetCardProfile { card: card_name.to_string(), profile });
            }
        }
    }

    None
}

/// PipeWire backend for stuck-headphones route repair; mocked in unit tests.
#[cfg(target_os = "linux")]
pub(crate) trait SpeakerRouteControl {
    fn default_sink(&self) -> Option<String>;
    fn list_sinks(&self) -> Option<String>;
    fn list_cards(&self) -> Option<String>;
    fn wired_jack(&self) -> Option<bool>;
    fn set_card_profile(&self, card: &str, profile: &str) -> bool;
    fn set_default_sink(&self, sink: &str) -> bool;
    fn set_sink_port(&self, sink: &str, port: &str) -> bool;
}

/// Executes [`plan_speaker_route_repair`] against `ctl`. After switching a split UCM card profile, also
/// updates the default sink to the new speaker sink so WirePlumber does not keep a stale configured headphone sink.
#[cfg(target_os = "linux")]
pub(crate) fn repair_stuck_headphones_with(
    ctl: &impl SpeakerRouteControl,
    reason: &str,
    settle_polls: usize,
    settle_wait: Duration,
    stop: Option<&AtomicBool>,
) -> RouteRepairResult {
    let stopped = || stop.is_some_and(|s| s.load(Ordering::Acquire));
    if stopped() {
        return RouteRepairResult::Healthy;
    }
    let Some(default_sink) = ctl.default_sink() else {
        return RouteRepairResult::Unreachable;
    };
    let default_sink = default_sink.trim().to_string();
    if matches!(sound_of(Some(&default_sink)), Sound::Bluetooth(_) | Sound::Usb | Sound::Hdmi | Sound::Unknown) {
        return RouteRepairResult::Healthy;
    }
    if stopped() {
        return RouteRepairResult::Healthy;
    }
    let Some(sinks_json) = ctl.list_sinks() else {
        return RouteRepairResult::Unreachable;
    };
    if stopped() {
        return RouteRepairResult::Healthy;
    }
    let cards_json = ctl.list_cards().unwrap_or_default();
    let jack = ctl.wired_jack();
    let Some(action) = plan_speaker_route_repair(&default_sink, &sinks_json, &cards_json, jack) else {
        return RouteRepairResult::Healthy;
    };
    let external_sink_active = || {
        ctl.default_sink().is_some_and(|cur| {
            matches!(sound_of(Some(cur.trim())), Sound::Bluetooth(_) | Sound::Usb | Sound::Hdmi)
        })
    };
    if stopped() || ctl.wired_jack() == Some(true) || external_sink_active() {
        return RouteRepairResult::Healthy;
    }

    match action {
        SpeakerRouteRepair::SetCardProfile { card, profile } => {
            if !ctl.set_card_profile(&card, &profile) {
                return RouteRepairResult::Healthy;
            }
            println!("audio route: switched {card} off stuck headphones profile to {profile} ({reason})");
            let card_val = serde_json::from_str::<serde_json::Value>(&cards_json)
                .ok()
                .and_then(|v| v.as_array()?.iter().find(|c| c["name"].as_str() == Some(card.as_str())).cloned());
            if let Some(card_val) = card_val {
                let tries = settle_polls.max(1);
                for attempt in 0..tries {
                    if stopped() || ctl.wired_jack() == Some(true) || external_sink_active() {
                        break;
                    }
                    if let Some(after_sinks) = ctl.list_sinks() {
                        if let Some(speaker_sink) = find_speaker_sink_for_card(&card_val, &after_sinks) {
                            if stopped() || ctl.wired_jack() == Some(true) || external_sink_active() {
                                break;
                            }
                            let _ = ctl.set_default_sink(&speaker_sink);
                            break;
                        }
                    }
                    if attempt + 1 < tries && !settle_wait.is_zero() {
                        std::thread::sleep(settle_wait);
                    }
                }
            }
            RouteRepairResult::Repaired
        }
        SpeakerRouteRepair::SetDefaultSink { sink } => {
            if !ctl.set_default_sink(&sink) {
                return RouteRepairResult::Healthy;
            }
            println!("audio route: switched default sink off stuck headphones to {sink} ({reason})");
            RouteRepairResult::Repaired
        }
        SpeakerRouteRepair::SetSinkPort { sink, port } => {
            if !ctl.set_sink_port(&sink, &port) {
                return RouteRepairResult::Healthy;
            }
            println!("audio route: switched {sink} off stuck headphones port to {port} ({reason})");
            RouteRepairResult::Repaired
        }
    }
}

#[cfg(target_os = "linux")]
pub(crate) struct PactlRouteControl<'a> {
    pactl: std::ffi::OsString,
    jack_probe: Option<&'a dyn Fn() -> Option<bool>>,
    stop: Option<&'a AtomicBool>,
}

#[cfg(target_os = "linux")]
impl<'a> PactlRouteControl<'a> {
    #[cfg(not(test))]
    fn system(jack_probe: Option<&'a dyn Fn() -> Option<bool>>, stop: Option<&'a AtomicBool>) -> Self {
        Self { pactl: "pactl".into(), jack_probe, stop }
    }

    #[cfg(test)]
    pub(crate) fn with_program_probe(
        pactl: impl Into<std::ffi::OsString>,
        jack_probe: Option<&'a dyn Fn() -> Option<bool>>,
        stop: Option<&'a AtomicBool>,
    ) -> Self {
        Self { pactl: pactl.into(), jack_probe, stop }
    }

    fn run_output(&self, args: &[&str]) -> Option<String> {
        let mut cmd = std::process::Command::new(&self.pactl);
        cmd.args(args).env("LC_ALL", "C");
        let res = match self.stop {
            Some(flag) => crate::proc::run_until(&mut cmd, crate::proc::HELPER, flag),
            None => crate::proc::run_with_timeout(&mut cmd, crate::proc::HELPER),
        };
        res.ok().filter(|o| o.status.success()).map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
    }

    fn run_status(&self, args: &[&str]) -> bool {
        let mut cmd = std::process::Command::new(&self.pactl);
        cmd.args(args).env("LC_ALL", "C");
        let res = match self.stop {
            Some(flag) => crate::proc::status_until(&mut cmd, crate::proc::HELPER, flag),
            None => crate::proc::status_with_timeout(&mut cmd, crate::proc::HELPER),
        };
        res.is_ok_and(|s| s.success())
    }
}

#[cfg(target_os = "linux")]
impl SpeakerRouteControl for PactlRouteControl<'_> {
    fn default_sink(&self) -> Option<String> {
        self.run_output(&["get-default-sink"]).and_then(|s| pactl_default_sink(&s).map(str::to_string))
    }

    fn list_sinks(&self) -> Option<String> {
        self.run_output(&["-f", "json", "list", "sinks"])
    }

    fn list_cards(&self) -> Option<String> {
        self.run_output(&["-f", "json", "list", "cards"])
    }

    fn wired_jack(&self) -> Option<bool> {
        self.jack_probe.and_then(|probe| probe()).or_else(|| wired_jack_in(std::path::Path::new("/")))
    }

    fn set_card_profile(&self, card: &str, profile: &str) -> bool {
        self.run_status(&["set-card-profile", card, profile])
    }

    fn set_default_sink(&self, sink: &str) -> bool {
        self.run_status(&["set-default-sink", sink])
    }

    fn set_sink_port(&self, sink: &str, port: &str) -> bool {
        self.run_status(&["set-sink-port", sink, port])
    }
}

/// Checks PipeWire for a stuck internal headphone route when no headphones are plugged in and repairs it back to the
/// internal speaker without restarting PipeWire. Never call on the UI thread.
pub fn repair_stuck_headphones_route(reason: &str) -> RouteRepairResult {
    repair_stuck_headphones_route_with_jack(reason, None, None)
}

/// Planned PipeWire HDMI dock audio action (`plan_hdmi_route`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HdmiRouteAction {
    /// Default sink already plays on HDMI or DisplayPort.
    AlreadyOnHdmi,
    /// Sound stays on the handheld (headphones, Bluetooth audio, DeviceOnly setting, or H700 without HDMI audio).
    KeptOnDevice,
    /// Switch default sink directly to an existing HDMI / DisplayPort sink.
    SetDefaultSink { sink: String },
    /// Switch the sound card profile to an HDMI / DisplayPort profile (then select its HDMI sink).
    SetCardProfile { card: String, profile: String },
}

/// Result of running HDMI dock audio routing (`route_hdmi_on_dock`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HdmiRouteResult {
    Switched,
    AlreadyOnHdmi,
    KeptOnDevice,
    Unreachable,
}

fn find_hdmi_sink(sinks_json: &str) -> Option<String> {
    let sinks = serde_json::from_str::<serde_json::Value>(sinks_json).ok()?;
    let arr = sinks.as_array()?;
    let mut best: Option<((bool, bool), String)> = None;
    for s in arr {
        let Some(name) = s["name"].as_str() else { continue };
        if sound_of(Some(name)) != Sound::Hdmi {
            continue;
        }
        if sink_active_port_obj(s).is_some_and(|(_, p)| port_availability(p) == Some(false)) {
            continue;
        }
        let lower = name.to_ascii_lowercase();
        let score = (lower.contains("hdmi"), lower.contains("displayport"));
        if best.as_ref().is_none_or(|(b, _)| score > *b) {
            best = Some((score, name.to_string()));
        }
    }
    best.map(|(_, s)| s)
}

fn find_hdmi_card_profile(cards_json: &str) -> Option<(String, String)> {
    let cards = serde_json::from_str::<serde_json::Value>(cards_json).ok()?;
    let arr = cards.as_array()?;
    let mut best: Option<((bool, i64), String, String)> = None;
    for card in arr {
        let Some(card_name) = card["name"].as_str() else { continue };
        let active = card["active_profile"].as_str();
        let Some(profiles) = card["profiles"].as_object() else { continue };
        for (prof_name, prof_val) in profiles {
            if prof_val.get("available").and_then(parse_available_value) == Some(false) {
                continue;
            }
            let lower = prof_name.to_ascii_lowercase();
            let is_hdmi = prof_name == crate::display_out::profile_for(crate::display_out::Sound::Tv)
                || lower.contains("hdmi")
                || lower.contains("displayport");
            if !is_hdmi {
                continue;
            }
            // Prefer exact `"HDMI"` profile (ROCKNIX UCM verb), otherwise highest-priority available HDMI/DP profile.
            let exact = crate::display_out::profile_change(active, crate::display_out::Sound::Tv)
                .is_some_and(|want| want == prof_name);
            let prio = prof_val.get("priority").and_then(|v| v.as_i64()).unwrap_or(0);
            let score = (exact, prio);
            if best.as_ref().is_none_or(|(b, _, _)| score > *b) {
                best = Some((score, card_name.to_string(), prof_name.clone()));
            }
        }
    }
    best.map(|(_, c, p)| (c, p))
}

/// Pure PipeWire HDMI routing planner wired directly to [`crate::display_out::sound_route`].
///
/// Hard priority invariants:
/// - Wired headphones (`wired_jack == Some(true)` or active headphone sink/USB headset) ALWAYS keep audio.
/// - Bluetooth headphones/speakers (`bluez_output.*`) ALWAYS keep audio.
/// - `tv_sound == false` (Allwinner H700 without HDMI audio driver) NEVER touches PipeWire profiles.
/// - `dock_audio_auto == false` (`DockAudio::DeviceOnly`) NEVER switches to HDMI.
pub fn plan_hdmi_route(
    tv_sound: bool,
    dock_audio_auto: bool,
    default_sink: &str,
    sinks_json: &str,
    cards_json: &str,
    wired_jack: Option<bool>,
) -> HdmiRouteAction {
    let default_sink = default_sink.trim();
    let cur = sound_of(if default_sink.is_empty() { None } else { Some(default_sink) });
    let headphones = wired_jack == Some(true) || matches!(cur, Sound::Headphones | Sound::Usb);
    let bluetooth = matches!(cur, Sound::Bluetooth(_));
    let route = crate::display_out::sound_route(crate::display_out::SoundInputs {
        tv: dock_audio_auto,
        tv_speakers: Some(tv_sound),
        headphones,
        bluetooth,
    });
    if route == crate::display_out::Sound::Device {
        return HdmiRouteAction::KeptOnDevice;
    }
    if cur == Sound::Hdmi {
        return HdmiRouteAction::AlreadyOnHdmi;
    }
    if let Some(sink) = find_hdmi_sink(sinks_json) {
        return HdmiRouteAction::SetDefaultSink { sink };
    }
    if let Some((card, profile)) = find_hdmi_card_profile(cards_json) {
        return HdmiRouteAction::SetCardProfile { card, profile };
    }
    HdmiRouteAction::KeptOnDevice
}

/// Executes [`plan_hdmi_route`] against `ctl`, re-checking headphone and Bluetooth priority before every change.
#[cfg(target_os = "linux")]
pub(crate) fn route_hdmi_with(
    ctl: &impl SpeakerRouteControl,
    tv_sound: bool,
    dock_audio_auto: bool,
    reason: &str,
    settle_polls: usize,
    settle_wait: Duration,
    stop: Option<&AtomicBool>,
) -> HdmiRouteResult {
    // Native ALSA hosts manage their own routes, even when TV audio is set to Auto.
    #[cfg(feature = "brick")]
    if native_alsa_host() {
        return HdmiRouteResult::KeptOnDevice;
    }
    let stopped = || stop.is_some_and(|s| s.load(Ordering::Acquire));
    if !tv_sound || !dock_audio_auto || stopped() {
        return HdmiRouteResult::KeptOnDevice;
    }
    let Some(default_sink) = ctl.default_sink() else {
        return HdmiRouteResult::Unreachable;
    };
    let sinks_json = ctl.list_sinks().unwrap_or_default();
    let cards_json = ctl.list_cards().unwrap_or_default();
    let jack = ctl.wired_jack();
    let action = plan_hdmi_route(tv_sound, dock_audio_auto, &default_sink, &sinks_json, &cards_json, jack);
    let private_audio_active = || {
        ctl.wired_jack() == Some(true)
            || ctl
                .default_sink()
                .is_some_and(|cur| matches!(sound_of(Some(cur.trim())), Sound::Headphones | Sound::Usb | Sound::Bluetooth(_)))
    };
    match action {
        HdmiRouteAction::AlreadyOnHdmi => HdmiRouteResult::AlreadyOnHdmi,
        HdmiRouteAction::KeptOnDevice => HdmiRouteResult::KeptOnDevice,
        HdmiRouteAction::SetDefaultSink { sink } => {
            if stopped() || private_audio_active() {
                return HdmiRouteResult::KeptOnDevice;
            }
            if ctl.set_default_sink(&sink) {
                println!("audio route: switched default sink to HDMI {sink} ({reason})");
                HdmiRouteResult::Switched
            } else {
                HdmiRouteResult::KeptOnDevice
            }
        }
        HdmiRouteAction::SetCardProfile { card, profile } => {
            if stopped() || private_audio_active() {
                return HdmiRouteResult::KeptOnDevice;
            }
            if !ctl.set_card_profile(&card, &profile) {
                return HdmiRouteResult::KeptOnDevice;
            }
            println!("audio route: switched {card} profile to {profile} for TV ({reason})");
            let tries = settle_polls.max(1);
            for attempt in 0..tries {
                if stopped() || private_audio_active() {
                    break;
                }
                if let Some(after_sinks) = ctl.list_sinks() {
                    if let Some(hdmi_sink) = find_hdmi_sink(&after_sinks) {
                        if !stopped() && !private_audio_active() {
                            let _ = ctl.set_default_sink(&hdmi_sink);
                        }
                        break;
                    }
                }
                if attempt + 1 < tries && !settle_wait.is_zero() {
                    std::thread::sleep(settle_wait);
                }
            }
            HdmiRouteResult::Switched
        }
    }
}

/// Switches PipeWire audio to HDMI/DisplayPort on dock when `tv_sound && dock_audio_auto` and neither
/// wired headphones nor Bluetooth audio is active. Never call on the UI thread.
pub fn route_hdmi_on_dock(tv_sound: bool, dock_audio_auto: bool, reason: &str) -> HdmiRouteResult {
    if !tv_sound || !dock_audio_auto {
        return HdmiRouteResult::KeptOnDevice;
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = reason;
        HdmiRouteResult::KeptOnDevice
    }
    #[cfg(all(target_os = "linux", test))]
    {
        let _ = reason;
        HdmiRouteResult::KeptOnDevice
    }
    #[cfg(all(target_os = "linux", not(test)))]
    {
        #[cfg(feature = "brick")]
        if native_alsa_host() {
            return HdmiRouteResult::KeptOnDevice;
        }
        let ctl = PactlRouteControl::system(None, None);
        let result = route_hdmi_with(&ctl, tv_sound, dock_audio_auto, reason, 6, Duration::from_millis(120), None);
        if result != HdmiRouteResult::Unreachable {
            note_pipewire_healthy_for(PipeWireHealth::Pulse);
        }
        result
    }
}

/// Like [`repair_stuck_headphones_route`], with an optional live hardware jack probe (for example H700's native ALSA
/// `Headphone Jack` readback) and an interruptible `stop` flag.
pub(crate) fn repair_stuck_headphones_route_with_jack(
    reason: &str,
    jack_probe: Option<&dyn Fn() -> Option<bool>>,
    stop: Option<&AtomicBool>,
) -> RouteRepairResult {
    #[cfg(not(target_os = "linux"))]
    {
        let _ = (reason, jack_probe, stop);
        RouteRepairResult::Healthy
    }
    #[cfg(all(target_os = "linux", test))]
    {
        let _ = (reason, jack_probe, stop);
        RouteRepairResult::Healthy
    }
    #[cfg(all(target_os = "linux", not(test)))]
    {
        #[cfg(feature = "brick")]
        if native_alsa_host() {
            return RouteRepairResult::Healthy;
        }
        let ctl = PactlRouteControl::system(jack_probe, stop);
        let result = repair_stuck_headphones_with(&ctl, reason, 6, Duration::from_millis(120), stop);
        if result != RouteRepairResult::Unreachable {
            note_pipewire_healthy_for(PipeWireHealth::Pulse);
        }
        result
    }
}

#[cfg(test)]
mod tests {

    /// BaseOS's TV output has no mixer: the volume and mute are the samples' own while the route note says HDMI, the
    /// speaker's chain keeps its own (1.0), and a Bluetooth headset keeps BlueALSA's control.
    #[cfg(feature = "brick")]
    #[test]
    fn the_tv_route_carries_volume_and_mute_in_the_samples() {
        let dir = crate::testutil::TestDir::new("hdmi-gain");
        let (run, state) = (dir.join("run"), dir.join("state"));
        std::fs::create_dir_all(&run).unwrap();
        std::fs::create_dir_all(&state).unwrap();
        let at = |route: &str, pct: &str, muted: bool| {
            std::fs::write(run.join("audio-route"), format!("{route}\n")).unwrap();
            std::fs::write(state.join("baseos-volume"), format!("{pct}\n")).unwrap();
            if muted { std::fs::write(state.join("baseos-muted"), "").unwrap(); } else { let _ = std::fs::remove_file(state.join("baseos-muted")); }
            route_gain_in(&run, &state)
        };
        assert_eq!(at("ahubhdmi", "100", false), 1.0);
        let half = at("ahubhdmi", "50", false);
        assert!((half - 10f32.powf(-22.5 / 20.0)).abs() < 1e-4, "{half}");
        let five = at("ahubhdmi", "5", false);
        assert!(five > 0.0 && five < half / 10.0, "{five}");
        assert_eq!(at("ahubhdmi", "0", false), 0.0, "0 % is silence");
        assert_eq!(at("ahubhdmi", "80", true), 0.0, "mute is silence");
        assert_eq!(at("audiocodec", "50", false), 1.0, "back on the panel: the speaker's own chain");
        assert_eq!(at("audiocodec", "80", true), 1.0);
        std::fs::write(run.join("bt-audio"), "AA:BB:CC:DD:EE:FF\n").unwrap();
        assert_eq!(at("ahubhdmi", "50", false), 1.0, "a headset keeps its own control");
        let mut last = 0.0;
        for p in 1..=100u8 {
            let g = hdmi_gain(Some(p), false);
            assert!(g >= last, "{p} % is quieter than the step below");
            last = g;
        }
    }
    use super::*;
    use std::sync::Mutex;

    const SPEAKER: &str = "update: id:0 key:'default.audio.sink' value:'{\"name\":\"alsa_output._sys_devices_platform_sound_sound_card0.HiFi__Speaker__sink\"}' type:'Spa:String:JSON'";
    const BT: &str = "update: id:0 key:'default.audio.sink' value:'{\"name\":\"bluez_output.AC_80_0A_12_34_56.1\"}' type:'Spa:String:JSON'";

    #[test]
    fn the_default_sink_is_read_from_pw_metadata() {
        assert_eq!(default_sink_name(SPEAKER), Some("alsa_output._sys_devices_platform_sound_sound_card0.HiFi__Speaker__sink"));
        assert_eq!(default_sink_name(BT), Some("bluez_output.AC_80_0A_12_34_56.1"));
        // pw-metadata's first line, and the user's choice next to the sink in use: the one in use counts.
        let both = format!(
            "Found \"default\" metadata 32\nupdate: id:0 key:'default.configured.audio.sink' value:'{{\"name\":\"bluez_output.X.1\"}}' type:'Spa:String:JSON'\n{SPEAKER}\n"
        );
        assert_eq!(default_sink_name(&both), Some("alsa_output._sys_devices_platform_sound_sound_card0.HiFi__Speaker__sink"));
        assert_eq!(default_sink_name("update: id:0 key:'default.audio.sink' value:'{ \"name\" : \"bluez_output.Y.1\" }' type:'Spa:String:JSON'"), Some("bluez_output.Y.1"));
    }

    #[test]
    fn the_sink_name_says_where_the_sound_goes() {
        let sink = |n: &str| sound_of(Some(n));
        assert_eq!(sink("alsa_output._sys_devices_platform_sound_sound_card0.HiFi__Speaker__sink"), Sound::Speaker);
        assert_eq!(sink("alsa_output._sys_devices_platform_sound_sound_card0.HiFi__Headphones__sink"), Sound::Headphones);
        assert_eq!(sink("bluez_output.AC_80_0A_12_34_56.1"), Sound::Bluetooth(None));
        assert_eq!(sink("alsa_output.usb-Generic_USB_Audio-00.analog-stereo"), Sound::Usb);
        assert_eq!(sink("alsa_output.platform-hdmi.hdmi-stereo"), Sound::Hdmi);
        assert_eq!(sound_of(None), Sound::Unknown, "PipeWire said nothing: the row says so, it doesn't guess");
    }

    #[test]
    fn a_bluetooth_sink_names_its_device_by_address() {
        assert_eq!(sink_address("bluez_output.ac_80_0A_12_34_56.1").as_deref(), Some("AC:80:0A:12:34:56"));
        for odd in ["alsa_output.x", "bluez_output.AC_80_0A.1", "bluez_output.ZZ_80_0A_12_34_56.1", "bluez_output."] {
            assert_eq!(sink_address(odd), None, "{odd}");
        }
        assert_eq!(pactl_default_sink("\nbluez_output.X.1\n"), Some("bluez_output.X.1"));
        assert_eq!(pactl_default_sink(""), None);
    }

    #[test]
    fn odd_or_missing_pw_metadata_output_has_no_sink() {
        for out in [
            "",
            "Found \"default\" metadata 32\n",
            "update: id:0 key:'default.configured.audio.sink' value:'{\"name\":\"bluez_output.X.1\"}' type:'Spa:String:JSON'",
            "update: id:0 key:'default.audio.sink' value:'{}' type:'Spa:String:JSON'",
            "update: id:0 key:'default.audio.sink' value:'{\"name\":\"\"}' type:'Spa:String:JSON'",
            "update: id:0 key:'default.audio.sink' value:'{\"name\":\"bluez_out",
            "error: no metadata named default",
        ] {
            assert_eq!(default_sink_name(out), None, "{out:?}");
            assert_eq!(output_of(default_sink_name(out)), Output::Speaker, "{out:?} plays as the speaker did before");
        }
    }

    #[test]
    fn the_speaker_gets_the_small_quantum_bluetooth_keeps_rocknixs() {
        assert_eq!(output_of(default_sink_name(SPEAKER)), Output::Speaker);
        assert_eq!(output_of(default_sink_name(BT)), Output::Bluetooth);
        assert_eq!(output_of(Some("bluez_input.AA.0")), Output::Speaker, "a Bluetooth microphone is no sink");
        assert_eq!(output_of(None), Output::Speaker);
        assert_eq!(game_quantum(Output::Speaker, 256), Some(256));
        assert_eq!(game_quantum(Output::Bluetooth, 256), None);
        assert_eq!(game_quantum(Output::Speaker, 0), None, "POCKET_CORE_QUANTUM=0 keeps ROCKNIX's");
    }

    #[test]
    fn only_links_count_as_connections() {
        let names = ["hci0", "hci0:3585", "hci1:12", "hci0:", "hcix:1", "rfkill0", "hci0:abc"].map(String::from);
        assert_eq!(connections(names), vec!["hci0:3585".to_string(), "hci1:12".to_string()]);
        assert!(!may_be_bluetooth(&Some(vec![])), "no link: no Bluetooth sink, no pw-metadata");
        assert!(may_be_bluetooth(&Some(vec!["hci0:1".into()])));
        assert!(may_be_bluetooth(&None), "sysfs unreadable: ask PipeWire");
    }

    /// A system whose links and default sink the test sets, and which notes what was done to it.
    #[derive(Clone, Default)]
    struct Fake(Arc<Mutex<FakeState>>);

    #[derive(Default)]
    struct FakeState {
        links: Option<Vec<String>>,
        sink: Option<String>,
        force_fails: bool,
        asked: usize,
        log: Vec<String>,
    }

    impl Fake {
        fn new(links: &[&str], sink: Option<&str>) -> Fake {
            let f = Fake::default();
            f.set(links, sink);
            f
        }
        fn set(&self, links: &[&str], sink: Option<&str>) {
            let mut s = self.0.lock().unwrap();
            s.links = Some(links.iter().map(|l| l.to_string()).collect());
            s.sink = sink.map(String::from);
        }
        fn log(&self) -> Vec<String> {
            std::mem::take(&mut self.0.lock().unwrap().log)
        }
        fn asked(&self) -> usize {
            self.0.lock().unwrap().asked
        }
    }

    impl System for Fake {
        fn connections(&self) -> Option<Vec<String>> {
            self.0.lock().unwrap().links.clone()
        }
        fn default_sink(&self) -> Option<String> {
            let mut s = self.0.lock().unwrap();
            s.asked += 1;
            s.sink.clone()
        }
        fn force(&self, frames: u32) -> bool {
            let mut s = self.0.lock().unwrap();
            s.log.push(format!("force {frames}"));
            !s.force_fails
        }
        fn restore(&self) {
            self.0.lock().unwrap().log.push("restore".into());
        }
    }

    const BT_SINK: Option<&str> = Some("bluez_output.AA.1");
    const SPK_SINK: Option<&str> = Some("alsa_output.speaker");

    #[test]
    fn on_the_speaker_a_game_sets_256_and_puts_rocknixs_back_at_the_end() {
        let f = Fake::new(&[], SPK_SINK);
        let mut r = Router::start(f.clone(), 256, Arc::default(), Arc::default(), Instant::now());
        assert_eq!((r.output(), f.log(), f.asked()), (Output::Speaker, vec!["force 256".to_string()], 0), "no link: PipeWire isn't asked");
        r.stop();
        assert_eq!(f.log(), ["restore"]);
    }

    #[test]
    fn on_bluetooth_a_game_leaves_the_quantum_alone() {
        let f = Fake::new(&["hci0:12"], BT_SINK);
        let mut r = Router::start(f.clone(), 256, Arc::default(), Arc::default(), Instant::now());
        assert_eq!(r.output(), Output::Bluetooth);
        assert!(r.bluetooth.load(Ordering::Relaxed));
        r.stop();
        assert!(f.log().is_empty(), "nothing set, nothing put back");
    }

    #[test]
    fn a_controller_link_is_still_the_speaker() {
        let f = Fake::new(&["hci0:12"], SPK_SINK);
        let mut r = Router::start(f.clone(), 256, Arc::default(), Arc::default(), Instant::now());
        assert_eq!((r.output(), f.log()), (Output::Speaker, vec!["force 256".to_string()]));
        r.stop();
        assert_eq!(f.log(), ["restore"]);
    }

    #[test]
    fn missing_data_behaves_as_before_the_speaker() {
        // sysfs unreadable and pw-metadata failing (None): the speaker, 256, put back at the end.
        let f = Fake::default();
        let mut r = Router::start(f.clone(), 256, Arc::default(), Arc::default(), Instant::now());
        assert_eq!((r.output(), f.log(), f.asked()), (Output::Speaker, vec!["force 256".to_string()], 1));
        r.stop();
        assert_eq!(f.log(), ["restore"]);
        // pw-metadata failing to set the quantum: nothing to put back, as before.
        let f = Fake::new(&[], SPK_SINK);
        f.0.lock().unwrap().force_fails = true;
        let mut r = Router::start(f.clone(), 256, Arc::default(), Arc::default(), Instant::now());
        r.stop();
        assert_eq!(f.log(), ["force 256"]);
    }

    /// The writer sizes its ALSA buffer by `small` (`audio::Ring`): a buffer shorter than one graph cycle is what made
    /// games on Bluetooth headphones sound broken (2026-10-27). Small only while this game's 256 really runs.
    /// pocket-ui owns the quantum for the games it starts (`POCKET_CORE_QUANTUM_OWNER`): pocket-core's end leaves it, so
    /// the restore comes from pocket-ui's quantum thread, in order and not under a sound.
    #[test]
    fn a_game_pocket_ui_started_leaves_the_restore_to_it() {
        let f = Fake::new(&[], SPK_SINK);
        let mut r = Router::start(f.clone(), 256, Arc::default(), Arc::default(), Instant::now());
        r.owner_restores = true;
        r.stop();
        assert_eq!(f.log(), ["force 256"], "set, not put back");
    }

    /// Audit 2026-10-28: after a wake `forced` was still true while ROCKNIX had put 1024 back; a force that failed
    /// then left `small` set and pocket-core's writer on 10 ms under 1024 cycles. And a quantum above 256 never
    /// gets the short buffer.
    #[test]
    fn small_is_cleared_when_the_force_after_a_wake_fails_and_never_set_above_256() {
        let t0 = Instant::now();
        let small = Arc::new(AtomicBool::new(false));
        let f = Fake::new(&[], SPK_SINK);
        let mut r = Router::start(f.clone(), 256, Arc::default(), small.clone(), t0);
        assert!(small.load(Ordering::Relaxed));
        f.0.lock().unwrap().force_fails = true;
        r.wake(t0 + CHECK_EVERY);
        assert!(!small.load(Ordering::Relaxed), "ROCKNIX's 1024 runs after the wake");
        let small = Arc::new(AtomicBool::new(true));
        let _r = Router::start(Fake::new(&[], SPK_SINK), 512, Arc::default(), small.clone(), t0);
        assert!(!small.load(Ordering::Relaxed), "512 is more than 10 ms holds");
    }

    #[test]
    fn small_follows_the_quantum_that_really_runs() {
        let t0 = Instant::now();
        let small = Arc::new(AtomicBool::new(false));
        let f = Fake::new(&[], SPK_SINK);
        let mut r = Router::start(f.clone(), 256, Arc::default(), small.clone(), t0);
        assert!(small.load(Ordering::Relaxed), "speaker: 256 set");
        f.set(&["hci0:12"], BT_SINK);
        r.tick(t0 + CHECK_EVERY);
        assert!(!small.load(Ordering::Relaxed), "headphones: ROCKNIX's 1024 again");
        f.set(&[], SPK_SINK);
        r.tick(t0 + CHECK_EVERY * 2);
        assert!(small.load(Ordering::Relaxed), "back on the speaker: 256");
        // Starting on Bluetooth, a failed force, and the quantum left alone (POCKET_CORE_QUANTUM=0, the pulse path).
        let small = Arc::new(AtomicBool::new(true));
        let _r = Router::start(Fake::new(&["hci0:12"], BT_SINK), 256, Arc::default(), small.clone(), t0);
        assert!(!small.load(Ordering::Relaxed));
        let f = Fake::new(&[], SPK_SINK);
        f.0.lock().unwrap().force_fails = true;
        let small = Arc::new(AtomicBool::new(true));
        let _r = Router::start(f, 256, Arc::default(), small.clone(), t0);
        assert!(!small.load(Ordering::Relaxed), "pw-metadata failed: ROCKNIX's quantum runs");
        let small = Arc::new(AtomicBool::new(true));
        let _r = Router::start(Fake::new(&[], SPK_SINK), 0, Arc::default(), small.clone(), t0);
        assert!(!small.load(Ordering::Relaxed));
    }

    #[test]
    fn headphones_connecting_mid_game_get_rocknixs_quantum_and_leaving_gets_256_again() {
        let t0 = Instant::now();
        let f = Fake::new(&[], SPK_SINK);
        let mut r = Router::start(f.clone(), 256, Arc::default(), Arc::default(), t0);
        f.log();
        r.tick(t0 + CHECK_EVERY);
        assert_eq!(f.asked(), 0, "nothing connected: PipeWire isn't asked");
        // The link comes; the sink becomes the default a few seconds later.
        f.set(&["hci0:12"], SPK_SINK);
        r.tick(t0 + CHECK_EVERY * 2);
        assert_eq!((r.output(), f.asked()), (Output::Speaker, 1));
        f.set(&["hci0:12"], BT_SINK);
        r.tick(t0 + CHECK_EVERY * 4);
        assert_eq!((r.output(), f.log()), (Output::Bluetooth, vec!["restore".to_string()]));
        // Settled: no more asking while nothing changes.
        let asked = f.asked();
        r.tick(t0 + CHECK_EVERY * 2 + SETTLE + Duration::from_secs(1));
        assert_eq!(f.asked(), asked);
        // Switched off: back to the speaker, 256 again; the end puts ROCKNIX's back.
        f.set(&[], SPK_SINK);
        r.tick(t0 + SETTLE * 3);
        assert_eq!((r.output(), f.log()), (Output::Speaker, vec!["force 256".to_string()]));
        r.stop();
        assert_eq!(f.log(), ["restore"]);
    }

    #[test]
    fn a_wake_sets_256_again_on_the_speaker_only() {
        let t0 = Instant::now();
        let f = Fake::new(&[], SPK_SINK);
        let mut r = Router::start(f.clone(), 256, Arc::default(), Arc::default(), t0);
        f.log();
        r.wake(t0 + Duration::from_secs(60));
        assert_eq!(f.log(), ["force 256"], "ROCKNIX's wake hook put 1024 back");
        // Headphones connected while asleep: ROCKNIX's stays, and the end has nothing to put back.
        f.set(&["hci0:7"], BT_SINK);
        r.wake(t0 + Duration::from_secs(120));
        assert_eq!((r.output(), f.log()), (Output::Bluetooth, vec!["restore".to_string()]));
        r.wake(t0 + Duration::from_secs(180));
        r.stop();
        assert!(f.log().is_empty());
    }

    #[test]
    fn a_kept_quantum_is_neither_changed_nor_put_back() {
        let t0 = Instant::now();
        let f = Fake::new(&[], SPK_SINK);
        let mut r = Router::start(f.clone(), 256, Arc::default(), Arc::default(), t0);
        f.log();
        r.keep();
        f.set(&["hci0:1"], BT_SINK);
        r.tick(t0 + CHECK_EVERY);
        r.wake(t0 + CHECK_EVERY * 2);
        r.stop();
        assert!(f.log().is_empty(), "the next game owns the quantum");
    }

    #[test]
    fn no_configured_quantum_never_touches_it_but_still_follows_the_output() {
        let f = Fake::new(&["hci0:1"], BT_SINK);
        let mut r = Router::start(f.clone(), 0, Arc::default(), Arc::default(), Instant::now());
        assert_eq!(r.output(), Output::Bluetooth);
        f.set(&[], SPK_SINK);
        r.wake(Instant::now());
        r.stop();
        assert_eq!((r.output(), f.log()), (Output::Speaker, Vec::<String>::new()));
    }

    #[test]
    fn the_keeper_thread_sets_and_puts_back_in_order() {
        let f = Fake::new(&[], SPK_SINK);
        // Dropped at once: the restore still comes after the force, and the drop waits for it.
        drop(Keeper::spawn_with(f.clone(), 256, Duration::from_millis(5)));
        assert_eq!(f.log(), ["force 256", "restore"]);
        let k = Keeper::spawn_with(f.clone(), 256, Duration::from_millis(5));
        k.keep();
        drop(k);
        assert_eq!(f.log(), ["force 256"], "kept for the next game");
    }

    /// The Brick's route file read as the system would be: headphones while it names an address, the speaker without it.
    #[cfg(feature = "brick")]
    struct BrickFake(std::path::PathBuf);
    #[cfg(feature = "brick")]
    impl System for BrickFake {
        fn connections(&self) -> Option<Vec<String>> {
            Some(brick_route_in(&self.0).into_iter().collect())
        }
        fn default_sink(&self) -> Option<String> {
            brick_route_in(&self.0).map(|a| brick_sink(&a))
        }
        fn force(&self, _: u32) -> bool {
            false
        }
        fn restore(&self) {}
    }

    #[test]
    fn disconnect_tracker_fires_only_when_headphones_drop_to_speaker() {
        // Bluetooth -> Speaker triggers disconnect auto-pause.
        let mut t = DisconnectTracker::new(RouteKind::BluetoothHeadphones);
        assert!(!t.observe(RouteKind::BluetoothHeadphones));
        assert!(t.observe(RouteKind::Speaker), "BT -> Speaker must trigger auto-pause");
        assert!(!t.observe(RouteKind::Speaker), "repeated speaker polls must not re-trigger");

        // Wired 3.5 mm -> Speaker triggers.
        let mut t = DisconnectTracker::new(RouteKind::WiredHeadphones);
        assert!(t.observe(RouteKind::Speaker), "Wired -> Speaker must trigger");

        // USB headphones -> Speaker triggers.
        let mut t = DisconnectTracker::new(RouteKind::UsbHeadphones);
        assert!(t.observe(RouteKind::Speaker), "USB -> Speaker must trigger");

        // Switching between two headphone outputs must NOT pause; unplugging the last one DOES pause.
        let mut t = DisconnectTracker::new(RouteKind::Speaker);
        assert!(!t.observe(RouteKind::WiredHeadphones), "plugging in headphones never pauses");
        assert!(!t.observe(RouteKind::BluetoothHeadphones), "wired -> BT must not pause");
        assert!(!t.observe(RouteKind::WiredHeadphones), "BT -> wired must not pause");
        assert!(t.observe(RouteKind::Speaker), "wired -> speaker must pause");

        // HDMI/DisplayPort or Unknown -> Speaker never pauses.
        let mut t = DisconnectTracker::new(RouteKind::ExternalDisplay);
        assert!(!t.observe(RouteKind::Speaker), "HDMI -> Speaker is not a headphone unplug");
        let mut t = DisconnectTracker::new(RouteKind::Unknown);
        assert!(!t.observe(RouteKind::Speaker), "Unknown -> Speaker must not falsely pause");

        // Sink classification + wired jack precedence.
        assert_eq!(route_kind_of_sink(BT_SINK), RouteKind::BluetoothHeadphones);
        assert_eq!(route_kind_of_sink(Some("alsa_output.platform-sound.HiFi__Headphones__sink")), RouteKind::WiredHeadphones);
        assert_eq!(route_kind_of_sink(Some("alsa_output.usb-Apple_USB-C.analog-stereo")), RouteKind::UsbHeadphones);
        assert_eq!(route_kind_of_sink(Some("alsa_output.platform-hdmi.stereo")), RouteKind::ExternalDisplay);
        assert_eq!(route_kind_of_sink(SPK_SINK), RouteKind::Speaker);
        assert_eq!(effective_route(RouteKind::Speaker, Some(true)), RouteKind::WiredHeadphones);
        assert_eq!(effective_route(RouteKind::Speaker, Some(false)), RouteKind::Speaker);
        assert_eq!(effective_route(RouteKind::BluetoothHeadphones, Some(false)), RouteKind::BluetoothHeadphones);
    }

    #[test]
    fn wired_jack_sysfs_faults_and_states() {
        let root = crate::testutil::TestDir::new("jack-sysfs");
        // Missing sysfs trees -> None.
        assert_eq!(wired_jack_in(&root), None);

        // h2w switch file: faults (empty/corrupt) and valid states (0/1/2).
        let h2w = root.join("sys/class/switch/h2w");
        std::fs::create_dir_all(&h2w).unwrap();
        for bad in [&b""[..], b"  \n", b"oops", &[0xff, 0xfe]] {
            std::fs::write(h2w.join("state"), bad).unwrap();
            assert_eq!(wired_jack_in(&root), None, "faulty h2w {bad:?} returns None");
        }
        std::fs::write(h2w.join("state"), "0\n").unwrap();
        assert_eq!(wired_jack_in(&root), Some(false));
        std::fs::write(h2w.join("state"), "1\n").unwrap();
        assert_eq!(wired_jack_in(&root), Some(true));
        std::fs::write(h2w.join("state"), "2\n").unwrap();
        assert_eq!(wired_jack_in(&root), Some(true));

        // Remove h2w, test extcon fault & valid states.
        std::fs::remove_file(h2w.join("state")).unwrap();
        let ext = root.join("sys/class/extcon/extcon0");
        std::fs::create_dir_all(&ext).unwrap();
        std::fs::write(ext.join("state"), "USB=1\nMICROPHONE=1\n").unwrap();
        assert_eq!(wired_jack_in(&root), None);
        std::fs::write(ext.join("state"), "HEADPHONE=0\nLINE-OUT=0\n").unwrap();
        assert_eq!(wired_jack_in(&root), Some(false));
        std::fs::write(ext.join("state"), "HEADPHONE=1\nMICROPHONE=0\n").unwrap();
        assert_eq!(wired_jack_in(&root), Some(true));
    }

    #[test]
    fn disconnect_watch_triggers_immediately_and_stops_cleanly_on_drop() {
        use std::sync::atomic::AtomicU8;
        let route = Arc::new(AtomicU8::new(1)); // 1 = BT, 0 = Speaker
        let probe_route = route.clone();
        let (tx, rx) = mpsc::channel();
        let watch = DisconnectWatch::spawn_with(
            RouteKind::BluetoothHeadphones,
            Duration::from_millis(10),
            move || if probe_route.load(Ordering::Acquire) == 1 { RouteKind::BluetoothHeadphones } else { RouteKind::Speaker },
            move || { let _ = tx.send(()); },
        );
        // No disconnect yet while still on Bluetooth.
        assert!(rx.recv_timeout(Duration::from_millis(35)).is_err());
        // Simulate Bluetooth headset dropping to speaker.
        route.store(0, Ordering::Release);
        assert!(rx.recv_timeout(Duration::from_millis(300)).is_ok(), "disconnect watcher must fire promptly");
        // Drop stops the thread cleanly and swiftly.
        let t0 = Instant::now();
        drop(watch);
        assert!(t0.elapsed() < Duration::from_millis(200), "DisconnectWatch::drop took {:?}", t0.elapsed());
    }

    #[cfg(feature = "brick")]
    #[test]
    fn the_brick_follows_its_headphones_by_the_route_file() {
        let dir = tempfile::tempdir().unwrap();
        let (flag, small) = (Arc::new(AtomicBool::new(false)), Arc::new(AtomicBool::new(false)));
        let t0 = Instant::now();
        let mut r = Router::start(BrickFake(dir.path().into()), 0, flag.clone(), small, t0);
        assert_eq!(r.output(), Output::Speaker, "no file: the speaker");
        std::fs::write(dir.path().join("bt-audio"), "AA:BB:CC:DD:EE:FF\n").unwrap();
        r.tick(t0 + CHECK_EVERY);
        assert_eq!(r.output(), Output::Bluetooth);
        assert!(flag.load(Ordering::Relaxed), "the writer hears of it");
        std::fs::write(dir.path().join("bt-audio"), "").unwrap();
        r.tick(t0 + CHECK_EVERY * 2);
        assert_eq!(r.output(), Output::Speaker, "an empty file is no headset");
        assert!(!flag.load(Ordering::Relaxed));
        assert_eq!(output_of(Some(&brick_sink("AA:BB:CC:DD:EE:FF"))), Output::Bluetooth);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn pipewire_recovery_restarts_dead_unit_respects_cooldown_and_timeout() {
        use std::os::unix::fs::PermissionsExt;

        // 1. Unit-state parser distinguishes loaded/dead from active and absent units.
        assert_eq!(parse_unit_state("loaded\nactive\n"), UnitState::LoadedActive);
        assert_eq!(parse_unit_state("loaded\nactivating\n"), UnitState::LoadedActive);
        assert_eq!(parse_unit_state("loaded\nfailed\n"), UnitState::LoadedDead);
        assert_eq!(parse_unit_state("loaded\ninactive\n"), UnitState::LoadedDead);
        assert_eq!(parse_unit_state("not-found\ninactive\n"), UnitState::NotPresent);
        assert_eq!(parse_unit_state("masked\ninactive\n"), UnitState::NotPresent);
        assert_eq!(parse_unit_state(""), UnitState::NotPresent);

        // 2. Real SystemdControl against a fake systemctl script:
        //    - pipewire.service is loaded+active (untouched)
        //    - wireplumber.service is not-found (untouched)
        //    - pipewire-pulse.service starts loaded+failed, becomes active after restart.
        let dir = crate::testutil::TestDir::new("pw-recover");
        let calls_file = dir.join("calls.log");
        let pulse_dead = dir.join("pulse.dead");
        std::fs::write(&pulse_dead, "1").unwrap();
        let fake_systemctl = dir.join("systemctl");
        let script = format!(
            "#!/bin/sh\necho \"$*\" >> \"{}\"\n\
            case \"$1\" in\n\
              show)\n\
                unit=\"$5\"\n\
                case \"$unit\" in\n\
                  pipewire.service) printf 'loaded\\nactive\\n'; exit 0 ;;\n\
                  wireplumber.service) printf 'not-found\\ninactive\\n'; exit 0 ;;\n\
                  pipewire-pulse.service)\n\
                    if [ -f \"{}\" ]; then printf 'loaded\\nfailed\\n'; else printf 'loaded\\nactive\\n'; fi\n\
                    exit 0 ;;\n\
                esac ;;\n\
              restart)\n\
                if [ \"$2\" = \"pipewire-pulse.service\" ]; then rm -f \"{}\"; exit 0; fi\n\
                exit 1 ;;\n\
            esac\n\
            exit 1\n",
            calls_file.display(),
            pulse_dead.display(),
            pulse_dead.display(),
        );
        std::fs::write(&fake_systemctl, script).unwrap();
        std::fs::set_permissions(&fake_systemctl, std::fs::Permissions::from_mode(0o755)).unwrap();

        let ctl = SystemdControl::with_timeouts(&fake_systemctl, Duration::from_secs(2), Duration::from_secs(2));
        let state_file = dir.join("pw-recovery.state");
        let gate = RecoveryGate::new(state_file.clone(), PW_CHECK_COOLDOWN, PW_RESTART_COOLDOWN, PW_MAX_CONSECUTIVE_RESTARTS);
        let t0_ms = 100_000u64;
        assert!(gate.recover_at(&ctl, t0_ms, "hdmi unplug", Duration::from_secs(4), None), "dead pipewire-pulse must be restarted");
        let calls = std::fs::read_to_string(&calls_file).unwrap();
        assert!(calls.contains("restart pipewire-pulse.service"), "expected pulse restart: {calls}");
        assert!(!calls.contains("restart pipewire.service"), "active pipewire must not be restarted: {calls}");
        assert!(!calls.contains("restart wireplumber.service"), "not-found unit must not be restarted: {calls}");

        // 3. Cooldown persists across independent gate instances (simulating pocket-ui and pocket-core).
        std::fs::write(&pulse_dead, "1").unwrap();
        let before_count = calls.lines().count();
        let second_process_gate = RecoveryGate::new(state_file.clone(), PW_CHECK_COOLDOWN, PW_RESTART_COOLDOWN, PW_MAX_CONSECUTIVE_RESTARTS);
        assert!(!second_process_gate.recover_at(&ctl, t0_ms + 5_000, "spam", Duration::from_secs(4), None), "cross-process restart cooldown must throttle");
        assert_eq!(std::fs::read_to_string(&calls_file).unwrap().lines().count(), before_count, "no systemctl calls during cooldown");

        // 4. After restart cooldown passes, a fresh failure recovers again.
        let cd_ms = PW_RESTART_COOLDOWN.as_millis() as u64;
        assert!(second_process_gate.recover_at(&ctl, t0_ms + cd_ms, "later crash", Duration::from_secs(4), None), "recovery allowed after cooldown");
        assert!(!pulse_dead.exists(), "pipewire-pulse restarted after cooldown");

        // 5. A hanging systemctl is cut off cleanly by the strict timeout and total budget.
        let hang_systemctl = dir.join("hang-systemctl");
        std::fs::write(&hang_systemctl, "#!/bin/sh\nexec sleep 30\n").unwrap();
        std::fs::set_permissions(&hang_systemctl, std::fs::Permissions::from_mode(0o755)).unwrap();
        let hang_ctl = SystemdControl::with_timeouts(&hang_systemctl, Duration::from_secs(4), Duration::from_secs(4));
        let started = Instant::now();
        assert_eq!(hang_ctl.unit_state("pipewire-pulse.service", Duration::from_millis(120), None), UnitState::NotPresent);
        assert!(!hang_ctl.restart("pipewire-pulse.service", Duration::from_millis(120), None));
        assert!(started.elapsed() < Duration::from_secs(2), "hanging systemctl exceeded strict timeout: {:?}", started.elapsed());
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn pipewire_recovery_cross_process_lock_prevents_concurrent_restart_and_caps_outage_until_healthy() {
        use std::sync::atomic::AtomicUsize;

        let dir = crate::testutil::TestDir::new("pw-recover-xproc");
        let state_file = dir.join("pw-recovery.state");

        // 1. Concurrent lock: two independent RecoveryGate instances sharing the state file never run
        //    overlapping restarts (second caller backs off immediately while the first holds flock).
        let (entered_tx, entered_rx) = mpsc::channel();
        let (release_tx, release_rx) = mpsc::channel();
        let restarts = Arc::new(AtomicUsize::new(0));

        struct BlockingCtl {
            restarts: Arc<AtomicUsize>,
            entered: Option<mpsc::Sender<()>>,
            release: Option<Mutex<mpsc::Receiver<()>>>,
        }
        impl ServiceControl for BlockingCtl {
            fn unit_state(&self, unit: &str, _: Duration, _: Option<&AtomicBool>) -> UnitState {
                if unit == "pipewire-pulse.service" { UnitState::LoadedDead } else { UnitState::LoadedActive }
            }
            fn restart(&self, unit: &str, _: Duration, _: Option<&AtomicBool>) -> bool {
                if unit != "pipewire-pulse.service" {
                    return false;
                }
                self.restarts.fetch_add(1, Ordering::SeqCst);
                if let Some(tx) = &self.entered {
                    let _ = tx.send(());
                }
                if let Some(rx) = &self.release {
                    let _ = rx.lock().unwrap().recv_timeout(Duration::from_secs(5));
                }
                true
            }
        }

        let path_a = state_file.clone();
        let restarts_a = restarts.clone();
        let t1 = std::thread::spawn(move || {
            let gate_a = RecoveryGate::new(path_a, PW_CHECK_COOLDOWN, PW_RESTART_COOLDOWN, PW_MAX_CONSECUTIVE_RESTARTS);
            let ctl_a = BlockingCtl { restarts: restarts_a, entered: Some(entered_tx), release: Some(Mutex::new(release_rx)) };
            gate_a.recover_at(&ctl_a, 10_000, "process-a", Duration::from_secs(5), None)
        });
        entered_rx.recv_timeout(Duration::from_secs(3)).expect("first caller must enter restart");

        // Second independent gate (second process) tries while first holds the flock, using a timestamp
        // well outside both check and restart cooldowns so ONLY the cross-process lock can block it.
        let gate_b = RecoveryGate::new(state_file.clone(), PW_CHECK_COOLDOWN, PW_RESTART_COOLDOWN, PW_MAX_CONSECUTIVE_RESTARTS);
        let ctl_b = BlockingCtl { restarts: restarts.clone(), entered: None, release: None };
        let t_concurrent = Instant::now();
        assert!(!gate_b.recover_at(&ctl_b, 30_000, "process-b", Duration::from_secs(5), None),
            "concurrent second process must not restart while first holds lock");
        assert!(t_concurrent.elapsed() < Duration::from_millis(500), "lock contention must return immediately");
        assert_eq!(restarts.load(Ordering::SeqCst), 1, "unit must be restarted only once");

        let _ = release_tx.send(());
        assert!(t1.join().unwrap(), "first caller must finish its restart");

        // After first caller releases the lock, cross-process restart cooldown blocks immediate retry.
        assert!(!gate_b.recover_at(&ctl_b, 15_000, "inside-cooldown", Duration::from_secs(5), None),
            "cross-process restart cooldown must block second process after first completes");
        assert_eq!(restarts.load(Ordering::SeqCst), 1);

        // 2. Permanent outage cap: allow at most PW_MAX_CONSECUTIVE_RESTARTS (3) consecutive attempts,
        //    then stop restarting until audio/pactl reports healthy again.
        let cd_ms = PW_RESTART_COOLDOWN.as_millis() as u64;
        assert!(gate_b.recover_at(&ctl_b, 10_000 + cd_ms, "attempt-2", Duration::from_secs(5), None));
        assert!(gate_b.recover_at(&ctl_b, 10_000 + 2 * cd_ms, "attempt-3", Duration::from_secs(5), None));
        assert_eq!(restarts.load(Ordering::SeqCst), 3);

        // 4th and 5th attempts after cooldown must be suppressed by the outage cap.
        assert!(!gate_b.recover_at(&ctl_b, 10_000 + 3 * cd_ms, "capped-4", Duration::from_secs(5), None),
            "outage cap must stop automatic restarts after 3 consecutive failures");
        assert!(!gate_b.recover_at(&ctl_b, 10_000 + 10 * cd_ms, "capped-5", Duration::from_secs(5), None));
        assert_eq!(restarts.load(Ordering::SeqCst), 3);

        // 3. Once audio or pactl succeeds, note_healthy resets the counter so a later crash recovers again.
        gate_b.note_healthy();
        assert!(gate_b.recover_at(&ctl_b, 10_000 + 11 * cd_ms, "after-healthy", Duration::from_secs(5), None),
            "healthy reset must re-enable automatic recovery for a later crash");
        assert_eq!(restarts.load(Ordering::SeqCst), 4);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn pipewire_recovery_honors_total_budget_and_stop_flag_on_hanging_systemctl() {
        use std::os::unix::fs::PermissionsExt;

        let dir = crate::testutil::TestDir::new("pw-recover-budget");
        let hang_systemctl = dir.join("systemctl");
        std::fs::write(&hang_systemctl, "#!/bin/sh\nexec sleep 30\n").unwrap();
        std::fs::set_permissions(&hang_systemctl, std::fs::Permissions::from_mode(0o755)).unwrap();

        // 1. Total budget hard-caps all 3 units combined (even when per-call timeouts are 4 s each).
        let ctl = SystemdControl::with_timeouts(&hang_systemctl, Duration::from_secs(4), Duration::from_secs(4));
        let gate = RecoveryGate::new(dir.join("budget.state"), PW_CHECK_COOLDOWN, PW_RESTART_COOLDOWN, PW_MAX_CONSECUTIVE_RESTARTS);
        let started = Instant::now();
        assert!(!gate.recover_at(&ctl, 10_000, "startup", Duration::from_millis(250), None));
        assert!(started.elapsed() < Duration::from_secs(1),
            "total recovery budget must cap hanging systemctl across all units: {:?}", started.elapsed());

        // 2. Stop flag aborts an in-flight hanging systemctl promptly on shutdown.
        let stop = Arc::new(AtomicBool::new(false));
        let stop_bg = stop.clone();
        let state_path = dir.join("stop.state");
        let ctl_bg = SystemdControl::with_timeouts(&hang_systemctl, Duration::from_secs(10), Duration::from_secs(10));
        let handle = std::thread::spawn(move || {
            let g = RecoveryGate::new(state_path, PW_CHECK_COOLDOWN, PW_RESTART_COOLDOWN, PW_MAX_CONSECUTIVE_RESTARTS);
            g.recover_at(&ctl_bg, 20_000, "exit-stop", Duration::from_secs(10), Some(&stop_bg))
        });
        std::thread::sleep(Duration::from_millis(80));
        let stop_t0 = Instant::now();
        stop.store(true, Ordering::Release);
        assert!(!handle.join().unwrap());
        assert!(stop_t0.elapsed() < Duration::from_secs(1),
            "stop flag must abort hanging systemctl immediately: {:?}", stop_t0.elapsed());
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn pulse_only_outage_cap_is_not_cleared_by_graph_health_but_clears_on_pulse_or_graph_outage() {
        use std::cell::Cell;

        struct ScopedCtl {
            graph_dead: Cell<bool>,
            pulse_dead: Cell<bool>,
            restarts: Cell<u32>,
        }
        impl ServiceControl for ScopedCtl {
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

        let dir = crate::testutil::TestDir::new("pw-recover-scope");
        let gate = RecoveryGate::new(
            dir.join("scope.state"),
            PW_CHECK_COOLDOWN,
            PW_RESTART_COOLDOWN,
            PW_MAX_CONSECUTIVE_RESTARTS,
        );
        let cd_ms = PW_RESTART_COOLDOWN.as_millis() as u64;

        // 1. Partial outage: only pipewire-pulse.service is dead while pipewire.service stays alive.
        //    Native graph opens between retries must NOT reset the consecutive-restart cap.
        let ctl = ScopedCtl { graph_dead: Cell::new(false), pulse_dead: Cell::new(true), restarts: Cell::new(0) };
        for i in 0..PW_MAX_CONSECUTIVE_RESTARTS as u64 {
            assert!(gate.recover_at(&ctl, 10_000 + i * cd_ms, "pulse-only", Duration::from_secs(5), None));
            gate.note_healthy_for(PipeWireHealth::Graph);
        }
        assert_eq!(ctl.restarts.get(), PW_MAX_CONSECUTIVE_RESTARTS);
        assert!(
            !gate.recover_at(&ctl, 10_000 + 4 * cd_ms, "pulse-only-capped", Duration::from_secs(5), None),
            "graph-only health must not defeat the cap for a pipewire-pulse-only outage"
        );
        assert_eq!(ctl.restarts.get(), PW_MAX_CONSECUTIVE_RESTARTS);

        // Once pactl / Pulse succeeds, the cap resets cleanly.
        gate.note_healthy_for(PipeWireHealth::Pulse);
        assert!(gate.recover_at(&ctl, 10_000 + 5 * cd_ms, "after-pactl-ok", Duration::from_secs(5), None));
        assert_eq!(ctl.restarts.get(), PW_MAX_CONSECUTIVE_RESTARTS + 1);

        // 2. Full graph outage: pipewire.service itself died. Graph health DOES clear the counter.
        let gate2 = RecoveryGate::new(
            dir.join("graph.state"),
            PW_CHECK_COOLDOWN,
            PW_RESTART_COOLDOWN,
            PW_MAX_CONSECUTIVE_RESTARTS,
        );
        let graph_ctl = ScopedCtl { graph_dead: Cell::new(true), pulse_dead: Cell::new(false), restarts: Cell::new(0) };
        for i in 0..PW_MAX_CONSECUTIVE_RESTARTS as u64 {
            assert!(gate2.recover_at(&graph_ctl, 10_000 + i * cd_ms, "graph-down", Duration::from_secs(5), None));
        }
        assert!(!gate2.recover_at(&graph_ctl, 10_000 + 4 * cd_ms, "graph-capped", Duration::from_secs(5), None));
        gate2.note_healthy_for(PipeWireHealth::Graph);
        assert!(
            gate2.recover_at(&graph_ctl, 10_000 + 5 * cd_ms, "graph-recovered", Duration::from_secs(5), None),
            "graph health must reset the counter after a core pipewire.service outage"
        );
    }

    /// A program another thread starts while the state file is locked holds the file open until its `exec`: neither the next
    /// recovery nor the cap's reset may be skipped for that.
    #[test]
    #[cfg(target_os = "linux")]
    fn a_program_starting_meanwhile_does_not_keep_the_recovery_lock() {
        struct Forks<'a> {
            state: &'a std::path::Path,
            inherited: std::cell::RefCell<Vec<std::fs::File>>,
        }
        impl ServiceControl for Forks<'_> {
            fn unit_state(&self, unit: &str, _: Duration, _: Option<&AtomicBool>) -> UnitState {
                if unit == "pipewire.service" { UnitState::LoadedDead } else { UnitState::LoadedActive }
            }
            fn restart(&self, _: &str, _: Duration, _: Option<&AtomicBool>) -> bool {
                self.inherited.borrow_mut().push(crate::testutil::inherited_copy(self.state));
                true
            }
        }
        let dir = crate::testutil::TestDir::new("pw-recover-fork");
        let state = dir.join("fork.state");
        let gate = RecoveryGate::new(state.clone(), PW_CHECK_COOLDOWN, PW_RESTART_COOLDOWN, PW_MAX_CONSECUTIVE_RESTARTS);
        let ctl = Forks { state: &state, inherited: Default::default() };
        let cd_ms = PW_RESTART_COOLDOWN.as_millis() as u64;
        let budget = Duration::from_secs(5);
        for i in 0..PW_MAX_CONSECUTIVE_RESTARTS as u64 {
            assert!(gate.recover_at(&ctl, 10_000 + i * cd_ms, "down", budget, None), "restart {i}");
        }
        assert!(!gate.recover_at(&ctl, 10_000 + 4 * cd_ms, "capped", budget, None));
        gate.note_healthy_for(PipeWireHealth::Graph);
        assert!(gate.recover_at(&ctl, 10_000 + 5 * cd_ms, "after it was healthy", budget, None), "the reset was not skipped");
        assert!(ctl.inherited.borrow().len() > PW_MAX_CONSECUTIVE_RESTARTS as usize, "the copies were there all along");
    }

    /// After headphones connected from the pause menu the wait ends as soon as the default sink plays on them (a few
    /// polls), after they went as soon as it no longer does; another device's sink is not theirs; PipeWire answering
    /// with no sink counts as not on them; and the wait gives up at its bound.
    #[test]
    fn the_sound_following_headphones_is_awaited_until_the_sink_is_theirs_or_no_longer() {
        let addr = "AC:80:0A:12:34:56";
        fn seq(sinks: Vec<Option<&'static str>>) -> impl FnMut() -> Option<Option<String>> {
            let mut it = sinks.into_iter().map(|s| s.map(str::to_string));
            move || Some(it.next().unwrap_or(None))
        }
        let (within, every) = (Duration::from_secs(2), Duration::from_millis(1));
        let mine = Some("bluez_output.AC_80_0A_12_34_56.1");
        let other = Some("bluez_output.00_00_5E_00_53_01.1");
        let speaker = Some("alsa_output.platform-sound.HiFi__Speaker__sink");
        assert!(settle_sink(addr, true, within, every, seq(vec![speaker, other, mine])));
        assert!(settle_sink(&addr.to_lowercase(), true, within, every, seq(vec![mine])), "the address in any case");
        assert!(settle_sink(addr, false, within, every, seq(vec![mine, mine, speaker])));
        assert!(settle_sink(addr, false, within, every, seq(vec![None])), "no sink named: not on the headphones");
        let t0 = Instant::now();
        assert!(!settle_sink(addr, true, Duration::from_millis(30), Duration::from_millis(5), || Some(speaker.map(str::to_string))), "never there");
        assert!(t0.elapsed() < Duration::from_secs(1), "{:?}", t0.elapsed());
    }

    /// Disconnecting headphones: a `pw-metadata` that fails (no answer) is not taken for the sink having moved off
    /// them. The wait asks again and ends when PipeWire really says the speaker; if it never answers, the wait uses
    /// its whole bound (not less, not much more) and says the sound did not follow.
    #[test]
    fn a_failed_sink_ask_on_disconnect_is_not_taken_for_the_sink_moving() {
        let addr = "AC:80:0A:12:34:56";
        let mine = || Some(Some("bluez_output.AC_80_0A_12_34_56.1".to_string()));
        let speaker = || Some(Some("alsa_output.platform-sound.HiFi__Speaker__sink".to_string()));
        let mut asked = 0;
        let mut answers = vec![mine(), None, None, mine(), speaker()].into_iter();
        let followed = settle_sink(addr, false, Duration::from_secs(2), Duration::from_millis(1), || {
            asked += 1;
            answers.next().unwrap_or(None)
        });
        assert!(followed);
        assert_eq!(asked, 5, "the failed asks did not end the wait; the speaker's answer did");

        let (within, t0) = (Duration::from_millis(60), Instant::now());
        assert!(!settle_sink(addr, false, within, Duration::from_millis(25), || None), "never answered: not followed");
        let took = t0.elapsed();
        assert!(took >= within && took < within + Duration::from_millis(500), "{took:?}");
    }

    #[test]
    fn h700_and_linux_stuck_headphones_route_repairs_to_speaker_and_preserves_jack_bt_usb() {
        const H700_CARD: &str = "alsa_card._sys_devices_platform_soc_5096000.codec_sound_card0";
        const H700_HP: &str = "alsa_output._sys_devices_platform_soc_5096000.codec_sound_card0.HiFi__Headphones__sink";
        const H700_SPK: &str = "alsa_output._sys_devices_platform_soc_5096000.codec_sound_card0.HiFi__Speaker__sink";

        // 1. Allwinner H700 after HDMI unplug: ROCKNIX's output_monitor forced HiFi (Headphones) while Headphone Jack is out.
        let h700_sinks = format!(
            r#"[{{"index":54,"name":"{H700_HP}","state":"SUSPENDED","properties":{{"device.api":"alsa","alsa.card":"0"}},"ports":[{{"name":"[Out] Headphones","type":"Headphones","priority":200,"availability":"not available"}}],"active_port":"[Out] Headphones"}}]"#
        );
        let h700_cards = format!(
            r#"[{{"index":42,"name":"{H700_CARD}","properties":{{"device.api":"alsa","alsa.card":"0"}},"active_profile":"HiFi (Headphones)","profiles":{{"off":{{"sinks":0,"priority":0,"available":true}},"HiFi (Headphones)":{{"sinks":1,"priority":8200,"available":false}},"HiFi (Speaker)":{{"sinks":1,"priority":8100,"available":true}}}},"ports":{{"[Out] Headphones":{{"type":"Headphones","availability":"not available","direction":"output"}},"[Out] Speaker":{{"type":"Speaker","availability":"available","direction":"output"}}}}}}]"#
        );
        assert_eq!(
            plan_speaker_route_repair(H700_HP, &h700_sinks, &h700_cards, Some(false)),
            Some(SpeakerRouteRepair::SetCardProfile {
                card: H700_CARD.into(),
                profile: "HiFi (Speaker)".into(),
            })
        );
        // Even without a kernel jack readback, PipeWire's explicit "not available" / profile available=false proves unplugged.
        assert_eq!(
            plan_speaker_route_repair(H700_HP, &h700_sinks, &h700_cards, None),
            Some(SpeakerRouteRepair::SetCardProfile {
                card: H700_CARD.into(),
                profile: "HiFi (Speaker)".into(),
            })
        );

        // 2. Counter-probe: wired headphones actually plugged in -> NEVER switch away from headphones.
        assert_eq!(plan_speaker_route_repair(H700_HP, &h700_sinks, &h700_cards, Some(true)), None);
        let h700_sinks_in = h700_sinks.replace("not available", "available");
        let h700_cards_in = h700_cards
            .replace("\"available\":false", "\"available\":true")
            .replace("\"availability\":\"not available\"", "\"availability\":\"available\"");
        assert_eq!(plan_speaker_route_repair(H700_HP, &h700_sinks_in, &h700_cards_in, None), None);
        assert_eq!(plan_speaker_route_repair(H700_HP, &h700_sinks_in, &h700_cards_in, Some(true)), None);

        // 3. Counter-probe: Bluetooth, USB, or HDMI default sink -> NEVER touched even if codec card sits on headphones.
        assert_eq!(plan_speaker_route_repair("bluez_output.AC_80_0A_12_34_56.1", &h700_sinks, &h700_cards, Some(false)), None);
        assert_eq!(plan_speaker_route_repair("alsa_output.usb-Generic_DAC-00.analog-stereo", &h700_sinks, &h700_cards, Some(false)), None);
        assert_eq!(plan_speaker_route_repair("alsa_output.platform-hdmi.stereo", &h700_sinks, &h700_cards, Some(false)), None);

        // 4. Counter-probe: unknown jack state (no kernel switch, PipeWire availability unknown) -> NEVER guesses.
        let unknown_sinks = h700_sinks.replace("not available", "availability unknown");
        let unknown_cards = h700_cards
            .replace("\"available\":false", "\"available\":true")
            .replace("\"availability\":\"not available\"", "\"availability\":\"availability unknown\"");
        assert_eq!(plan_speaker_route_repair(H700_HP, &unknown_sinks, &unknown_cards, None), None);

        // 5. Split UCM with capture device (e.g. Rockchip ES8388): preserves Mic and ignores HDMI profile.
        let es_cards = r#"[{"index":43,"name":"alsa_card.platform-es8388","properties":{"device.api":"alsa"},"active_profile":"HiFi (Headphones, Mic)","profiles":{"off":{"sinks":0,"priority":0,"available":true},"HDMI":{"sinks":1,"priority":9000,"available":true},"HiFi (Headphones, Mic)":{"sinks":1,"priority":8200,"available":false},"HiFi (Speaker)":{"sinks":1,"priority":8000,"available":true},"HiFi (Speaker, Mic)":{"sinks":1,"priority":8100,"available":true}},"ports":{}}]"#;
        let es_sinks = r#"[{"index":61,"name":"alsa_output.platform-es8388.HiFi__Headphones__sink","properties":{"device.api":"alsa"},"ports":[],"active_port":null}]"#;
        assert_eq!(
            plan_speaker_route_repair("alsa_output.platform-es8388.HiFi__Headphones__sink", es_sinks, es_cards, Some(false)),
            Some(SpeakerRouteRepair::SetCardProfile {
                card: "alsa_card.platform-es8388".into(),
                profile: "HiFi (Speaker, Mic)".into(),
            })
        );

        // 6. Dual-sink shared HiFi profile (e.g. SM8250 after hdmi_sense picked HiFi__Headphones__sink): switches default sink.
        let dual_sinks = format!(
            r#"[{{"index":60,"name":"{H700_HP}","properties":{{"device.api":"alsa"}},"ports":[{{"name":"[Out] Headphones","type":"Headphones","availability":"not available"}}],"active_port":"[Out] Headphones"}},{{"index":61,"name":"{H700_SPK}","properties":{{"device.api":"alsa"}},"ports":[{{"name":"[Out] Speaker","type":"Speaker","availability":"available"}}],"active_port":"[Out] Speaker"}}]"#
        );
        let shared_cards = format!(
            r#"[{{"index":42,"name":"{H700_CARD}","properties":{{"device.api":"alsa"}},"active_profile":"HiFi","profiles":{{"HiFi":{{"sinks":2,"priority":8192,"available":true}}}},"ports":{{}}}}]"#
        );
        assert_eq!(
            plan_speaker_route_repair(H700_HP, &dual_sinks, &shared_cards, Some(false)),
            Some(SpeakerRouteRepair::SetDefaultSink { sink: H700_SPK.into() })
        );
        assert_eq!(plan_speaker_route_repair(H700_HP, &dual_sinks, &shared_cards, Some(true)), None);

        // 7. Single ALSA sink with headphone and speaker ports: switches active sink port directly.
        let single_sink = r#"[{"index":70,"name":"alsa_output.platform-sound.analog-stereo","properties":{"device.api":"alsa"},"ports":[{"name":"analog-output-headphones","type":"Headphones","priority":9000,"availability":"not available"},{"name":"analog-output-speaker","type":"Speaker","priority":10000,"availability":"availability unknown"}],"active_port":"analog-output-headphones"}]"#;
        assert_eq!(
            plan_speaker_route_repair("alsa_output.platform-sound.analog-stereo", single_sink, "[]", Some(false)),
            Some(SpeakerRouteRepair::SetSinkPort {
                sink: "alsa_output.platform-sound.analog-stereo".into(),
                port: "analog-output-speaker".into(),
            })
        );
        assert_eq!(plan_speaker_route_repair("alsa_output.platform-sound.analog-stereo", single_sink, "[]", Some(true)), None);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn pactl_speaker_route_repair_switches_h700_profile_and_updates_default_sink() {
        use std::os::unix::fs::PermissionsExt;

        let dir = crate::testutil::TestDir::new("pactl-spk-repair");
        let mode_file = dir.join("mode");
        let calls_file = dir.join("calls.log");
        let fake_pactl = dir.join("pactl");
        std::fs::write(&mode_file, "hp").unwrap();

        let script = format!(
            "#!/bin/sh\n\
            echo \"$*\" >> \"{calls}\"\n\
            mode=$(cat \"{mode}\")\n\
            case \"$*\" in\n\
              get-default-sink)\n\
                if [ \"$mode\" = \"dead\" ]; then exit 1; fi\n\
                if [ \"$mode\" = \"spk\" ]; then\n\
                  echo 'alsa_output._sys_devices_platform_soc_5096000.codec_sound_card0.HiFi__Speaker__sink'\n\
                else\n\
                  echo 'alsa_output._sys_devices_platform_soc_5096000.codec_sound_card0.HiFi__Headphones__sink'\n\
                fi\n\
                exit 0 ;;\n\
              \"-f json list sinks\")\n\
                if [ \"$mode\" = \"dead\" ]; then exit 1; fi\n\
                if [ \"$mode\" = \"spk\" ]; then\n\
                  printf '%s\\n' '[{{\"index\":55,\"name\":\"alsa_output._sys_devices_platform_soc_5096000.codec_sound_card0.HiFi__Speaker__sink\",\"properties\":{{\"device.api\":\"alsa\"}},\"ports\":[{{\"name\":\"[Out] Speaker\",\"type\":\"Speaker\",\"availability\":\"available\"}}],\"active_port\":\"[Out] Speaker\"}}]'\n\
                else\n\
                  printf '%s\\n' '[{{\"index\":54,\"name\":\"alsa_output._sys_devices_platform_soc_5096000.codec_sound_card0.HiFi__Headphones__sink\",\"properties\":{{\"device.api\":\"alsa\"}},\"ports\":[{{\"name\":\"[Out] Headphones\",\"type\":\"Headphones\",\"availability\":\"not available\"}}],\"active_port\":\"[Out] Headphones\"}}]'\n\
                fi\n\
                exit 0 ;;\n\
              \"-f json list cards\")\n\
                if [ \"$mode\" = \"spk\" ]; then\n\
                  printf '%s\\n' '[{{\"index\":42,\"name\":\"alsa_card._sys_devices_platform_soc_5096000.codec_sound_card0\",\"properties\":{{\"device.api\":\"alsa\"}},\"active_profile\":\"HiFi (Speaker)\",\"profiles\":{{\"HiFi (Headphones)\":{{\"sinks\":1,\"priority\":8200,\"available\":false}},\"HiFi (Speaker)\":{{\"sinks\":1,\"priority\":8100,\"available\":true}}}},\"ports\":{{}}}}]'\n\
                else\n\
                  printf '%s\\n' '[{{\"index\":42,\"name\":\"alsa_card._sys_devices_platform_soc_5096000.codec_sound_card0\",\"properties\":{{\"device.api\":\"alsa\"}},\"active_profile\":\"HiFi (Headphones)\",\"profiles\":{{\"HiFi (Headphones)\":{{\"sinks\":1,\"priority\":8200,\"available\":false}},\"HiFi (Speaker)\":{{\"sinks\":1,\"priority\":8100,\"available\":true}}}},\"ports\":{{}}}}]'\n\
                fi\n\
                exit 0 ;;\n\
              \"set-card-profile alsa_card._sys_devices_platform_soc_5096000.codec_sound_card0 HiFi (Speaker)\")\n\
                printf 'spk' > \"{mode}\"\n\
                exit 0 ;;\n\
              \"set-default-sink alsa_output._sys_devices_platform_soc_5096000.codec_sound_card0.HiFi__Speaker__sink\")\n\
                exit 0 ;;\n\
            esac\n\
            exit 1\n",
            calls = calls_file.display(),
            mode = mode_file.display(),
        );
        std::fs::write(&fake_pactl, script).unwrap();
        std::fs::set_permissions(&fake_pactl, std::fs::Permissions::from_mode(0o755)).unwrap();

        // Headphones plugged in: zero mutations, stays Healthy.
        let jack_in = || Some(true);
        let ctl_in = PactlRouteControl::with_program_probe(&fake_pactl, Some(&jack_in), None);
        assert_eq!(repair_stuck_headphones_with(&ctl_in, "test-jack-in", 2, Duration::from_millis(1), None), RouteRepairResult::Healthy);
        let calls = std::fs::read_to_string(&calls_file).unwrap();
        assert!(!calls.contains("set-card-profile") && !calls.contains("set-default-sink"), "plugged jack must not switch: {calls}");

        // Headphone Jack = out: switches card profile to HiFi (Speaker) AND updates default sink to Speaker.
        std::fs::write(&calls_file, "").unwrap();
        let jack_out = || Some(false);
        let ctl_out = PactlRouteControl::with_program_probe(&fake_pactl, Some(&jack_out), None);
        assert_eq!(repair_stuck_headphones_with(&ctl_out, "display-panel-return", 3, Duration::from_millis(1), None), RouteRepairResult::Repaired);
        let calls = std::fs::read_to_string(&calls_file).unwrap();
        assert!(calls.contains("set-card-profile alsa_card._sys_devices_platform_soc_5096000.codec_sound_card0 HiFi (Speaker)"), "{calls}");
        assert!(calls.contains("set-default-sink alsa_output._sys_devices_platform_soc_5096000.codec_sound_card0.HiFi__Speaker__sink"), "{calls}");

        // Second pass once already on Speaker: Healthy, zero mutations.
        std::fs::write(&calls_file, "").unwrap();
        assert_eq!(repair_stuck_headphones_with(&ctl_out, "second-pass", 2, Duration::from_millis(1), None), RouteRepairResult::Healthy);
        let calls = std::fs::read_to_string(&calls_file).unwrap();
        assert!(!calls.contains("set-card-profile") && !calls.contains("set-default-sink"), "{calls}");

        // Dead pipewire-pulse: returns Unreachable so caller can fall back to service recovery.
        std::fs::write(&mode_file, "dead").unwrap();
        assert_eq!(repair_stuck_headphones_with(&ctl_out, "pulse-down", 2, Duration::from_millis(1), None), RouteRepairResult::Unreachable);
    }

    #[test]
    fn effective_route_ignores_stale_wired_headphones_sink_when_jack_is_unplugged() {
        // Mid-game HDMI unplug without headphones: kernel jack is explicitly unplugged (Some(false)).
        // A transient HiFi__Headphones__sink followed by repair back to Speaker must not trigger a false headphone pause.
        let mut tracker = DisconnectTracker::new(effective_route(RouteKind::Speaker, Some(false)));
        assert_eq!(effective_route(RouteKind::WiredHeadphones, Some(false)), RouteKind::Speaker);
        assert!(!tracker.observe(effective_route(RouteKind::WiredHeadphones, Some(false))));
        assert!(!tracker.observe(effective_route(RouteKind::Speaker, Some(false))));

        // Real wired headphones plugged in -> unplugged still pauses immediately even before PipeWire changes the sink.
        let mut tracker = DisconnectTracker::new(effective_route(RouteKind::WiredHeadphones, Some(true)));
        assert_eq!(effective_route(RouteKind::WiredHeadphones, Some(true)), RouteKind::WiredHeadphones);
        assert!(tracker.observe(effective_route(RouteKind::WiredHeadphones, Some(false))), "real wired unplug must pause");
        assert!(!tracker.observe(effective_route(RouteKind::Speaker, Some(false))), "must not double-pause when sink catches up");

        // Devices without a kernel jack switch (wired_jack = None) keep sink-based wired headphone detection.
        let mut tracker = DisconnectTracker::new(effective_route(RouteKind::WiredHeadphones, None));
        assert!(tracker.observe(effective_route(RouteKind::Speaker, None)));
    }

    #[test]
    fn usb_headphones_sink_named_headphone_classifies_as_usb_and_ignores_internal_jack_unplug() {
        for sink in [
            "alsa_output.usb-HyperX_Cloud_Headphones-00.analog-stereo",
            "alsa_output.usb-Generic_USB_Headphone_Set-00.analog-stereo",
            "alsa_output.pci-0000_00_14.0.usb-C_Headphones-00.analog-stereo",
        ] {
            assert_eq!(sound_of(Some(sink)), Sound::Usb, "{sink} must classify as USB before wired headphones");
            assert_eq!(route_kind_of_sink(Some(sink)), RouteKind::UsbHeadphones);
            assert_eq!(
                effective_route(route_kind_of_sink(Some(sink)), Some(false)),
                RouteKind::UsbHeadphones,
                "unplugged internal 3.5 mm jack must not demote active USB headphones {sink} to Speaker"
            );
        }

        // Unplugging the internal 3.5 mm jack while audio plays over USB headphones must not trigger auto-pause.
        let usb_hp = route_kind_of_sink(Some("alsa_output.usb-HyperX_Cloud_Headphones-00.analog-stereo"));
        let mut tracker = DisconnectTracker::new(effective_route(usb_hp, Some(true)));
        assert!(!tracker.observe(effective_route(usb_hp, Some(false))));
        assert!(!tracker.observe(effective_route(usb_hp, Some(false))));
        // Unplugging the USB headphones themselves so PipeWire falls back to Speaker still pauses.
        assert!(tracker.observe(effective_route(RouteKind::Speaker, Some(false))));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn repair_stuck_headphones_respects_late_hdmi_bt_usb_and_live_jack_reinsert() {
        use std::cell::{Cell, RefCell};

        const H700_CARD: &str = "alsa_card._sys_devices_platform_soc_5096000.codec_sound_card0";
        const H700_HP: &str = "alsa_output._sys_devices_platform_soc_5096000.codec_sound_card0.HiFi__Headphones__sink";
        const H700_SPK: &str = "alsa_output._sys_devices_platform_soc_5096000.codec_sound_card0.HiFi__Speaker__sink";
        let hp_sinks = format!(
            r#"[{{"index":54,"name":"{H700_HP}","properties":{{"device.api":"alsa"}},"ports":[{{"name":"[Out] Headphones","type":"Headphones","availability":"not available"}}],"active_port":"[Out] Headphones"}}]"#
        );
        let spk_sinks = format!(
            r#"[{{"index":55,"name":"{H700_SPK}","properties":{{"device.api":"alsa"}},"ports":[{{"name":"[Out] Speaker","type":"Speaker","availability":"available"}}],"active_port":"[Out] Speaker"}}]"#
        );
        let cards = format!(
            r#"[{{"index":42,"name":"{H700_CARD}","properties":{{"device.api":"alsa"}},"active_profile":"HiFi (Headphones)","profiles":{{"HiFi (Headphones)":{{"sinks":1,"priority":8200,"available":false}},"HiFi (Speaker)":{{"sinks":1,"priority":8100,"available":true}}}},"ports":{{}}}}]"#
        );

        struct RaceCtl {
            default_sink: RefCell<String>,
            sinks_after_profile: String,
            sinks_before_profile: String,
            cards: String,
            jack: Cell<Option<bool>>,
            on_profile_switch_sink: Option<String>,
            on_profile_switch_jack: Option<bool>,
            profile_switched: Cell<bool>,
            default_sink_sets: RefCell<Vec<String>>,
        }
        impl SpeakerRouteControl for RaceCtl {
            fn default_sink(&self) -> Option<String> {
                Some(self.default_sink.borrow().clone())
            }
            fn list_sinks(&self) -> Option<String> {
                Some(if self.profile_switched.get() {
                    self.sinks_after_profile.clone()
                } else {
                    self.sinks_before_profile.clone()
                })
            }
            fn list_cards(&self) -> Option<String> {
                Some(self.cards.clone())
            }
            fn wired_jack(&self) -> Option<bool> {
                self.jack.get()
            }
            fn set_card_profile(&self, _card: &str, _profile: &str) -> bool {
                self.profile_switched.set(true);
                if let Some(ref sink) = self.on_profile_switch_sink {
                    *self.default_sink.borrow_mut() = sink.clone();
                }
                if let Some(j) = self.on_profile_switch_jack {
                    self.jack.set(Some(j));
                }
                true
            }
            fn set_default_sink(&self, sink: &str) -> bool {
                self.default_sink_sets.borrow_mut().push(sink.to_string());
                true
            }
            fn set_sink_port(&self, _sink: &str, _port: &str) -> bool {
                true
            }
        }

        // 1. After SetCardProfile, an HDMI/DisplayPort, Bluetooth, or USB sink becomes default -> MUST NOT overwrite it with Speaker.
        for external in [
            "alsa_output.platform-hdmi-sound.stereo",
            "alsa_output.pci-0000_00_1f.3.displayport-stereo",
            "bluez_output.AC_80_0A_12_34_56.1",
            "alsa_output.usb-HyperX_Cloud_Headphones-00.analog-stereo",
        ] {
            let ctl = RaceCtl {
                default_sink: RefCell::new(H700_HP.into()),
                sinks_before_profile: hp_sinks.clone(),
                sinks_after_profile: spk_sinks.clone(),
                cards: cards.clone(),
                jack: Cell::new(Some(false)),
                on_profile_switch_sink: Some(external.into()),
                on_profile_switch_jack: None,
                profile_switched: Cell::new(false),
                default_sink_sets: RefCell::new(Vec::new()),
            };
            let _ = repair_stuck_headphones_with(&ctl, "race-external", 3, Duration::from_millis(1), None);
            assert!(
                ctl.default_sink_sets.borrow().is_empty(),
                "late {external} sink must not be overwritten by Speaker: {:?}",
                ctl.default_sink_sets.borrow()
            );
        }

        // 2. Wired jack reinserted during settle -> MUST NOT switch default sink to Speaker.
        let ctl_jack = RaceCtl {
            default_sink: RefCell::new(H700_HP.into()),
            sinks_before_profile: hp_sinks.clone(),
            sinks_after_profile: spk_sinks.clone(),
            cards: cards.clone(),
            jack: Cell::new(Some(false)),
            on_profile_switch_sink: None,
            on_profile_switch_jack: Some(true),
            profile_switched: Cell::new(false),
            default_sink_sets: RefCell::new(Vec::new()),
        };
        let _ = repair_stuck_headphones_with(&ctl_jack, "race-jack-in", 3, Duration::from_millis(1), None);
        assert!(ctl_jack.default_sink_sets.borrow().is_empty(), "live jack reinsertion must abort Speaker set-default-sink");

        // 3. PactlRouteControl::with_program_probe re-reads the live probe instead of caching a sticky jack_out.
        let live_jack = AtomicBool::new(false);
        let probe = || Some(live_jack.load(Ordering::Acquire));
        let ctl_probe = PactlRouteControl::with_program_probe("pactl", Some(&probe), None);
        assert_eq!(ctl_probe.wired_jack(), Some(false));
        live_jack.store(true, Ordering::Release);
        assert_eq!(ctl_probe.wired_jack(), Some(true), "probe must observe live jack insertion without sticky jack_out");
    }

    #[test]
    fn dock_hdmi_audio_routing_respects_headphones_bt_and_h700_quiet_tv() {
        use std::cell::{Cell, RefCell};

        struct MockHdmiCtl {
            default_sink: RefCell<String>,
            sinks_before: String,
            sinks_after: String,
            cards: String,
            jack: Option<bool>,
            switched_profile: Cell<bool>,
            calls: RefCell<Vec<String>>,
        }

        impl SpeakerRouteControl for MockHdmiCtl {
            fn default_sink(&self) -> Option<String> {
                Some(self.default_sink.borrow().clone())
            }
            fn list_sinks(&self) -> Option<String> {
                Some(if self.switched_profile.get() { self.sinks_after.clone() } else { self.sinks_before.clone() })
            }
            fn list_cards(&self) -> Option<String> {
                Some(self.cards.clone())
            }
            fn wired_jack(&self) -> Option<bool> {
                self.jack
            }
            fn set_card_profile(&self, card: &str, profile: &str) -> bool {
                self.calls.borrow_mut().push(format!("set-card-profile {card} {profile}"));
                self.switched_profile.set(true);
                true
            }
            fn set_default_sink(&self, sink: &str) -> bool {
                self.calls.borrow_mut().push(format!("set-default-sink {sink}"));
                *self.default_sink.borrow_mut() = sink.to_string();
                true
            }
            fn set_sink_port(&self, sink: &str, port: &str) -> bool {
                self.calls.borrow_mut().push(format!("set-sink-port {sink} {port}"));
                true
            }
        }

        let spk = "alsa_output._sys_devices_platform_sound.HiFi__Speaker__sink";
        let hdmi = "alsa_output._sys_devices_platform_sound.HDMI__HDMI__sink";
        let bt = "bluez_output.AC_80_0A_12_34_56.1";
        let hp = "alsa_output._sys_devices_platform_sound.HiFi__Headphones__sink";
        let sinks_spk = format!(r#"[{{"name":"{spk}","ports":[]}}]"#);
        let sinks_hdmi = format!(r#"[{{"name":"{hdmi}","ports":[]}}]"#);
        let cards_with_hdmi = r#"[{"name":"alsa_card.platform-sound","active_profile":"HiFi","profiles":{"HiFi":{"available":true,"priority":8000},"HDMI":{"available":true,"priority":6000}}}]"#;

        // 1. TV plugged in, no headphones, no BT -> switches card profile to HDMI and sets HDMI default sink!
        let ctl = MockHdmiCtl {
            default_sink: RefCell::new(spk.into()),
            sinks_before: sinks_spk.clone(),
            sinks_after: sinks_hdmi.clone(),
            cards: cards_with_hdmi.into(),
            jack: Some(false),
            switched_profile: Cell::new(false),
            calls: RefCell::new(Vec::new()),
        };
        assert_eq!(route_hdmi_with(&ctl, true, true, "test-dock", 2, Duration::ZERO, None), HdmiRouteResult::Switched);
        assert_eq!(
            *ctl.calls.borrow(),
            vec![
                "set-card-profile alsa_card.platform-sound HDMI".to_string(),
                format!("set-default-sink {hdmi}"),
            ]
        );

        // 2. Bluetooth headphones active -> MUST stay on Bluetooth (0 pactl mutations!).
        let ctl_bt = MockHdmiCtl {
            default_sink: RefCell::new(bt.into()),
            sinks_before: sinks_hdmi.clone(),
            sinks_after: sinks_hdmi.clone(),
            cards: cards_with_hdmi.into(),
            jack: Some(false),
            switched_profile: Cell::new(false),
            calls: RefCell::new(Vec::new()),
        };
        assert_eq!(route_hdmi_with(&ctl_bt, true, true, "test-bt", 2, Duration::ZERO, None), HdmiRouteResult::KeptOnDevice);
        assert!(ctl_bt.calls.borrow().is_empty(), "Bluetooth headphones MUST keep audio when docked");

        // 3. Wired headphones plugged in -> MUST stay on headphones (0 pactl mutations!).
        let ctl_hp = MockHdmiCtl {
            default_sink: RefCell::new(hp.into()),
            sinks_before: sinks_hdmi.clone(),
            sinks_after: sinks_hdmi.clone(),
            cards: cards_with_hdmi.into(),
            jack: Some(true),
            switched_profile: Cell::new(false),
            calls: RefCell::new(Vec::new()),
        };
        assert_eq!(route_hdmi_with(&ctl_hp, true, true, "test-hp", 2, Duration::ZERO, None), HdmiRouteResult::KeptOnDevice);
        assert!(ctl_hp.calls.borrow().is_empty(), "Wired headphones MUST keep audio when docked");

        // 4. H700 without HDMI audio (`tv_sound == false`) -> MUST NOT touch PipeWire, preserving QUIET_TV!
        let ctl_h700 = MockHdmiCtl {
            default_sink: RefCell::new(spk.into()),
            sinks_before: sinks_spk.clone(),
            sinks_after: sinks_hdmi.clone(),
            cards: cards_with_hdmi.into(),
            jack: Some(false),
            switched_profile: Cell::new(false),
            calls: RefCell::new(Vec::new()),
        };
        assert_eq!(route_hdmi_with(&ctl_h700, false, true, "test-h700", 2, Duration::ZERO, None), HdmiRouteResult::KeptOnDevice);
        assert!(ctl_h700.calls.borrow().is_empty(), "H700 without HDMI audio must leave PipeWire alone");

        // 5. DockAudio::DeviceOnly (`dock_audio_auto == false`) -> stays on handheld.
        assert_eq!(route_hdmi_with(&ctl_h700, true, false, "test-device-only", 2, Duration::ZERO, None), HdmiRouteResult::KeptOnDevice);
        assert!(ctl_h700.calls.borrow().is_empty());

        // 6. Already on HDMI -> idempotent (0 pactl mutations).
        let ctl_done = MockHdmiCtl {
            default_sink: RefCell::new(hdmi.into()),
            sinks_before: sinks_hdmi.clone(),
            sinks_after: sinks_hdmi,
            cards: cards_with_hdmi.into(),
            jack: Some(false),
            switched_profile: Cell::new(false),
            calls: RefCell::new(Vec::new()),
        };
        assert_eq!(route_hdmi_with(&ctl_done, true, true, "test-already", 2, Duration::ZERO, None), HdmiRouteResult::AlreadyOnHdmi);
        assert!(ctl_done.calls.borrow().is_empty());
    }

    #[cfg(feature = "brick")]
    #[test]
    fn digital_route_gain_guards_uninitialized_muted_zero_and_connection_bound_usb() {
        let dir = crate::testutil::TestDir::new("usb-softvol-gain");
        let (run, state) = (dir.join("run"), dir.join("state"));
        std::fs::create_dir_all(&run).unwrap();
        std::fs::create_dir_all(&state).unwrap();
        std::fs::write(run.join("audio-route"), "audiocodec\n").unwrap();
        std::fs::write(state.join("baseos-volume"), "50\n").unwrap();

        let dac_a = crate::baseos::UsbAudioCard {
            card: 3,
            device: 0,
            id: "DAC-A".into(),
            conn_key: "3|0|DAC-A|0bda:4b11|5".into(),
        };
        let dac_b = crate::baseos::UsbAudioCard {
            card: 3,
            device: 0,
            id: "DAC-A".into(),
            conn_key: "3|0|DAC-A|0bda:4b11|6".into(),
        };

        // 1. Newly plugged USB DAC before `volume` confirms mixer init -> MUST be silent (0.0), NEVER 1.0!
        assert_eq!(route_gain_in_with(&run, &state, Some(&dac_a)), 0.0, "uninitialized USB must stay muted");

        // 2. Confirmed hardware-mixer USB DAC for dac_a -> 1.0 at 50% (no double attenuation).
        std::fs::write(run.join("usb-mixer"), format!("hw {}\n", dac_a.conn_key)).unwrap();
        assert_eq!(route_gain_in_with(&run, &state, Some(&dac_a)), 1.0);

        // 3. Mute and 0% ALWAYS force digital 0.0 BEFORE any hardware-mixer exception!
        std::fs::write(state.join("baseos-muted"), "1\n").unwrap();
        assert_eq!(route_gain_in_with(&run, &state, Some(&dac_a)), 0.0, "muted HW-mixer USB must still emit digital zero");
        std::fs::remove_file(state.join("baseos-muted")).unwrap();
        std::fs::write(state.join("baseos-volume"), "0\n").unwrap();
        assert_eq!(route_gain_in_with(&run, &state, Some(&dac_a)), 0.0, "0% HW-mixer USB must still emit digital zero");
        std::fs::write(state.join("baseos-volume"), "50\n").unwrap();

        // 4. Replugged / different USB connection (devnum 5 -> 6) with stale dac_a hw state -> MUST be silent (0.0)!
        assert_eq!(route_gain_in_with(&run, &state, Some(&dac_b)), 0.0, "stale hw state from prior USB attachment must stay silent");

        // 5. Mixerless / HW-write-failed USB DAC (`softvol <conn_key>` + `usb-softvol`): exact log curve (~0.075 at 50%, ~0.0016 at 5%).
        std::fs::write(run.join("usb-mixer"), format!("softvol {}\n", dac_a.conn_key)).unwrap();
        std::fs::write(run.join("usb-softvol"), format!("{}\n", dac_a.conn_key)).unwrap();
        let half = route_gain_in_with(&run, &state, Some(&dac_a));
        assert!((half - 0.075).abs() < 0.01, "expected ~0.075 (-22.5 dB) at 50%, got {half}");
        std::fs::write(state.join("baseos-volume"), "5\n").unwrap();
        let low = route_gain_in_with(&run, &state, Some(&dac_a));
        assert!(low > 0.0 && low < 0.005, "expected ~0.0016 (-56 dB) at 5%, got {low}");
        std::fs::write(state.join("baseos-muted"), "1\n").unwrap();
        assert_eq!(route_gain_in_with(&run, &state, Some(&dac_a)), 0.0);
        std::fs::remove_file(state.join("baseos-muted")).unwrap();

        // 6. Stale usb-softvol/usb-mixer after USB unplug -> gain returns to 1.0 immediately.
        assert_eq!(route_gain_in_with(&run, &state, None), 1.0);

        // 7. Valid Bluetooth MAC takes priority over USB; corrupt bt-audio marker does NOT!
        std::fs::write(run.join("bt-audio"), "corrupt-not-mac\n").unwrap();
        assert!(route_gain_in_with(&run, &state, Some(&dac_a)) < 0.01, "corrupt bt-audio must not bypass USB gain");
        std::fs::write(run.join("bt-audio"), "AA:BB:CC:DD:EE:FF\n").unwrap();
        assert_eq!(route_gain_in_with(&run, &state, Some(&dac_a)), 1.0);
    }

    #[test]
    fn disconnect_tracker_pauses_on_usb_unplug_to_speaker() {
        let mut t = DisconnectTracker::new(RouteKind::UsbHeadphones);
        assert!(t.observe(RouteKind::Speaker), "USB DAC unplug falling back to speaker must trigger headphone pause");
        let mut t2 = DisconnectTracker::new(RouteKind::UsbHeadphones);
        assert!(!t2.observe(RouteKind::BluetoothHeadphones), "switching USB -> Bluetooth must not pause");
        let mut t3 = DisconnectTracker::new(RouteKind::UsbHeadphones);
        assert!(!t3.observe(RouteKind::ExternalDisplay), "switching USB -> HDMI must not pause");
    }

    /// The same for every emulator, not only our own core: the watcher beside each game has the mixer of a USB card
    /// connected before the game set up. A helper that fails is not started over and over.
    #[cfg(all(target_os = "linux", feature = "brick"))]
    #[test]
    fn the_watcher_beside_a_game_sets_up_a_usb_card_connected_before_it() {
        use crate::testutil::{on_sound_hosts, timeout, UsbCard};
        if std::env::var_os("POCKETUI_TEST_SOUND_HOST").is_none() {
            return on_sound_hosts("audio_route::tests::the_watcher_beside_a_game_sets_up_a_usb_card_connected_before_it", &["baseos"]);
        }
        let dir = std::path::PathBuf::from(std::env::var_os("POCKETUI_TEST_SOUND_DIR").unwrap());
        let runs = || std::fs::read_to_string(dir.join("volume.log")).unwrap().lines().count();
        let card = UsbCard::connect(&dir, "0bda:4b11");
        let target = crate::baseos::active_audio_target();
        assert_eq!(digital_route_gain_for(Some(&target)), 0.0, "a card nobody set up is silent");
        let watch = DisconnectWatch::spawn(|| {});
        let end = Instant::now() + timeout(Duration::from_secs(4));
        while digital_route_gain_for(Some(&target)) == 0.0 {
            assert!(Instant::now() < end, "still silent; the volume helper ran {} times", runs());
            std::thread::sleep(Duration::from_millis(20));
        }
        std::thread::sleep(DISCONNECT_POLL * 3);
        assert_eq!(runs(), 1, "once is enough");
        // Another card in its place, and a helper that fails.
        std::fs::write(dir.join("volume-broken"), "").unwrap();
        drop(card);
        let _card = UsbCard::connect(&dir, "1395:0025");
        std::thread::sleep(DISCONNECT_POLL * 10);
        assert!((2..=6).contains(&runs()), "a failing helper ran {} times", runs());
        let after = runs();
        std::thread::sleep(DISCONNECT_POLL * 4);
        assert_eq!(runs(), after, "and is left alone then");
        drop(watch);
    }

    #[cfg(feature = "brick")]
    #[test]
    fn warm_positive_gain_cache_silences_next_pcm_block_immediately_on_external_mute_and_zero() {
        const CHILD: &str = "POCKETUI_TEST_WARM_CACHE_MUTE";
        if let Some(dir) = std::env::var_os(CHILD) {
            let dir = std::path::PathBuf::from(dir);
            let (run, state, sys, proc) = (dir.join("run"), dir.join("state"), dir.join("sys"), dir.join("proc"));
            std::fs::create_dir_all(&run).unwrap();
            std::fs::create_dir_all(&state).unwrap();
            std::fs::create_dir_all(sys.join("card3")).unwrap();
            std::fs::create_dir_all(proc.join("card3")).unwrap();
            std::fs::write(sys.join("card3/id"), "DAC\n").unwrap();
            std::fs::write(sys.join("card3/pcmC3D0p"), "").unwrap();
            std::fs::write(proc.join("card3/usbid"), "0bda:4b11\n").unwrap();
            let conn_key = crate::baseos::usb_audio_card().unwrap().conn_key;
            let usb_target = crate::audio_target::AudioTarget::Usb { card: 3, device: 0 };

            // 1. Mixerless USB DAC: warm positive cache at 50%, then external mute WITHOUT invalidating cache.
            std::fs::write(state.join("baseos-volume"), "50\n").unwrap();
            std::fs::write(run.join("usb-mixer"), format!("softvol {conn_key}\n")).unwrap();
            std::fs::write(run.join("usb-softvol"), format!("{conn_key}\n")).unwrap();
            invalidate_digital_route_gain_cache();
            let mut current_gain = digital_route_gain_for(Some(&usb_target));
            assert!(current_gain > 0.05 && current_gain < 0.1, "warm positive softvol cache: {current_gain}");

            // External `volume mute` while cache is warm (<1 ms elapsed): next PCM block MUST be 100% zero!
            std::fs::write(state.join("baseos-muted"), "1\n").unwrap();
            let target_after_mute = digital_route_gain_for(Some(&usb_target));
            assert_eq!(target_after_mute, 0.0, "external mute must bypass warm positive gain cache immediately");
            let mut block = vec![10_000i16; 128];
            crate::audio::apply_block_gain(&mut block, &mut current_gain, target_after_mute);
            assert!(block.iter().all(|&s| s == 0), "first PCM block after mute must contain zero positive samples");

            // Re-warm positive cache at 50%, then external `volume 0` WITHOUT invalidating cache.
            std::fs::remove_file(state.join("baseos-muted")).unwrap();
            current_gain = digital_route_gain_for(Some(&usb_target));
            assert!(current_gain > 0.05, "unmuted warm positive cache: {current_gain}");
            std::fs::write(state.join("baseos-volume"), "0\n").unwrap();
            let target_after_zero = digital_route_gain_for(Some(&usb_target));
            assert_eq!(target_after_zero, 0.0, "external 0% must bypass warm positive gain cache immediately");
            let mut block_zero = vec![10_000i16; 128];
            crate::audio::apply_block_gain(&mut block_zero, &mut current_gain, target_after_zero);
            assert!(block_zero.iter().all(|&s| s == 0), "first PCM block after 0% must contain zero positive samples");

            // 2. HW-mixer USB DAC (gain = 1.0): external mute & 0% while cache is warm -> immediate 0.0!
            std::fs::remove_file(run.join("usb-softvol")).unwrap();
            std::fs::write(run.join("usb-mixer"), format!("hw {conn_key}\n")).unwrap();
            std::fs::write(state.join("baseos-volume"), "60\n").unwrap();
            current_gain = digital_route_gain_for(Some(&usb_target));
            assert_eq!(current_gain, 1.0);
            std::fs::write(state.join("baseos-muted"), "1\n").unwrap();
            assert_eq!(digital_route_gain_for(Some(&usb_target)), 0.0, "HW-mixer USB external mute");
            std::fs::remove_file(state.join("baseos-muted")).unwrap();
            assert_eq!(digital_route_gain_for(Some(&usb_target)), 1.0);
            std::fs::write(state.join("baseos-volume"), "0\n").unwrap();
            assert_eq!(digital_route_gain_for(Some(&usb_target)), 0.0, "HW-mixer USB external 0%");

            // 3. HDMI route: warm positive cache -> external mute & 0% -> immediate 0.0!
            std::fs::write(state.join("baseos-volume"), "80\n").unwrap();
            let hdmi_target = crate::audio_target::AudioTarget::Hdmi;
            let hdmi_warm = digital_route_gain_for(Some(&hdmi_target));
            assert!(hdmi_warm > 0.2, "warm HDMI cache: {hdmi_warm}");
            std::fs::write(state.join("baseos-muted"), "1\n").unwrap();
            assert_eq!(digital_route_gain_for(Some(&hdmi_target)), 0.0, "HDMI external mute");
            std::fs::remove_file(state.join("baseos-muted")).unwrap();
            assert!(digital_route_gain_for(Some(&hdmi_target)) > 0.2);
            std::fs::write(state.join("baseos-volume"), "0\n").unwrap();
            assert_eq!(digital_route_gain_for(Some(&hdmi_target)), 0.0, "HDMI external 0%");
            return;
        }
        let dir = crate::testutil::TestDir::new("warm-cache-mute");
        let out = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["audio_route::tests::warm_positive_gain_cache_silences_next_pcm_block_immediately_on_external_mute_and_zero", "--exact"])
            .env(CHILD, &*dir)
            .env("POCKETUI_HOST", "baseos")
            .env("BASEOS_RUN", dir.join("run"))
            .env("BASEOS_STATE", dir.join("state"))
            .env("BASEOS_SYS_SOUND", dir.join("sys"))
            .env("BASEOS_PROC_ASOUND", dir.join("proc"))
            .output()
            .unwrap();
        let stdout = String::from_utf8_lossy(&out.stdout);
        assert!(out.status.success() && stdout.contains("1 passed"), "{stdout}{}", String::from_utf8_lossy(&out.stderr));
    }

    #[cfg(all(target_os = "linux", feature = "brick"))]
    #[test]
    fn paperplane_scales_only_the_tv_and_sends_zeros_when_muted_or_at_zero() {
        use crate::audio_target::{AudioTarget, BtSink};
        crate::audio_target::testing::on_paperplane(|pp| {
            let _gain = crate::audio::GainTestGuard::lock();
            let tv = |saved: Option<&str>, muted: bool| {
                pp.put("state/volume", saved);
                pp.put("run/muted", muted.then_some(""));
                // Codec and headphones have their own control: never scaled here, whatever the level.
                for other in [AudioTarget::Codec, AudioTarget::Bluetooth(BtSink::Loopback)] {
                    assert_eq!(digital_route_gain_for(Some(&other)), 1.0, "{other:?}");
                }
                let gain = crate::audio::effective_gain_for(Some(&AudioTarget::Hdmi));
                let mut pcm = [20_000i16, -20_000].repeat(64);
                crate::audio::apply_block_gain(&mut pcm, &mut { gain }, gain);
                (gain, pcm.iter().map(|s| s.unsigned_abs()).max().unwrap())
            };
            assert_eq!(tv(Some("100\n"), false), (1.0, 20_000));
            let (half, peak) = tv(Some("50\n"), false);
            assert!((half - 0.075).abs() < 0.01 && peak > 1_000, "{half} {peak}");
            assert!(tv(Some("1\n"), false).1 > 0, "1 % is not silence");
            assert_eq!(tv(Some("0\n"), false), (0.0, 0));
            assert_eq!(tv(Some("100\n"), true), (0.0, 0));
            let quiet = tv(Some("5\n"), false);
            for broken in [None, Some(""), Some("101\n"), Some("loud\n")] {
                assert_eq!(tv(broken, false), quiet, "{broken:?}: the volume script's own 5 %");
            }
            // Headphones just went and `volume` still holds their level: the TV takes the speaker's.
            pp.put("state/volume-speaker", Some("5\n"));
            assert_eq!(tv(Some("100\n"), false), quiet);
            pp.put("state/volume-speaker", None);

            tv(Some("0\n"), false);
            assert_eq!(digital_route_gain(), 1.0, "no stream known: the speaker is wanted");
            pp.tv(true);
            assert_eq!(digital_route_gain(), 0.0);
            pp.headphones(true);
            assert_eq!(digital_route_gain(), 1.0);
        });
    }

    #[cfg(all(target_os = "linux", feature = "brick"))]
    #[test]
    fn paperplane_shows_where_the_sound_goes_and_pauses_when_headphones_go() {
        crate::audio_target::testing::on_paperplane(|pp| {
            let address = format!("02:50:50:00:00:{:02X}", 1);
            let now = || (Real.connections().unwrap().len(), sound_now(), current_route_kind().is_headphones());
            assert_eq!(now(), (0, Sound::Speaker, false));
            pp.headphones(true);
            assert_eq!(now(), (1, Sound::Bluetooth(None), true));
            assert!(settle_real(&address, true));
            let (tx, rx) = mpsc::channel();
            let watch = DisconnectWatch::spawn(move || tx.send(()).unwrap());
            std::thread::sleep(DISCONNECT_POLL * 2);
            assert!(rx.try_recv().is_err());
            pp.headphones(false);
            assert!(rx.recv_timeout(Duration::from_secs(3)).is_ok(), "the game was not told");
            drop(watch);
            assert!(settle_real(&address, false));
            pp.tv(true);
            assert_eq!(now(), (0, Sound::Hdmi, false));
        });
    }

    #[cfg(feature = "brick")]
    #[test]
    fn baseos_sink_names_stay_as_they_were() {
        use crate::audio_target::{AudioTarget, BtSink};
        for (target, sink) in [(AudioTarget::Bluetooth(BtSink::BlueAlsa("AA:BB:CC:DD:EE:FF".into())), "bluez_output.AA_BB_CC_DD_EE_FF.1"),
                               (AudioTarget::Hdmi, "alsa_output.ahubhdmi"), (AudioTarget::Usb { card: 3, device: 0 }, "alsa_output.usb-baseos.card3"),
                               (AudioTarget::Codec, "alsa_output.audiocodec")] {
            assert_eq!(target_sink(&target, false), sink);
        }
    }
}
