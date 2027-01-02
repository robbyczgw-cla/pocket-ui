//! Minimal libretro frontend side: loads a core (.so), feeds it a game and collects what it produces.
//! Software-rendered cores (Game Boy, NES, SNES, …); OpenGL ES rendering for 3D cores is in `hw_render.rs`.
//!
//! libretro callbacks carry no user pointer, so their state lives in a global (`SHARED`). The core
//! runs on the thread that calls `run()`; threaded cores call back from their own threads too.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, OnceLock};
use std::ffi::{c_char, c_uint, c_void, CStr, CString};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use libloading::{Library, Symbol};

use crate::controls::Described;
use crate::core_options::{self, OptionSet};
use crate::fsutil::Basis;
use crate::resume_gate::{FirstContext, Gate, Turn, LIFE};
use crate::rewind::Captured;

// Environment commands we answer (libretro.h).
const ENV_GET_CAN_DUPE: c_uint = 3;
const ENV_SET_ROTATION: c_uint = 1;
const ENV_SET_PERFORMANCE_LEVEL: c_uint = 8;
const ENV_GET_SYSTEM_DIRECTORY: c_uint = 9;
const ENV_SET_PIXEL_FORMAT: c_uint = 10;
const ENV_SET_INPUT_DESCRIPTORS: c_uint = 11;
const ENV_SET_MESSAGE: c_uint = 6;
const ENV_SHUTDOWN: c_uint = 7;
const ENV_GET_VARIABLE: c_uint = 15;
const ENV_SET_VARIABLES: c_uint = 16;
const ENV_GET_VARIABLE_UPDATE: c_uint = 17;
const ENV_SET_SUPPORT_NO_GAME: c_uint = 18;
const ENV_SET_FRAME_TIME_CALLBACK: c_uint = 21;
const ENV_GET_LOG_INTERFACE: c_uint = 27;
const ENV_GET_SAVE_DIRECTORY: c_uint = 31;
const ENV_SET_SYSTEM_AV_INFO: c_uint = 32;
const ENV_SET_CONTROLLER_INFO: c_uint = 35;
const ENV_SET_GEOMETRY: c_uint = 37;
const ENV_GET_LANGUAGE: c_uint = 39;
const ENV_GET_INPUT_BITMASKS: c_uint = 51 | 0x10000;
const ENV_GET_CORE_OPTIONS_VERSION: c_uint = 52;
const ENV_SET_CORE_OPTIONS: c_uint = 53;
const ENV_SET_CORE_OPTIONS_INTL: c_uint = 54;
const ENV_SET_CORE_OPTIONS_DISPLAY: c_uint = 55;
const ENV_SET_CORE_OPTIONS_V2: c_uint = 67;
const ENV_SET_CORE_OPTIONS_V2_INTL: c_uint = 68;
const ENV_SET_CORE_OPTIONS_UPDATE_DISPLAY_CALLBACK: c_uint = 69;
const ENV_SET_VARIABLE: c_uint = 70;
const ENV_SET_AUDIO_BUFFER_STATUS_CALLBACK: c_uint = 62;
// RetroAchievements (`achievement_environment` below): where the core's memory is, and whether it supports them.
const ENV_SET_MEMORY_MAPS: c_uint = 36 | 0x10000;
const ENV_SET_SUPPORT_ACHIEVEMENTS: c_uint = 42 | 0x10000;

pub const PIXEL_0RGB1555: c_uint = 0;
pub const PIXEL_XRGB8888: c_uint = 1;
pub const PIXEL_RGB565: c_uint = 2;

const ENV_SET_DISK_CONTROL_INTERFACE: c_uint = 13;
const ENV_GET_INPUT_DEVICE_CAPABILITIES: c_uint = 24;
const ENV_GET_CONTENT_DIRECTORY: c_uint = 30;
const ENV_GET_VFS_INTERFACE: c_uint = 45 | 0x10000;
const ENV_SET_DISK_CONTROL_EXT_INTERFACE: c_uint = 58;
const ENV_SET_SERIALIZATION_QUIRKS: c_uint = 44;
/// RETRO_SERIALIZATION_QUIRK_* (libretro.h). The state is incomplete: fine for saving, not for run-ahead.
pub const QUIRK_INCOMPLETE: u64 = 1 << 0;
/// The core can save states only after it ran for a while; until then `retro_serialize` fails.
pub const QUIRK_MUST_INITIALIZE: u64 = 1 << 1;
/// The core's states vary in size. (Was `1 << 5` until 2026-10-23, which is ENDIAN_DEPENDENT.)
const QUIRK_CORE_VARIABLE_SIZE: u64 = 1 << 2;
/// RETRO_ENVIRONMENT_GET_AUDIO_VIDEO_ENABLE: which of picture and sound the core has to make this frame
/// (`Core::run_with`). Run-ahead and fast-forward throw most frames away; a core that asks can skip them.
const ENV_GET_AUDIO_VIDEO_ENABLE: c_uint = 47 | 0x10000;
/// retro_av_enable_flags: make the picture, make the sound, and (while run-ahead saves and loads) "this state
/// stays in memory and is loaded by the same core", which lets a core take shortcuts.
pub const AV_VIDEO: u32 = 1 << 0;
pub const AV_AUDIO: u32 = 1 << 1;
pub const AV_ALL: u32 = AV_VIDEO | AV_AUDIO;
const AV_FAST_SAVESTATES: c_uint = 1 << 2;

const DEVICE_JOYPAD: c_uint = 1;
const DEVICE_MOUSE: c_uint = 2;
const DEVICE_LIGHTGUN: c_uint = 4;
const DEVICE_ANALOG: c_uint = 5;
const DEVICE_POINTER: c_uint = 6;
const JOYPAD_MASK: c_uint = 256;
/// Ports after player 1's that get a pad (`players::MAX` players in all).
const OTHER_PORTS: usize = 3;
const MEMORY_SAVE_RAM: c_uint = 0;
/// The cartridge clock, for cores that keep it apart from the battery save (Gambatte: MBC3 and HuC3 cartridges such as
/// Pokémon Gold, Silver and Crystal; Snes9x: S-RTC and SPC7110; mGBA for Game Boy MBC3 only, a GBA game's clock is
/// the system time there). Kept as RetroArch does, `<game>.rtc` beside the battery save (`Core::rtc_path`).
const MEMORY_RTC: c_uint = 1;

#[repr(C)]
struct SystemInfo {
    library_name: *const c_char,
    library_version: *const c_char,
    valid_extensions: *const c_char,
    need_fullpath: bool,
    block_extract: bool,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct Geometry {
    pub base_width: c_uint,
    pub base_height: c_uint,
    pub max_width: c_uint,
    pub max_height: c_uint,
    pub aspect_ratio: f32,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct Timing {
    pub fps: f64,
    pub sample_rate: f64,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct AvInfo {
    pub geometry: Geometry,
    pub timing: Timing,
}

/// `retro_variable`: a key and a value; for `SET_VARIABLES` the value is "Label; first|second|third".
#[repr(C)]
struct Variable {
    key: *const c_char,
    value: *const c_char,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct AudioBufferCallback { callback: Option<unsafe extern "C" fn(bool, c_uint, bool)> }

/// `retro_input_descriptor`: what a core calls one of its inputs.
#[repr(C)]
struct InputDescriptor {
    port: c_uint,
    device: c_uint,
    index: c_uint,
    id: c_uint,
    description: *const c_char,
}

/// `retro_frame_time_callback`: called before each frame with the time it stands for (TIC-80 won't load without it).
#[repr(C)]
#[derive(Clone, Copy)]
struct FrameTime {
    callback: Option<unsafe extern "C" fn(i64)>,
    /// The core's own frame time in microseconds.
    reference: i64,
}

#[repr(C)]
struct Message {
    msg: *const c_char,
    frames: c_uint,
}

#[repr(C)]
struct GameInfo {
    path: *const c_char,
    data: *const c_void,
    size: usize,
    meta: *const c_char,
}

/// `retro_log_callback`: the core calls `log` printf-style with any arguments.
#[repr(C)]
struct LogCallback {
    log: unsafe extern "C" fn(level: c_uint, fmt: *const c_char, ...),
}

extern "C" {
    /// The log callback for cores, in C (src/log_shim.c, built by build.rs): Rust can't define C-variadic
    /// functions on stable. It formats with the core's real arguments and passes the text to the sink.
    fn pocket_log_printf(level: c_uint, fmt: *const c_char, ...);
    /// Where its lines go, and the lowest level it formats.
    fn pocket_log_setup(sink: unsafe extern "C" fn(level: c_uint, text: *const c_char), min_level: c_uint);
}

/// One video frame as the core delivered it, copied out of the core's buffer.
#[derive(Clone)]
pub struct Frame {
    pub width: u32,
    pub height: u32,
    pub pitch: usize,
    pub format: c_uint,
    pub data: Vec<u8>,
}

/// A finger on the touch screen. `x` and `y` run -32767..32767 across the picture; `dx` and `dy` are the
/// movement since the last frame in the picture's own pixels (what a mouse reports).
#[derive(Default, Clone, Copy)]
struct Pointer {
    pressed: bool,
    x: i16,
    y: i16,
    dx: i16,
    dy: i16,
}

mod avio_eof;
mod ds_mic;

#[derive(Default)]
struct Shared {
    mic: Option<ds_mic::Mic>,
    pixel_format: c_uint,
    frame: Option<Frame>,
    /// Interleaved stereo samples produced during the current `run()`.
    audio: Vec<i16>,
    /// A frame the caller is done with (`Core::recycle`): the next `video_refresh` copies into its buffer instead of a
    /// fresh one. Frames past 128 KiB (NDS, SNES hi-res, PS1) are their own `mmap` in the allocator, so a new one every
    /// frame meant thousands of zero-filled page faults a second.
    spare_frame: Option<Frame>,
    /// The same for the sound (`Core::recycle`): emptied, it keeps its room for the next frame's samples.
    spare_audio: Vec<i16>,
    /// RETRO_DEVICE_ID_JOYPAD_* bits of player 1.
    buttons: u16,
    input_probe: bool,
    input_probe_reads: u64,
    input_probe_bits: u16,
    /// Players 2 to 4 (ports 1..3): their joypad bits and sticks (`Core::set_player`; couch co-op, `players`).
    others: [(u16, [i16; 4]); OTHER_PORTS],
    system_dir: CString,
    save_dir: CString,
    av_changed: Option<AvInfo>,
    geometry_changed: Option<Geometry>,
    /// The core's options and their values; answers GET_VARIABLE (see `core_options`).
    opts: OptionSet,
    /// Called after a value changed, so the core can show or hide dependent options.
    update_display: Option<unsafe extern "C" fn()>,
    /// What the core calls the buttons of player 1, and whether that changed since it was last read.
    described: Vec<Described>,
    inputs_dirty: bool,
    /// Analog sticks (left x/y, right x/y) as libretro reads them.
    analog: [i16; 4],
    /// The touch screen, as the pointer (and mouse, and light gun) cores read it.
    pointer: Pointer,
    /// The core has our file interface (GET_VFS_INTERFACE).
    took_vfs: bool,
    /// Log every environment command we don't answer (POCKET_CORE_TRACE=1), to see what a new core wants.
    trace: bool,
    traced: Vec<c_uint>,
    /// SET_ROTATION: 0..3, quarter turns counter-clockwise (vertical arcade games).
    rotation: c_uint,
    content_dir: CString,
    /// The last warning or error line the core logged, to explain a failed load.
    last_error: String,
    disk: Option<DiskControl>,
    /// (description, device id) of the controller types player 1 can have, as the core listed them.
    pad_types: Vec<(String, c_uint)>,
    /// The same for every port the core listed (SET_CONTROLLER_INFO), player 1's first.
    port_types: Vec<Vec<(String, c_uint)>>,
    /// What the core said about its states (SET_SERIALIZATION_QUIRKS); `Core::load_state` checks sizes by it.
    serialization_quirks: u64,
    /// SET_FRAME_TIME_CALLBACK; `Core::run` calls it before every frame.
    frame_time: Option<FrameTime>,
    audio_buffer: Option<AudioBufferCallback>,
    /// AV_* bits the current frame does without (`Core::run_with`): 0, the default, means picture and sound.
    av_skip: u32,
    /// A run-ahead state is being saved or loaded (`Core::save_quick`): GET_AUDIO_VIDEO_ENABLE says "fast savestates".
    quick_state: bool,
    /// SET_MEMORY_MAPS, copied (the core's array is only lent for the call): RetroAchievements reads memory through it.
    memory_map: Vec<MemoryDescriptor>,
}

#[repr(C)]
struct ControllerDescription {
    desc: *const c_char,
    id: c_uint,
}

#[repr(C)]
struct ControllerInfo {
    types: *const ControllerDescription,
    num_types: c_uint,
}

/// Why a disc change didn't happen (`Core::change_disc`): the step the core refused, or a result it didn't confirm.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DiscChange {
    /// The core has no disc control.
    NoControl,
    /// The game has one disc, or there is no such disc.
    NoSuchDisc,
    /// The core refused to open the tray.
    Open,
    /// The core refused the disc; the tray was closed again on the disc that was in.
    Insert,
    /// The core refused to close the tray.
    Close,
    /// Every step said yes, but the core reads back an open tray or another disc.
    Unconfirmed,
}

/// The core's disc-swap callbacks (retro_disk_control_callback; the first five entries of the
/// extended version are the same).
#[derive(Clone, Copy)]
struct DiskControl {
    set_eject_state: unsafe extern "C" fn(bool) -> bool,
    get_eject_state: unsafe extern "C" fn() -> bool,
    get_image_index: unsafe extern "C" fn() -> c_uint,
    set_image_index: unsafe extern "C" fn(c_uint) -> bool,
    get_num_images: unsafe extern "C" fn() -> c_uint,
}

/// The callbacks' state. A global behind a mutex, not a thread-local: threaded cores call input,
/// audio and environment callbacks from their own emulation thread (Mupen64Plus-Next with the
/// threaded renderer, Flycast), and those must reach the same state as `run()`.
struct Global(OnceLock<Mutex<Shared>>);

impl Global {
    fn with_borrow_mut<R>(&self, f: impl FnOnce(&mut Shared) -> R) -> R {
        f(&mut self.0.get_or_init(Default::default).lock().unwrap_or_else(|e| e.into_inner()))
    }

    fn with_borrow<R>(&self, f: impl FnOnce(&Shared) -> R) -> R {
        self.with_borrow_mut(|s| f(s))
    }
}

static SHARED: Global = Global(OnceLock::new());

/// The most a core writes to the log in one game's run: a game stuck in an error loop wrote 2.3 GB in ten minutes (mGBA's
/// "Illegal opcode", 2026-10-31). The first lines say what went wrong; POCKET_CORE_TRACE=1 has no limit.
const CORE_LOG_MOST: usize = 2 * 1024 * 1024;

/// What a core has written so far.
static CORE_LOG_WRITTEN: AtomicUsize = AtomicUsize::new(0);

/// What becomes of the next line of a core's log.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum CoreLog {
    Write,
    /// It would pass the limit: it goes, and one line says the rest does.
    LimitReached,
    Drop,
}

/// Counts `len` bytes against `written`.
fn core_log_turn(written: &AtomicUsize, len: usize, most: usize) -> CoreLog {
    let before = written.fetch_add(len, Ordering::Relaxed);
    match (before >= most, before.saturating_add(len) >= most) {
        (true, _) => CoreLog::Drop,
        (false, true) => CoreLog::LimitReached,
        (false, false) => CoreLog::Write,
    }
}

/// What gets through the limit all the same: a few kilobytes of warnings, more of errors, never a line like one of the last
/// few. So a crash after the limit still has the core's last words in the report (2026-10-31 review).
const CORE_LOG_EXTRA_WARN: usize = 256 * 1024;
const CORE_LOG_EXTRA_ERROR: usize = 1024 * 1024;
/// How many of the latest lines a repeat is compared with.
const CORE_LOG_RECENT: usize = 16;

#[derive(Default)]
struct CoreLogTail {
    recent: std::collections::VecDeque<String>,
    extra: usize,
}

impl CoreLogTail {
    /// Whether a line past the limit is written: it is new (not one of the latest) and within the budget of its kind.
    fn lets_through(&mut self, text: &str, error: bool) -> bool {
        let seen = self.recent.iter().any(|r| r == text);
        if !seen {
            if self.recent.len() >= CORE_LOG_RECENT {
                self.recent.pop_front();
            }
            self.recent.push_back(text.to_string());
        }
        let most = if error { CORE_LOG_EXTRA_ERROR } else { CORE_LOG_EXTRA_WARN };
        let pass = !seen && self.extra + text.len() <= most;
        if pass {
            self.extra += text.len();
        }
        pass
    }
}

static CORE_LOG_TAIL: Mutex<Option<CoreLogTail>> = Mutex::new(None);

/// A line of a core for the log, within the limit; `error`: an error or fatal message, which has more room past it.
fn core_log(text: &str, error: bool) {
    let trace = crate::vfs::TRACE.load(Ordering::Relaxed);
    match core_log_turn(&CORE_LOG_WRITTEN, text.len(), if trace { usize::MAX } else { CORE_LOG_MOST }) {
        CoreLog::Write => eprint!("[core] {text}"),
        CoreLog::LimitReached => eprintln!("[core] {}\n[core] the core's log is full: more of its messages are left out, but new ones and errors still come", text.trim_end()),
        CoreLog::Drop => {
            let pass = CORE_LOG_TAIL.lock().map(|mut t| t.get_or_insert_with(Default::default).lets_through(text, error)).unwrap_or(false);
            if pass {
                eprint!("[core] {text}");
            }
        }
    }
}

/// A core's log line, formatted by `pocket_log_printf`: only warnings and errors come here (everything with
/// POCKET_CORE_TRACE). The last warning or error is kept to explain a failed load.
unsafe extern "C" fn log_line(level: c_uint, text: *const c_char) {
    let text = CStr::from_ptr(text).to_string_lossy().into_owned();
    core_log(&text, level >= 3);
    if level >= 2 {
        SHARED.with_borrow_mut(|s| s.last_error = text.trim().to_string());
    }
}

/// The commands below that read or write `data`: a NULL pointer for them is refused (a broken core must not
/// crash pocket-core). Where NULL means something (SET_VARIABLE, the disc control interfaces, GET_INPUT_BITMASKS,
/// …), the command handles it itself; `hw_render` and `rumble` check their own.
const NEEDS_DATA: &[c_uint] = &[
    ENV_SET_ROTATION,
    ENV_GET_CAN_DUPE,
    ENV_SET_MESSAGE,
    ENV_GET_SYSTEM_DIRECTORY,
    ENV_SET_PIXEL_FORMAT,
    ENV_GET_VARIABLE,
    ENV_SET_VARIABLES,
    ENV_GET_INPUT_DEVICE_CAPABILITIES,
    ENV_GET_LOG_INTERFACE,
    ENV_GET_CONTENT_DIRECTORY,
    ENV_GET_SAVE_DIRECTORY,
    ENV_SET_SYSTEM_AV_INFO,
    ENV_SET_GEOMETRY,
    ENV_SET_CORE_OPTIONS,
    ENV_SET_CORE_OPTIONS_INTL,
    ENV_SET_CORE_OPTIONS_DISPLAY,
    ENV_SET_CORE_OPTIONS_V2,
    ENV_SET_CORE_OPTIONS_V2_INTL,
    ENV_SET_CORE_OPTIONS_UPDATE_DISPLAY_CALLBACK,
    ENV_GET_VFS_INTERFACE,
    ENV_SET_FRAME_TIME_CALLBACK,
    ENV_SET_AUDIO_BUFFER_STATUS_CALLBACK,
    ENV_SET_MEMORY_MAPS,
];

unsafe extern "C" fn environment(cmd: c_uint, data: *mut c_void) -> bool {
    // Before anybody may answer it (Android's side does), and without the lock below: any thread of the core may send it.
    if cmd == ENV_SHUTDOWN {
        LIFE.end();
    }
    if let Some(handled) = crate::hw_render::environment(cmd, data) {
        #[cfg(feature = "brick")] crate::brick_gles::after_environment(cmd, data, handled); return handled;
    }
    if let Some(handled) = crate::rumble::environment(cmd, data) {
        return handled;
    }
    if data.is_null() && NEEDS_DATA.contains(&cmd) {
        return false;
    }
    if let Some(handled) = achievement_environment(cmd, data) {
        return handled;
    }
    SHARED.with_borrow_mut(|s| match cmd {
        ds_mic::GET_INTERFACE => s.mic.is_some() && ds_mic::provide(data),
        ENV_GET_CAN_DUPE => {
            *(data as *mut bool) = true;
            true
        }
        ENV_SET_PIXEL_FORMAT => {
            let fmt = *(data as *const c_uint);
            s.pixel_format = fmt;
            fmt <= PIXEL_RGB565
        }
        ENV_GET_SYSTEM_DIRECTORY => {
            *(data as *mut *const c_char) = s.system_dir.as_ptr();
            true
        }
        ENV_GET_SAVE_DIRECTORY => {
            *(data as *mut *const c_char) = s.save_dir.as_ptr();
            true
        }
        ENV_GET_LOG_INTERFACE => {
            pocket_log_setup(log_line, if s.trace { 0 } else { 2 });
            (*(data as *mut LogCallback)).log = pocket_log_printf;
            true
        }
        ENV_GET_INPUT_BITMASKS => true,
        ENV_SET_SYSTEM_AV_INFO => {
            s.av_changed = Some(*(data as *const AvInfo));
            true
        }
        // Resolution or aspect changed on the fly (SNES switching to hi-res, for example).
        ENV_SET_GEOMETRY => {
            s.geometry_changed = Some(*(data as *const Geometry));
            true
        }
        // Core options: every dialect lands in `OptionSet`, which also answers the core's reads.
        ENV_SET_VARIABLES => {
            let defs = core_options::parse_variables(data as *const core_options::RawVariable);
            s.opts.declare(Vec::new(), defs);
            true
        }
        ENV_SET_CORE_OPTIONS => {
            let defs = core_options::parse_v1(data as *const core_options::RawDefinition);
            s.opts.declare(Vec::new(), defs);
            true
        }
        ENV_SET_CORE_OPTIONS_INTL => {
            let defs = core_options::parse_v1((*(data as *const core_options::RawIntl)).us);
            s.opts.declare(Vec::new(), defs);
            true
        }
        ENV_SET_CORE_OPTIONS_V2 => {
            let (cats, defs) = core_options::parse_v2(data as *const core_options::RawV2);
            s.opts.declare(cats, defs);
            true
        }
        ENV_SET_CORE_OPTIONS_V2_INTL => {
            let (cats, defs) = core_options::parse_v2((*(data as *const core_options::RawV2Intl)).us);
            s.opts.declare(cats, defs);
            true
        }
        ENV_SET_CORE_OPTIONS_DISPLAY => {
            let d = &*(data as *const core_options::RawDisplay);
            if !d.key.is_null() {
                s.opts.set_visible(&CStr::from_ptr(d.key).to_string_lossy(), d.visible);
            }
            true
        }
        ENV_SET_CORE_OPTIONS_UPDATE_DISPLAY_CALLBACK => {
            // struct { void (*callback)(void); }
            s.update_display = *(data as *const Option<unsafe extern "C" fn()>);
            true
        }
        ENV_GET_VARIABLE => {
            let var = &mut *(data as *mut Variable);
            if var.key.is_null() {
                return false;
            }
            let key = CStr::from_ptr(var.key).to_string_lossy();
            // The string stays valid for the whole session (`OptionSet::get_c`): cores keep it.
            match s.opts.get_c(key.as_ref()) {
                Some(value) => {
                    var.value = value;
                    true
                }
                None => false,
            }
        }
        ENV_SET_AUDIO_BUFFER_STATUS_CALLBACK => {
            s.audio_buffer = Some(*(data as *const AudioBufferCallback));
            true
        }
        // A core setting one of its own options (a few do, after detecting the game).
        ENV_SET_VARIABLE => {
            // A NULL argument only asks whether we support it.
            if data.is_null() {
                return true;
            }
            let var = &*(data as *const Variable);
            if var.key.is_null() || var.value.is_null() {
                return false;
            }
            s.opts.set(&CStr::from_ptr(var.key).to_string_lossy(), &CStr::from_ptr(var.value).to_string_lossy())
        }
        ENV_GET_VARIABLE_UPDATE => {
            LIFE.asked_for_options();
            if !data.is_null() {
                *(data as *mut bool) = s.opts.take_changed();
                // The Brick: the core has asked for the change (its log says so with the "core option:" line of pocket-core).
                #[cfg(feature = "brick")]
                if *(data as *mut bool) {
                    println!("core option: the core asked for the change and reads it now");
                }
            }
            true
        }
        ENV_GET_CORE_OPTIONS_VERSION => {
            if !data.is_null() {
                *(data as *mut c_uint) = 2;
            }
            true
        }
        ENV_SET_INPUT_DESCRIPTORS => {
            let mut d = data as *const InputDescriptor;
            let mut described = Vec::new();
            while !d.is_null() && !(*d).description.is_null() {
                let desc = &*d;
                if desc.port == 0 && desc.device == DEVICE_JOYPAD && desc.id < 16 && !described.iter().any(|x: &Described| x.id == desc.id as u8) {
                    described.push(Described { id: desc.id as u8, label: CStr::from_ptr(desc.description).to_string_lossy().into_owned() });
                }
                d = d.add(1);
            }
            if described != s.described {
                s.described = described;
                s.inputs_dirty = true;
            }
            true
        }
        ENV_SET_MESSAGE => {
            let m = &*(data as *const Message);
            if !m.msg.is_null() {
                core_log(&format!("{}\n", CStr::from_ptr(m.msg).to_string_lossy()), false);
            }
            true
        }
        ENV_GET_LANGUAGE => false,
        ENV_SET_ROTATION => {
            s.rotation = *(data as *const c_uint) & 3;
            true
        }
        // Cores that read files through libretro's VFS (Stella) get ours, version 3.
        ENV_GET_VFS_INTERFACE => {
            let info = &mut *(data as *mut crate::vfs::InterfaceInfo);
            let ok = info.required_interface_version <= crate::vfs::VERSION;
            if ok {
                info.required_interface_version = crate::vfs::VERSION;
                info.iface = &crate::vfs::INTERFACE;
                s.took_vfs = true;
            }
            ok
        }
        ENV_GET_CONTENT_DIRECTORY => {
            *(data as *mut *const c_char) = s.content_dir.as_ptr();
            true
        }
        // JOYPAD and ANALOG, so DualShock-style cores offer their analog pad.
        ENV_GET_INPUT_DEVICE_CAPABILITIES => {
            *(data as *mut u64) = (1 << DEVICE_JOYPAD) | (1 << DEVICE_ANALOG) | (1 << DEVICE_POINTER);
            true
        }
        // Disc swapping for multi-disc games: the callbacks are kept for `Core::next_disc`.
        ENV_SET_DISK_CONTROL_INTERFACE | ENV_SET_DISK_CONTROL_EXT_INTERFACE => {
            // A NULL pointer means "no disc control".
            s.disk = (!data.is_null()).then(|| *(data as *const DiskControl));
            true
        }
        // Each port's controller types (retro_controller_info array, ended by an entry without types), to find the
        // analog pad by name; player 1's are the first.
        ENV_SET_CONTROLLER_INFO => {
            let mut info = data as *const ControllerInfo;
            let mut ports = Vec::new();
            // At most 16 ports (RetroArch's MAX_USERS), in case a core forgets the end.
            while !info.is_null() && !(*info).types.is_null() && ports.len() < 16 {
                ports.push(
                    (0..(*info).num_types as usize)
                        .map(|i| {
                            let d = &*(*info).types.add(i);
                            (if d.desc.is_null() { String::new() } else { CStr::from_ptr(d.desc).to_string_lossy().into_owned() }, d.id)
                        })
                        .collect::<Vec<_>>(),
                );
                info = info.add(1);
            }
            if let Some(first) = ports.first() {
                s.pad_types = first.clone();
            }
            s.port_types = ports;
            true
        }
        // Read for `Core::load_state`, but not acknowledged: the answer stays "not supported", as before.
        ENV_SET_SERIALIZATION_QUIRKS => {
            if !data.is_null() {
                s.serialization_quirks = *(data as *const u64);
            }
            false
        }
        // The frame time: the core's reference every frame, as RetroArch passes it while it keeps pace (pocket-core
        // runs the core at its own rate, see `frames_due`). Fast-forward runs more frames, each still one frame long.
        ENV_SET_FRAME_TIME_CALLBACK => {
            let ft = *(data as *const FrameTime);
            s.frame_time = ft.callback.is_some().then_some(ft);
            true
        }
        // What this frame needs (`Core::run_with`). NULL only asks whether we answer it.
        ENV_GET_AUDIO_VIDEO_ENABLE => {
            // POCKET_CORE_TRACE=1: which cores ask (docs/HOST.md, Run-ahead).
            if s.trace && !s.traced.contains(&cmd) {
                s.traced.push(cmd);
                eprintln!("[env] the core asks GET_AUDIO_VIDEO_ENABLE");
            }
            if !data.is_null() {
                let mut flags = AV_ALL & !s.av_skip;
                if s.quick_state {
                    flags |= AV_FAST_SAVESTATES;
                }
                *(data as *mut c_uint) = flags;
            }
            true
        }
        ENV_SET_PERFORMANCE_LEVEL | ENV_SET_SUPPORT_NO_GAME => true,
        _ => {
            if s.trace && !s.traced.contains(&cmd) {
                s.traced.push(cmd);
                eprintln!("[env] unhandled command {} ({cmd:#x})", cmd & 0xffff);
            }
            false
        }
    })
}

// ---- RetroAchievements: the core's memory (src/achievements) ---------------------------------------------------

/// `retro_memory_descriptor`, with its pointers kept as addresses so the copy can live in `Shared` (which must be
/// `Send`). Same layout as the C struct: rcheevos reads an array of these (`achievements::session`).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct MemoryDescriptor {
    pub flags: u64,
    pub ptr: usize,
    pub offset: usize,
    pub start: usize,
    pub select: usize,
    pub disconnect: usize,
    pub len: usize,
    /// `const char *addrspace`: the core's static string (or NULL).
    pub addrspace: usize,
}

/// `retro_memory_map`
#[repr(C)]
struct MemoryMap {
    descriptors: *const MemoryDescriptor,
    num_descriptors: c_uint,
}

/// What RetroAchievements needs to read the game's memory: the core's memory map (may be empty) and its
/// `retro_get_memory_data` / `retro_get_memory_size`. Valid while the `Core` it came from is loaded.
pub struct AchievementMemory {
    pub descriptors: Vec<MemoryDescriptor>,
    pub data: Option<unsafe extern "C" fn(c_uint) -> *mut c_void>,
    pub size: Option<unsafe extern "C" fn(c_uint) -> usize>,
}

/// The two environment calls that are about achievements; None for every other command.
unsafe fn achievement_environment(cmd: c_uint, data: *mut c_void) -> Option<bool> {
    match cmd {
        // Cores that say they support achievements: yes, we do too.
        ENV_SET_SUPPORT_ACHIEVEMENTS => Some(true),
        ENV_SET_MEMORY_MAPS => {
            let map = &*(data as *const MemoryMap);
            let list = if map.descriptors.is_null() { &[][..] } else { std::slice::from_raw_parts(map.descriptors, map.num_descriptors as usize) };
            SHARED.with_borrow_mut(|s| s.memory_map = list.to_vec());
            Some(true)
        }
        _ => None,
    }
}

unsafe extern "C" fn video_refresh(data: *const c_void, width: c_uint, height: c_uint, pitch: usize) {
    if crate::hw_render::video_refresh(data, width, height) {
        return;
    }
    // NULL means "dupe the previous frame".
    if data.is_null() {
        return;
    }
    SHARED.with_borrow_mut(|s| {
        let (w, h) = (width as usize, height as usize);
        // A frame nobody will see (run-ahead, fast-forward): not even copied.
        if w == 0 || h == 0 || s.av_skip & AV_VIDEO != 0 {
            return;
        }
        // The last line only reaches as far as the picture: a core's buffer may end there, short of `pitch`.
        let bpp = if s.pixel_format == PIXEL_XRGB8888 { 4 } else { 2 };
        let len = (h - 1) * pitch + w * bpp;
        let bytes = std::slice::from_raw_parts(data as *const u8, len);
        if s.frame.is_none() {
            s.frame = s.spare_frame.take();
        }
        let frame = s.frame.get_or_insert_with(|| Frame { width: 0, height: 0, pitch: 0, format: 0, data: Vec::new() });
        frame.width = width;
        frame.height = height;
        frame.pitch = pitch;
        frame.format = s.pixel_format;
        frame.data.clear();
        frame.data.extend_from_slice(bytes);
        // Whole lines for the readers (`to_rgb`, the texture upload): the rest of the last one is padding.
        frame.data.resize(len.max(h * pitch), 0);
    });
}

// Sound of a frame nobody will hear (run-ahead, fast-forward) is dropped here.
unsafe extern "C" fn audio_sample(left: i16, right: i16) {
    SHARED.with_borrow_mut(|s| {
        if s.av_skip & AV_AUDIO == 0 {
            s.audio.extend_from_slice(&[left, right])
        }
    });
}

unsafe extern "C" fn audio_batch(data: *const i16, frames: usize) -> usize {
    LIFE.sound(frames);
    SHARED.with_borrow_mut(|s| {
        if s.av_skip & AV_AUDIO == 0 && !data.is_null() {
            s.audio.extend_from_slice(std::slice::from_raw_parts(data, frames * 2))
        }
    });
    frames
}

unsafe extern "C" fn input_poll() {}

/// A joypad read of `buttons`: one button (`id` 0..15) or all of them (JOYPAD_MASK).
fn joypad_read(buttons: u16, id: c_uint) -> i16 {
    match id {
        JOYPAD_MASK => buttons as i16,
        0..=15 => ((buttons >> id) & 1) as i16,
        _ => 0,
    }
}

unsafe extern "C" fn input_state(port: c_uint, device: c_uint, index: c_uint, id: c_uint) -> i16 {
    // Cores may use sub-classes of a device type (DualShock = ANALOG + 1<<8); they query with the base type.
    let device = device & 0xff;
    // Players 2 to 4: their pad and sticks; the touch screen is player 1's.
    if port != 0 {
        let Some(p) = (port as usize).checked_sub(1).filter(|p| *p < OTHER_PORTS) else { return 0 };
        let (buttons, analog) = SHARED.with_borrow(|s| s.others[p]);
        return match device {
            DEVICE_JOYPAD => joypad_read(buttons, id),
            DEVICE_ANALOG if index < 2 && id < 2 => analog[(index * 2 + id) as usize],
            _ => 0,
        };
    }
    if device == DEVICE_ANALOG {
        // index 0 = left stick, 1 = right; id 0 = x, 1 = y.
        return if index < 2 && id < 2 { SHARED.with_borrow(|s| s.analog[(index * 2 + id) as usize]) } else { 0 };
    }
    if matches!(device, DEVICE_POINTER | DEVICE_MOUSE | DEVICE_LIGHTGUN) {
        // The touch screen: libretro's RETRO_DEVICE_ID_POINTER_*, MOUSE_* and LIGHTGUN_* ids.
        let p = SHARED.with_borrow(|s| s.pointer);
        return match (device, id) {
            (DEVICE_POINTER, _) if index != 0 => 0,
            (DEVICE_POINTER, 0) => p.x,
            (DEVICE_POINTER, 1) => p.y,
            (DEVICE_POINTER, 2) | (DEVICE_POINTER, 3) => p.pressed as i16,
            (DEVICE_MOUSE, 0) => p.dx,
            (DEVICE_MOUSE, 1) => p.dy,
            (DEVICE_MOUSE, 2) => p.pressed as i16,
            (DEVICE_LIGHTGUN, 13) => p.x,
            (DEVICE_LIGHTGUN, 14) => p.y,
            (DEVICE_LIGHTGUN, 2) => p.pressed as i16,
            (DEVICE_LIGHTGUN, 15) => !p.pressed as i16,
            _ => 0,
        };
    }
    if device != DEVICE_JOYPAD {
        return 0;
    }
    SHARED.with_borrow_mut(|s| {
        let value=joypad_read(s.buttons,id);
        if s.input_probe {
            s.input_probe_reads+=1;
            s.input_probe_bits|=if id==JOYPAD_MASK {value as u16} else if value!=0 && id<16 {1u16<<id} else {0};
        }
        value
    })
}

/// The controller type to plug in from a port's list: the DualShock or another analog pad when `analog` (some cores
/// use sub-classes of DEVICE_ANALOG), else the plain joypad; Dreamcast and N64 cores name no "analog" type, their
/// standard pad has the sticks.
fn pad_for(types: &[(String, c_uint)], analog: bool) -> (String, c_uint) {
    let pick = |word: &str| types.iter().find(|(d, _)| d.to_ascii_lowercase().contains(word)).cloned();
    let joypad = || types.iter().find(|(_, id)| id & 0xff == DEVICE_JOYPAD).cloned();
    let analog_pad = if analog { pick("dualshock").or_else(|| pick("analog")) } else { None };
    analog_pad.or_else(joypad).unwrap_or_else(|| ("joypad".into(), DEVICE_JOYPAD))
}

/// The next start's game has cheats switched on (`cheats_at_start`), and which PPSSPP files may be given them.
static CHEATS_AT_START: Mutex<Option<fn(&str) -> bool>> = Mutex::new(None);

/// Before `Core::start`: the game has cheats switched on. PPSSPP reads its cheat file while it boots; from the start on that is
/// the private one (`vfs::redirect_cheats`), not the player's.
pub fn cheats_at_start() {
    cheats_at_start_if(crate::cheats::psp_core_listed);
}

fn cheats_at_start_if(listed: fn(&str) -> bool) {
    *CHEATS_AT_START.lock().unwrap_or_else(|e| e.into_inner()) = Some(listed);
}

/// What the core was given of the game's codes in this process.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Handover {
    /// Not one call: there is nothing to take back.
    #[default]
    Never,
    Active,
    Cleared,
    /// PPSSPP was refused a cheat path after the first call: what it holds isn't known. Only a new process leaves this.
    Unclear,
}

/// What `Core::set_cheats` came to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CheatsSet {
    Off,
    On,
    /// This core isn't given any codes, and wasn't called.
    Locked,
    /// Too early for this core: ask again once its game runs.
    Waits,
    /// The core didn't take every code; all are off again, and it gets no more in this process.
    Incomplete,
    /// Codes may go on working, whole or in part, and the core isn't called for them any more.
    Unclear,
}

/// PPSSPP's own rules for codes (`Core::set_cheats`).
struct PspCheats {
    /// The library as it was opened before it was loaded; None: it couldn't be.
    file: Option<std::fs::File>,
    /// That file is the one in memory.
    loaded: bool,
    /// Its SHA-256, once codes were wanted.
    sha: std::cell::OnceCell<Option<String>>,
    /// `vfs::cheat_refusals` before the first call.
    refused_before: std::cell::Cell<u64>,
    /// A hand-over that didn't arrive whole: no other follows.
    closed: std::cell::Cell<bool>,
}

impl PspCheats {
    fn open(core: &Path) -> PspCheats {
        PspCheats { file: std::fs::File::open(core).ok(), loaded: false, sha: Default::default(), refused_before: Default::default(), closed: Default::default() }
    }

    fn sha(&self) -> Option<&str> {
        self.sha
            .get_or_init(|| {
                use sha2::Digest;
                use std::io::Seek;
                let mut file = self.file.as_ref()?;
                file.rewind().ok()?;
                let mut hash = sha2::Sha256::new();
                std::io::copy(&mut file, &mut hash).ok()?;
                Some(hash.finalize().iter().map(|b| format!("{b:02x}")).collect())
            })
            .as_deref()
    }

    fn listed(&self, listed: fn(&str) -> bool) -> bool {
        cfg!(target_os = "linux") && self.sha().is_some_and(listed)
    }

    /// Whether the library around `address` is the opened file, by device and inode.
    fn is_loaded_at(&self, address: usize) -> bool {
        use std::os::unix::fs::MetadataExt;
        let (Some(m), Ok(maps)) = (self.file.as_ref().and_then(|f| f.metadata().ok()), std::fs::read_to_string("/proc/self/maps")) else { return false };
        maps.lines().any(|line| {
            let w: Vec<&str> = line.split_ascii_whitespace().collect();
            let [range, _, _, dev, inode, ..] = w[..] else { return false };
            let hex = |s: &str| u64::from_str_radix(s, 16).ok();
            let Some((from, to)) = range.split_once('-').and_then(|(a, b)| Some((hex(a)?, hex(b)?))) else { return false };
            let Some((major, minor)) = dev.split_once(':').and_then(|(a, b)| Some((hex(a)?, hex(b)?))) else { return false };
            // An overlay names a device of its own in stat and the one below it here; the inode is the same.
            let same_device = libc::makedev(major as _, minor as _) as u64 == m.dev() || libc::major(m.dev() as _) == 0;
            (from..to).contains(&(address as u64)) && inode.parse() == Ok(m.ino()) && same_device
        })
    }
}

/// The entry PPSSPP keeps of `code` in its cheat file under `index` (libretro/libretro.cpp, `retro_cheat_set`).
fn psp_entry(index: usize, code: &str) -> String {
    let words: Vec<&str> = code.split([' ', '+']).filter(|w| w.len() > 2).collect();
    let lines: String = words.chunks(2).map(|pair| if let [a, b] = pair { format!("_L {a} {b}\n") } else { format!("_L {} ", pair[0]) }).collect();
    ["_C1 ", &index.to_string(), "\n", &lines].concat()
}

/// Where PPSSPP's indices begin here. It counts the lines before the first code as entries, one more with every code, and puts
/// a code with a small index over the one before it; one past the end is added.
const PSP_FIRST_INDEX: usize = 1000;
/// PPSSPP's switch for its cheats.
const PSP_CHEATS_OPTION: &str = "ppsspp_cheats";

/// A loaded core with a running game.
pub struct Core {
    handover: std::cell::Cell<Handover>,
    /// Codes are due once the core's game runs (`CheatsSet::Waits`).
    cheats_due: std::cell::Cell<bool>,
    /// `cheats_turned_unclear` has said so.
    unclear_said: std::cell::Cell<bool>,
    psp_cheats: Option<PspCheats>,
    /// Its own thread was seen running since it was last handed a moment. `may_report` also says yes after a boot that never
    /// said so (`resume_gate::Turn::TimedOut`), and then nobody knows whether there is a game yet.
    ran: std::cell::Cell<bool>,
    lib: CoreLib,
    /// How far a core with a thread of its own is (`resume_gate`); None for every other core.
    gate: Option<std::sync::Arc<Gate>>,
    /// The right to its first `context_reset` (`first_context`).
    first: std::cell::RefCell<Option<FirstContext>>,
    /// Its graphics context is gone: nothing in it can be taken down any more.
    context_lost: std::cell::Cell<bool>,
    /// The state size it last named for a save or load (`state_size`).
    named_size: std::cell::Cell<Option<usize>>,
    /// A moment it was handed was as large as the size it names before its graphics are there: they are asked for once
    /// before the moment counts (`boot_turn`).
    probe: std::cell::Cell<bool>,
    /// The game in it is no longer one that may be played or saved: only a new instance of the core goes on.
    needs_fresh: std::cell::Cell<bool>,
    /// What `resume` handed over, until the core runs on from it (`settle`).
    pending: Option<PendingResume>,
    /// Called after each run nobody sees (`calm`, `confirm`), for the player's stall guard.
    progressed: fn(),
    pub av: AvInfo,
    pub name: String,
    /// The core's own version string (`library_version`), for RetroAchievements' user agent.
    pub version: String,
    sram_path: PathBuf,
    /// What is on disk, so unchanged saves aren't rewritten: the part the core's save covers (the whole file when it
    /// is shorter than the core's save).
    sram_written: Vec<u8>,
    /// The whole file as last read or handed to the card. A file longer than the core's save (another core's layout:
    /// gpSP's 128 KB GBA saves beside mGBA's 32 KB) keeps everything past the core's size on every write (`on_disk`).
    sram_file: Vec<u8>,
    /// When the battery save read at start was written (`resume` compares it with the state's time).
    sram_time: Option<SystemTime>,
    /// The battery save is on the card but couldn't be read (an input/output error): nothing is written over it
    /// (`read_sram`), and `save_trouble` says so.
    sram_unreadable: bool,
    /// Stops battery saves, including Drop, after a load and its rollback both failed.
    saves_blocked: bool,
    /// The cartridge clock's file (`MEMORY_RTC`), and what is on disk: like `sram_path` and `sram_written`.
    rtc_path: PathBuf,
    rtc_written: Vec<u8>,
    rtc_file: Vec<u8>,
    /// The clock's file is there and couldn't be read: like `sram_unreadable`, nothing is written over it.
    rtc_unreadable: bool,
    /// Writes the 10 s flushes off the game thread, and keeps what became of every write (`save_trouble`).
    saver: crate::save_writer::SaveWriter,
    /// Where the player notes the battery saves it wrote itself (Android; [`Core::note_battery_saves`]).
    battery_notes: Option<PathBuf>,
    /// Battery-save history (`save_history`): immutable pre-session SRAM+RTC snapshot and dedicated non-coalescing
    /// background worker so history writes never block `SaveWriter` or Quit.
    history_root: Option<PathBuf>,
    history_save_root: PathBuf,
    history_limits: crate::save_history::Limits,
    initial_sram: Option<Vec<u8>>,
    initial_rtc: Option<Vec<u8>>,
    history_pre_captured: bool,
    history_last_periodic: Option<std::time::Instant>,
    history_worker: Option<crate::save_history::HistoryWorker>,
    // Kept alive while the core may read it.
    _game_data: Vec<u8>,
    _game_path: CString,
    /// The patches applied to the game, by file name (`softpatch`), for Pixel Path; empty for an unpatched game.
    pub patches: Vec<String>,
    /// The unpacked or patched copy for a core that opens the file itself, removed after the core unloaded (`Drop` runs first).
    _prepared_copy: Option<crate::softpatch::TempDir>,
    /// Save states switched off for this system (`disable_states`).
    no_states: bool,
    /// How often `save_quick` asked for the state size, and the ms it took (`take_size_queries`).
    size_queries: std::cell::Cell<(u32, f32)>,
    /// A shorter state of at least this many bytes is padded with zeros to the core's size now (`pad_short_states`).
    pad_min: Option<usize>,
    /// The entry points called every frame, looked up once (`CoreFns`).
    fns: CoreFns,
    /// The state size the core last reported (0: not asked yet), for the states taken every frame (`save_state_into`).
    state_len: std::cell::Cell<usize>,
    fixed_size: bool,
    state_generation: std::cell::Cell<u64>,
}

type VoidFn = unsafe extern "C" fn();

/// The core's library. One whose core has a thread of its own is closed only after that core was unloaded in order; the
/// thread, a decoder of a game that wouldn't load, may still run in it.
struct CoreLib {
    lib: std::mem::ManuallyDrop<Library>,
    avio: std::mem::ManuallyDrop<Option<avio_eof::Installed>>,
    stays: bool,
}

impl std::ops::Deref for CoreLib {
    type Target = Library;
    fn deref(&self) -> &Library {
        &self.lib
    }
}

impl std::ops::DerefMut for CoreLib {
    fn deref_mut(&mut self) -> &mut Library {
        &mut self.lib
    }
}

impl Drop for CoreLib {
    fn drop(&mut self) {
        if self.stays {
            return;
        }
        // SAFETY: dropped once, here. The `avio_alloc_context` imports (`avio_eof`) are given back after the library closed.
        unsafe {
            std::mem::ManuallyDrop::drop(&mut self.lib);
            std::mem::ManuallyDrop::drop(&mut self.avio);
        }
    }
}

/// Why a game didn't start.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StartError {
    /// The core is unloaded again.
    Failed(String),
    /// The core is still loaded, with a thread that may be at work, and nothing in it may be called again. The process has
    /// to end; `note` is for the next start.
    Abandoned { line: String, note: VulkanNote },
}

impl StartError {
    pub fn line(self) -> String {
        match self {
            StartError::Failed(line) | StartError::Abandoned { line, .. } => line,
        }
    }
}

impl From<String> for StartError {
    fn from(line: String) -> StartError {
        StartError::Failed(line)
    }
}

impl From<&str> for StartError {
    fn from(line: &str) -> StartError {
        StartError::Failed(line.into())
    }
}

/// What a start that failed says about Vulkan (Android).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VulkanNote {
    None,
    /// The game didn't load after the core had asked for Vulkan: it may as well be the game.
    ThisGame,
    ThisCore,
}

/// Whether the core's thread is known to be where it can be stopped (`Core::calm`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Calm {
    Proven,
    /// It gave no sign in time. Nothing in it may be called again, the process ends.
    Stuck,
    /// It ended itself: the same.
    Dead,
}

/// What a call needs of a core with a thread of its own (`Core::enter`).
#[derive(Clone, Copy, PartialEq, Eq)]
enum Entry {
    /// Only that it hasn't ended itself.
    Alive,
    /// That its thread is known to run: it is stopped by the call, and only a running one stops.
    Running,
}

/// The size PPSSPP names before its graphics are there. Room for this much is found before it is asked.
const FIRST_ROOM: usize = 128 << 20;
/// Handed to the core only to wake it: no state is this short.
const NO_STATE: usize = 4096;
/// How long a core may take to show that its thread runs before it is given up (`calm`), and its watch waits on top of that
/// for a run that doesn't come back.
const CALM_LIMIT: std::time::Duration = std::time::Duration::from_secs(2);
const HUNG_AFTER: std::time::Duration = std::time::Duration::from_secs(3);
/// How long a moment loaded from the menu may take until the game runs on from it.
const CONFIRM_LIMIT: std::time::Duration = std::time::Duration::from_secs(10);

/// `len` zeros, or None when there is no room for them. The system hands them out page by page as they are touched, so room
/// for the largest state costs what the state itself takes.
fn zeros(len: usize) -> Option<Vec<u8>> {
    #[cfg(test)]
    if ROOM.with(|r| len > r.get()) {
        return None;
    }
    let layout = std::alloc::Layout::array::<u8>(len).ok().filter(|l| l.size() > 0)?;
    // SAFETY: the layout isn't empty; the allocation has exactly this length, capacity and alignment, all of it zeros.
    unsafe {
        let p = std::alloc::alloc_zeroed(layout);
        (!p.is_null()).then(|| Vec::from_raw_parts(p, len, len))
    }
}

#[cfg(test)]
thread_local! {
    /// Tests: more than this is refused (`zeros`).
    static ROOM: std::cell::Cell<usize> = const { std::cell::Cell::new(usize::MAX) };
}

#[cfg(test)]
pub(crate) fn room_for_tests(most: usize) {
    ROOM.with(|r| r.set(most));
}

/// What a size query and the save it was for came to (`Core::save_paired`).
enum Paired {
    State(Vec<u8>, std::time::Duration),
    TooLarge(usize),
    Refused,
}

/// A moment on its way into the core at the start.
struct PendingResume {
    again: bool,
    battery_unsaved: bool,
    save_is_newer: bool,
}

/// The core's per-frame entry points, looked up once at load instead of a `dlsym` per call. Plain function pointers:
/// they stay valid as long as the library, which the same `Core` owns.
#[derive(Clone, Copy, Default)]
struct CoreFns {
    run: Option<VoidFn>,
    serialize_size: Option<unsafe extern "C" fn() -> usize>,
    serialize: Option<unsafe extern "C" fn(*mut c_void, usize) -> bool>,
    unserialize: Option<unsafe extern "C" fn(*const c_void, usize) -> bool>,
}

impl CoreFns {
    unsafe fn of(lib: &Library) -> CoreFns {
        CoreFns {
            run: lib.get::<VoidFn>(b"retro_run").ok().map(|f| *f),
            serialize_size: lib.get::<unsafe extern "C" fn() -> usize>(b"retro_serialize_size").ok().map(|f| *f),
            serialize: lib.get::<unsafe extern "C" fn(*mut c_void, usize) -> bool>(b"retro_serialize").ok().map(|f| *f),
            unserialize: lib.get::<unsafe extern "C" fn(*const c_void, usize) -> bool>(b"retro_unserialize").ok().map(|f| *f),
        }
    }
}

#[cfg(test)]
thread_local! {
    /// Tests: reading this save file on this thread fails as a worn card sector does (EIO), the file left as it is.
    static UNREADABLE_SAVE: std::cell::RefCell<Option<PathBuf>> = const { std::cell::RefCell::new(None) };
}

/// A save file's bytes: `std::fs::read`, with a test seam for a read error (`UNREADABLE_SAVE`).
fn read_save_file(path: &Path) -> std::io::Result<Vec<u8>> {
    #[cfg(test)]
    if UNREADABLE_SAVE.with(|p| p.borrow().as_deref() == Some(path)) {
        return Err(std::io::Error::from_raw_os_error(libc::EIO));
    }
    std::fs::read(path)
}

/// One of the core's memory areas (`retro_get_memory_data`; 0 = battery save, 2 = work RAM). Mutable, so it
/// takes the core's library mutably: while the slice lives nothing else can call into the core (`run` and
/// the rest take `&Core`), and the core can't change the memory behind it. A free function, not a method,
/// so callers can keep using the other fields of `Core` meanwhile.
/// `alive`: the core hasn't ended itself (`Core::alive`).
fn memory_of(alive: bool, lib: &mut Library, id: c_uint) -> Option<&mut [u8]> {
    if !alive {
        return None;
    }
    unsafe {
        let data: Symbol<unsafe extern "C" fn(c_uint) -> *mut c_void> = lib.get(b"retro_get_memory_data").ok()?;
        let size: Symbol<unsafe extern "C" fn(c_uint) -> usize> = lib.get(b"retro_get_memory_size").ok()?;
        let (ptr, len) = (data(id), size(id));
        (!ptr.is_null() && len > 0).then(|| std::slice::from_raw_parts_mut(ptr as *mut u8, len))
    }
}

/// What became of the auto-resume state at start (`Core::resume`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Resume {
    /// There is none: the first start, or the last session ended without writing one.
    NoState,
    Resumed,
    /// Resumed from the state the last start loaded: that session crashed (or lost power) before it could
    /// write a new one. Tried once more only (`moments`).
    ResumedAgain,
    /// The core refused the state (another core version), or no player could read it. Where it is now:
    /// `moments::Session::put_aside`.
    Failed,
    /// The core isn't far enough to be handed a state, or never will be. It stays where it is.
    NotReady,
    /// The core took it and has yet to run on from it (`Core::boot_turn`, then `Core::settle`).
    Handed,
    /// The state couldn't be protected, so no core got it. It lies there as before (`moments::Blocked`).
    Unprotected,
    /// Not resumed: the battery save on disk is newer than the state and differs from the one inside it
    /// (written later in a session that crashed, or by RetroArch or a standalone emulator). The game
    /// starts fresh from that save instead.
    SaveIsNewer,
}

/// RetroArch's state container, which Flycast also unpacks: "RASTATE" and 1, then sections of a 4-byte name, a u32 length and
/// the data, each padded to 8 bytes; the core takes the length of its "MEM " section on trust. True when `data` is no such
/// container, or when every section it names lies inside the real bytes of the file (not the zero padding that follows
/// them in the buffer handed to the core) and a MEM section is there.
fn rastate_sections_fit(data: &[u8]) -> bool {
    if !data.starts_with(b"RASTATE\x01") {
        return true;
    }
    let mut at = 8usize;
    while data.len() - at > 8 {
        let name = &data[at..at + 4];
        let size = u32::from_le_bytes([data[at + 4], data[at + 5], data[at + 6], data[at + 7]]) as usize;
        at += 8;
        if size > data.len() - at {
            return false;
        }
        if name == b"MEM " {
            return true;
        }
        let aligned = (size + 7) & !7;
        if aligned > data.len() - at {
            return false;
        }
        at += aligned;
    }
    false
}

// PPSSPP treats a root named PSP (case insensitive) as the contents of /PSP.
// The dArkOS 1.18.1 core strips PSP for mkdir but not file opens: ENOENT on
// in-game saves. A literal /. keeps the same root and its PSP/SAVEDATA layout,
// without activating that shortcut. Do not canonicalize away the final dot.
fn core_save_directory(core: &Path, dir: &Path) -> CString {
    let root = if core_options::core_id(core) == "ppsspp" { dir.join(".") } else { dir.to_path_buf() };
    CString::new(root.as_os_str().as_encoded_bytes()).unwrap_or_default()
}

/// Effective ROM extensions for frontend archive handling.
///
/// The Android `gba_ds` build compiles static `libmgba` with `USE_LIBZIP=OFF` and `USE_MINIZIP=OFF`
/// (`android/cores.lock.json`), while `retro_get_system_info` still advertises `zip|7z` with
/// `need_fullpath=true`. Stripping `zip` and `7z` here routes both archive formats through the
/// frontend's bounded Rust extractor and `0700` fullpath staging so `.zip` launches succeed and
/// `.7z` shares the same entry, memory, and CRC checks while keeping the original archive's save stem.
fn effective_valid_extensions<'a>(core_id: &str, raw: &[&'a str]) -> Vec<&'a str> {
    if core_id == crate::armgba::GBA_DS_CORE {
        raw.iter().copied().filter(|e| !matches!(*e, "zip" | "7z")).collect()
    } else {
        raw.to_vec()
    }
}

impl Core {
    /// Loads `core_path`, initialises it and starts `rom` with the default discovered soft patches (if any).
    /// SRAM is read from `save_dir/<save stem>.srm` (isolated per patch when patched).
    /// `options` are the user's saved core option values; they win over our curated defaults
    /// (`core_options::curation`) and the core's own.
    pub fn load(core_path: &Path, rom: &Path, system_dir: &Path, save_dir: &Path, options: &[(&str, &str)]) -> Result<Core, String> {
        let patches = if rom.as_os_str().is_empty() { Vec::new() } else { crate::softpatch::find(rom) };
        Self::load_with_patches(core_path, rom, system_dir, save_dir, options, &patches)
    }

    /// Loads `core_path`, initialises it and starts `rom` applying the exact `patches` list (empty = unpatched
    /// original). SRAM and RTC files use `softpatch::save_stem(rom, patches)` so patched saves never overwrite the
    /// unmodified game's saves or another patch's saves.
    pub fn load_with_patches(core_path: &Path, rom: &Path, system_dir: &Path, save_dir: &Path, options: &[(&str, &str)], patches: &[PathBuf]) -> Result<Core, String> {
        let layers = core_options::OptionLayers {
            saved: options.iter().map(|(k, v)| ((*k).to_string(), (*v).to_string())).collect(),
            ..Default::default()
        };
        Self::load_with_layers(core_path, rom, system_dir, save_dir, &layers, patches)
    }

    /// Loads `core_path`, initialises it and starts `rom` using full layered core options (`underlay` < `curation` <
    /// `recommended` < `saved`) and `patches`.
    pub fn load_with_layers(
        core_path: &Path,
        rom: &Path,
        system_dir: &Path,
        save_dir: &Path,
        layers: &core_options::OptionLayers,
        patches: &[PathBuf],
    ) -> Result<Core, String> {
        Self::start(core_path, rom, system_dir, save_dir, layers, patches).map_err(StartError::line)
    }

    /// `load_with_layers`, for a player: a core that must be left alone after a failed start says so (`StartError`).
    pub fn start(
        core_path: &Path,
        rom: &Path,
        system_dir: &Path,
        save_dir: &Path,
        layers: &core_options::OptionLayers,
        patches: &[PathBuf],
    ) -> Result<Core, StartError> {
        crate::hw_render::reset();
        let core_id = core_options::core_id(core_path);
        let watched = crate::state_policy::core_boots_on_its_own_thread(&core_id);
        let instance = LIFE.begin();
        let gone = |core: &str| -> Result<(), StartError> {
            if watched && LIFE.ended(instance) {
                return Err(StartError::Abandoned { line: format!("{core} ended while it started"), note: VulkanNote::None });
            }
            Ok(())
        };
        SHARED.with_borrow_mut(|s| {
            *s = Shared::default();
            let id = core_id.as_str();
            s.mic = (id == "dsperate").then(ds_mic::Mic::default);
            #[cfg(target_os = "android")]
            crate::hw_render::core_loading(id);
            let profile = if cfg!(target_os = "android") { core_options::android_curation(id) } else { core_options::curation(id) };
            let handheld_defaults = crate::handheld_profile::current().core_option_defaults(id);
            s.opts = OptionSet::with_layers(profile, layers).with_profile_defaults(handheld_defaults);
            #[cfg(feature = "brick")]
            crate::brick_gles::core_loading(id);
            // Linux and Android alike (Android's player has the same Resolution row, `pause_options`).
            if crate::render_scale::row_for_core(id) {
                s.opts.row_decides.extend(crate::render_scale::CORE_KEYS);
            }
            // Options → Picture → Mode 7 decides bsnes's and bsnes-hd's Mode 7 options (`mode7_hd`).
            if matches!(id, "bsnes" | "bsnes_hd_beta") && crate::mode7_hd::here().is_some() {
                s.opts.row_decides.extend(crate::mode7_hd::CORE_KEYS);
            }
            // Options → Picture → Widescreen decides Flycast's widescreen patches and hack (`dc_widescreen`): only where the
            // start carries the row's options (a Dreamcast game), so a NAOMI or Atomiswave game keeps the Emulator switches.
            if crate::dc_widescreen::take_row_set(id) {
                s.opts.row_decides.extend(crate::dc_widescreen::CORE_KEYS);
            }
            s.trace = std::env::var_os("POCKET_CORE_TRACE").is_some();
            crate::vfs::TRACE.store(s.trace, std::sync::atomic::Ordering::Relaxed);
            s.system_dir = CString::new(system_dir.as_os_str().as_encoded_bytes()).unwrap_or_default();
            s.save_dir = core_save_directory(core_path, save_dir);
            s.content_dir = CString::new(rom.parent().unwrap_or(Path::new("/")).as_os_str().as_encoded_bytes()).unwrap_or_default();
        });
        let psp = core_id == "ppsspp";
        crate::vfs::guard_ppsspp(psp.then_some(save_dir));
        let mut psp_cheats = psp.then(|| PspCheats::open(core_path));
        let codes_on = CHEATS_AT_START.lock().unwrap_or_else(|e| e.into_inner()).take();
        if psp_cheats.as_ref().zip(codes_on).is_some_and(|(p, listed)| p.listed(listed)) {
            crate::vfs::redirect_cheats();
        }
        let lib = unsafe { Library::new(core_path) }.map_err(|e| format!("load {}: {e}", core_path.display()))?;
        let mut lib = CoreLib { lib: std::mem::ManuallyDrop::new(lib), avio: std::mem::ManuallyDrop::new(None), stays: watched };
        // The start's steps, in the first frame's log line (`startup::report`): a slow start says where its time went
        // (R36S hand test 20.11.2026 #7/#12: SNES and PS1 from a slow card took 10-15 s).
        start_mark("core library");
        if let Some(p) = psp_cheats.as_mut() {
            p.loaded = unsafe { lib.get::<VoidFn>(b"retro_run") }.is_ok_and(|run| p.is_loaded_at(*run as usize));
        }
        // A core linked against the system's FFmpeg 6+ (ROCKNIX's PPSSPP): a movie's last read of 0 bytes must end the
        // stream, or the movie's end spins forever (`avio_eof`).
        // Kept with the library: unloading it frees what the core took there.
        *lib.avio = unsafe {
            let addr = |name: &[u8]| lib.get::<VoidFn>(name).ok().map(|f| *f as usize);
            let done = addr(b"retro_run").map(|inside| avio_eof::install(inside, addr(b"avio_alloc_context")));
            if let Some(n) = done.as_ref().map(|d| d.imports).filter(|n| *n > 0) {
                eprintln!("[core] system FFmpeg: a movie's empty read ends it ({n} import(s) of avio_alloc_context)");
            }
            done
        };
        unsafe {
            let sym = |name: &[u8]| -> Result<Symbol<VoidFn>, String> {
                lib.get::<VoidFn>(name).map_err(|e| format!("{}: {e}", String::from_utf8_lossy(name)))
            };
            let set_env: Symbol<unsafe extern "C" fn(unsafe extern "C" fn(c_uint, *mut c_void) -> bool)> =
                lib.get(b"retro_set_environment").map_err(|e| e.to_string())?;
            set_env(environment);
            let set_video: Symbol<unsafe extern "C" fn(unsafe extern "C" fn(*const c_void, c_uint, c_uint, usize))> =
                lib.get(b"retro_set_video_refresh").map_err(|e| e.to_string())?;
            set_video(video_refresh);
            let set_audio: Symbol<unsafe extern "C" fn(unsafe extern "C" fn(i16, i16))> =
                lib.get(b"retro_set_audio_sample").map_err(|e| e.to_string())?;
            set_audio(audio_sample);
            let set_batch: Symbol<unsafe extern "C" fn(unsafe extern "C" fn(*const i16, usize) -> usize)> =
                lib.get(b"retro_set_audio_sample_batch").map_err(|e| e.to_string())?;
            set_batch(audio_batch);
            let set_poll: Symbol<unsafe extern "C" fn(unsafe extern "C" fn())> =
                lib.get(b"retro_set_input_poll").map_err(|e| e.to_string())?;
            set_poll(input_poll);
            let set_state: Symbol<unsafe extern "C" fn(unsafe extern "C" fn(c_uint, c_uint, c_uint, c_uint) -> i16)> =
                lib.get(b"retro_set_input_state").map_err(|e| e.to_string())?;
            set_state(input_state);
            gone(&core_id)?;
            sym(b"retro_init")?();
            gone(&core_id)?;
            start_mark("core init");

            let get_info: Symbol<unsafe extern "C" fn(*mut SystemInfo)> = lib.get(b"retro_get_system_info").map_err(|e| e.to_string())?;
            let mut info: SystemInfo = std::mem::zeroed();
            get_info(&mut info);
            gone(&core_id)?;
            let name = if info.library_name.is_null() { "core".into() } else { CStr::from_ptr(info.library_name).to_string_lossy().into_owned() };
            let version = if info.library_version.is_null() { String::new() } else { CStr::from_ptr(info.library_version).to_string_lossy().into_owned() };

            // Libretro's system info decides which archives to unpack and how to deliver the ROM.
            let exts = if info.valid_extensions.is_null() { String::new() } else { CStr::from_ptr(info.valid_extensions).to_string_lossy().to_ascii_lowercase() };
            if SHARED.with_borrow(|s| s.trace) {
                eprintln!("[core] {name}: extensions {exts}, need_fullpath {}, block_extract {}", info.need_fullpath, info.block_extract);
            }
            let raw_exts: Vec<&str> = exts.split('|').collect();
            let exts = effective_valid_extensions(&core_id, &raw_exts);
            let archive = crate::archive::archive_type(rom);
            let unpack = !info.block_extract && archive.is_some_and(|kind| !exts.contains(&kind));
            // An empty ROM path starts the core without a game (a console's BIOS menu), for cores
            // that support it.
            let no_game = rom.as_os_str().is_empty();
            // Soft-patching (`softpatch`): active patches are applied before the core sees the game; one that doesn't
            // apply stops the start with its reason, never a silent unpatched start.
            let patches: &[PathBuf] = if no_game { &[] } else { patches };
            let mut prepared_copy = None;
            let mut patch_names = Vec::new();
            let temp = || {
                // The Android player can always write to the app's own files directory.
                #[cfg(target_os = "android")]
                return crate::platform::data_dir();
                #[cfg(not(target_os = "android"))]
                std::env::temp_dir()
            };
            let (shown_path, game_data) = if !patches.is_empty() {
                let p = crate::softpatch::for_core(rom, &patches, &exts, info.need_fullpath, &temp())?;
                println!("softpatch: {} applied", p.names.join(", "));
                patch_names = p.names;
                prepared_copy = p.temp;
                (p.path, p.data)
            } else if unpack {
                let (name, data) = crate::archive::extract_rom(rom, &exts)?;
                if info.need_fullpath {
                    let (copy, staged_dir) = crate::softpatch::TempDir::stage(&temp(), Path::new(&name), &data)?;
                    prepared_copy = Some(staged_dir);
                    (copy, Vec::new())
                } else {
                    (rom.parent().unwrap_or(Path::new("")).join(name), data)
                }
            } else if info.need_fullpath || no_game {
                (rom.to_path_buf(), Vec::new())
            } else {
                // Bounded before reading: a file far larger than any cartridge is not read whole.
                (rom.to_path_buf(), crate::archive::read_bounded(rom, crate::archive::MAX_IN_MEMORY)?)
            };
            if !game_data.is_empty() {
                println!("game read: {} KB", game_data.len() / 1024);
            }
            start_mark("game read");
            let game_path = CString::new(shown_path.as_os_str().as_encoded_bytes()).map_err(|e| e.to_string())?;
            let game = GameInfo {
                path: game_path.as_ptr(),
                data: if game_data.is_empty() { std::ptr::null() } else { game_data.as_ptr() as *const c_void },
                size: game_data.len(),
                meta: std::ptr::null(),
            };
            // arqGBA starts a blank file (zeros) and shows white forever; mGBA refuses it. Refuse it the same way
            // (`armgba::is_blank`), from the bytes arqGBA gets or the file it opens itself. An archive handed over as it
            // is stays arqGBA's to read.
            if crate::armgba::is_name(&name) && !no_game {
                let whole_archive = archive.is_some() && !unpack && patches.is_empty();
                let ends = if whole_archive || crate::archive::archive_type(&shown_path).is_some() && game_data.is_empty() {
                    None
                } else if !game_data.is_empty() {
                    let n = game_data.len();
                    Some((game_data[..n.min(crate::armgba::HEAD)].to_vec(), game_data[n.saturating_sub(crate::armgba::TAIL)..].to_vec()))
                } else {
                    use std::io::{Read, Seek, SeekFrom};
                    let read = || -> std::io::Result<(Vec<u8>, Vec<u8>)> {
                        let mut f = std::fs::File::open(&shown_path)?;
                        let (mut head, mut tail) = (Vec::new(), Vec::new());
                        (&mut f).take(crate::armgba::HEAD as u64).read_to_end(&mut head)?;
                        let size = f.metadata()?.len();
                        f.seek(SeekFrom::Start(size.saturating_sub(crate::armgba::TAIL as u64)))?;
                        f.take(crate::armgba::TAIL as u64).read_to_end(&mut tail)?;
                        Ok((head, tail))
                    };
                    Some(read().map_err(|e| e.to_string())?)
                };
                if ends.is_some_and(|(head, tail)| crate::armgba::is_blank(&head, &tail)) {
                    return Err(StartError::Failed(format!("{name} could not load {}: the file is blank", rom.display())));
                }
            }
            let load_game: Symbol<unsafe extern "C" fn(*const GameInfo) -> bool> = lib.get(b"retro_load_game").map_err(|e| e.to_string())?;
            let loaded = load_game(if no_game { std::ptr::null() } else { &game });
            gone(&name)?;
            if !loaded {
                let why = SHARED.with_borrow(|s| s.last_error.clone());
                let line = if why.is_empty() { format!("{name} could not load {}", rom.display()) } else { format!("{name}: {why}") };
                if watched {
                    // Whether its loader still reads can't be seen from here: the core stays, with the game it was given.
                    std::mem::forget((game_data, game_path));
                    let note = if crate::hw_render::vulkan_requested() { VulkanNote::ThisGame } else { VulkanNote::None };
                    return Err(StartError::Abandoned { line, note });
                }
                return Err(StartError::Failed(line));
            }
            start_mark("game loaded");
            // The core has read its options while loading: the first GET_VARIABLE_UPDATE has nothing new, as in
            // RetroArch. ScummVM rereads them on an update and on its first frame that crashes (docs/HOST.md).
            SHARED.with_borrow_mut(|s| s.opts.take_changed());
            let get_av: Symbol<unsafe extern "C" fn(*mut AvInfo)> = lib.get(b"retro_get_system_av_info").map_err(|e| e.to_string())?;
            let mut av = AvInfo::default();
            get_av(&mut av);
            gone(&name)?;

            // Patched games get a deterministic patch-isolated save stem so the original and other patches stay apart.
            let stem = crate::softpatch::save_stem(rom, patches);
            let fns = CoreFns::of(&lib);
            let mut core = Core {
                handover: Default::default(),
                cheats_due: Default::default(),
                unclear_said: Default::default(),
                psp_cheats,
                ran: Default::default(),
                fns,
                state_len: Default::default(),
                fixed_size: false,
                state_generation: Default::default(),
                lib,
                gate: watched.then(|| std::sync::Arc::new(Gate::new(&LIFE, instance))),
                first: std::cell::RefCell::new(Some(FirstContext::new(&LIFE, watched.then_some(instance)))),
                context_lost: Default::default(),
                named_size: Default::default(),
                probe: Default::default(),
                needs_fresh: Default::default(),
                pending: None,
                progressed: || (),
                av,
                name,
                version,
                sram_path: save_dir.join(format!("{stem}.srm")),
                sram_written: Vec::new(),
                sram_file: Vec::new(),
                sram_time: None,
                sram_unreadable: false,
                saves_blocked: false,
                rtc_path: save_dir.join(format!("{stem}.rtc")),
                rtc_written: Vec::new(),
                rtc_file: Vec::new(),
                rtc_unreadable: false,
                saver: crate::save_writer::SaveWriter::new(),
                battery_notes: None,
                history_root: if cfg!(target_os = "android") { None } else { Some(crate::save_history::default_root()) },
                history_save_root: crate::save_history::default_save_root(),
                history_limits: crate::save_history::Limits::default(),
                initial_sram: None,
                initial_rtc: None,
                history_pre_captured: false,
                history_last_periodic: None,
                history_worker: None,
                _game_data: game_data,
                _game_path: game_path,
                patches: patch_names,
                _prepared_copy: prepared_copy,
                no_states: false,
                size_queries: Default::default(),
                pad_min: None,
            };
            // Flycast starts every Maple port disconnected. Its first-run setup waits for
            // all four device selections, including the controller carrying the VMU.
            // Configure them here so Android and other callers are ready before retro_run.
            if crate::core_options::core_id(core_path) == "flycast" {
                core.use_analog_pad();
                core.plug_other_players(true);
            }
            #[cfg(target_os = "linux")]
            if let Err(e) = crate::card_save_import::recover_pair_journal(&core.sram_path, &core.rtc_path) {
                eprintln!("save pair journal recovery {}: {e}", core.sram_path.display());
            }
            core.read_sram();
            core.read_rtc();
            Ok(core)
        }
    }

    /// One of the core's memory areas (battery save, work RAM), as `memory_of`.
    pub(crate) fn memory(&mut self, id: c_uint) -> Option<&mut [u8]> {
        memory_of(self.alive(), &mut self.lib, id)
    }

    fn read_sram(&mut self) {
        self.sram_unreadable = false;
        let mem = memory_of(self.alive(), &mut self.lib, MEMORY_SAVE_RAM);
        let found = crate::fsutil::settle_save(&self.sram_path).and_then(|()| read_save_file(&self.sram_path));
        self.saver.opened(&self.sram_path, found.as_ref().map_or(Basis::Absent, |saved| Basis::Bytes(saved.clone())));
        match found {
            // A core that shows its battery save only later (after the first frames): the file is still kept whole
            // (`on_disk`) and in the older saves before the first write, and an unreadable one is not written over.
            Ok(saved) if mem.is_none() => {
                if !self.history_pre_captured && !saved.is_empty() {
                    self.initial_sram = Some(saved.clone());
                }
                self.sram_file = saved;
            }
            Ok(saved) => {
                let mem = mem.expect("checked above");
                let n = mem.len().min(saved.len());
                mem[..n].copy_from_slice(&saved[..n]);
                if !self.history_pre_captured && !saved.is_empty() {
                    self.initial_sram = Some(saved.clone());
                }
                self.sram_written = saved[..n].to_vec();
                self.sram_file = saved;
                self.sram_time = std::fs::metadata(&self.sram_path).and_then(|m| m.modified()).ok();
            }
            // No file under this extension yet (`use_save_extension`): the save read before carries over and is
            // written there, at the core's size, at the first flush, as when it was compared whole.
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                if self.sram_file.len() > self.sram_written.len() {
                    self.sram_written.clear();
                    self.sram_file.clear();
                }
            }
            // The save is there and the card wouldn't hand it over (an input/output error: a failing card reads a worn sector
            // wrong and still writes a new one fine). The game runs without it, and nothing is written over it, or the next
            // flush would replace the player's save with the game's empty one.
            Err(e) => {
                eprintln!("battery save {}: {e}; not read, and nothing is written over it", self.sram_path.display());
                self.sram_unreadable = true;
            }
        }
    }

    /// The cartridge clock from `<game>.rtc`, before the first frame like the battery save. Nothing when the core
    /// has no clock memory (or one of size 0, as mGBA for GBA games) or there is no file yet.
    fn read_rtc(&mut self) {
        let Some(mem) = memory_of(self.alive(), &mut self.lib, MEMORY_RTC) else { return };
        // A clock that is there and can't be read is kept as it is, as the battery save is (`read_sram`): an empty
        // comparison would let the next flush write the core's fresh clock over it.
        let found = crate::fsutil::settle_save(&self.rtc_path).and_then(|()| read_save_file(&self.rtc_path));
        self.saver.opened(&self.rtc_path, found.as_ref().map_or(Basis::Absent, |saved| Basis::Bytes(saved.clone())));
        let saved = match found {
            Ok(saved) => saved,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return,
            Err(e) => {
                eprintln!("cartridge clock {}: {e}; not read, and nothing is written over it", self.rtc_path.display());
                self.rtc_unreadable = true;
                return;
            }
        };
        {
            let n = mem.len().min(saved.len());
            mem[..n].copy_from_slice(&saved[..n]);
            if !self.history_pre_captured && !saved.is_empty() {
                self.initial_rtc = Some(saved.clone());
            }
            self.rtc_written = saved[..saved.len().min(mem.len())].to_vec();
            self.rtc_file = saved;
        }
    }

    /// Whether the game's battery save in memory differs from the one on disk, in the length both have. A file longer
    /// than the core's save keeps its tail on every write (`on_disk`), so the tail can't make them differ.
    /// The whole file is compared, as far as the core's save reaches now (a core may show more of it after a load).
    fn sram_differs(&mut self) -> bool {
        memory_of(self.alive(), &mut self.lib, MEMORY_SAVE_RAM).is_some_and(|mem| {
            let n = mem.len().min(self.sram_file.len());
            mem[..n] != self.sram_file[..n]
        })
    }

    /// Whether the save in the core's memory lies beside the one on the card: written when somebody else's had taken the place.
    fn save_is_beside(&mut self) -> bool {
        memory_of(self.alive(), &mut self.lib, MEMORY_SAVE_RAM).is_some_and(|mem| crate::fsutil::kept_beside(&self.sram_path, mem))
    }

    /// Keeps the battery save under another extension (`hostsys::HostSystem::save_ext`) and reads it from
    /// there. A `.srm` read at load stays in memory when no such file exists yet, so it carries over.
    /// For `.sav` (the DS) a DraStic `<game>.dsv` next to the game becomes that `.sav` first when there is none
    /// (`dsv::take_over`); true when it did, for the toast.
    pub fn use_save_extension(&mut self, ext: &str) -> bool {
        let mut took = false;
        if ext != "srm" {
            let srm = self.sram_path.clone();
            self.sram_path = srm.with_extension(ext);
            if ext == "sav" {
                match crate::dsv::take_over(&srm.with_extension("dsv"), &self.sram_path, &srm) {
                    crate::dsv::Outcome::Took { bytes, footer } => {
                        println!("took over the DraStic save {}: {bytes} bytes{}", srm.with_extension("dsv").display(), if footer { ", footer cut off" } else { "" });
                        took = true;
                    }
                    crate::dsv::Outcome::Refused(why) => println!("DraStic save not taken over: {why}"),
                    crate::dsv::Outcome::Nothing => {}
                }
            }
            self.read_sram();
        }
        took
    }

    /// Copies the save another system left for this game on the second slot's card to the game's own, when it is plainly
    /// this game's (`foreign_save::take_over`), and reads it, before the first frame. The folder it came from, once the
    /// core holds the copy.
    #[cfg(target_os = "linux")]
    pub fn take_over_card_save(&mut self, games: &Path, system: &str, rom: &Path, core: &str) -> std::io::Result<Option<String>> {
        // A cartridge clock runs on in a file of its own, which is not taken over.
        if self.memory(MEMORY_RTC).is_some_and(|m| !m.is_empty()) {
            return Ok(None);
        }
        let Some(size) = self.memory(MEMORY_SAVE_RAM).map(|m| m.len()) else { return Ok(None) };
        let Some((from, bytes)) = crate::foreign_save::take_over(games, system, rom, core, size, &self.sram_path)? else { return Ok(None) };
        self.read_sram();
        let held = !self.sram_unreadable && self.memory(MEMORY_SAVE_RAM).is_some_and(|m| m.starts_with(&bytes));
        Ok(held.then_some(from))
    }

    /// Blocks SRAM/RTC writes after an unverified load, including the final Drop flush.
    pub fn block_saves(&mut self, blocked: bool) {
        self.saver.wait();
        self.saves_blocked = blocked;
    }

    pub fn saves_blocked(&self) -> bool {
        self.saves_blocked || self.needs_fresh.get()
    }

    // ---- A core with a thread of its own (`resume_gate`) ----------------------------------------------------------------

    /// Whether this core boots and runs on a thread of its own (`state_policy::core_boots_on_its_own_thread`).
    pub fn watched(&self) -> bool {
        self.gate.is_some()
    }

    /// Every call into the core asks here first, and again for the next one: a core can end itself in any of them. A call
    /// that would stop its thread also needs that thread to run.
    fn enter(&self, entry: Entry) -> bool {
        self.gate.as_ref().is_none_or(|g| !g.ended() && (entry == Entry::Alive || g.running()))
    }

    fn alive(&self) -> bool {
        self.enter(Entry::Alive)
    }

    /// It ended itself: nothing in it may be called again, and the process ends without unloading it.
    pub fn ended(&self) -> bool {
        !self.alive()
    }

    /// How far it is, for `moments`. The only [`Boot`](crate::resume_gate::Boot) of a running game's core.
    pub fn boot(&self, epochs: &crate::resume_gate::Epochs) -> crate::resume_gate::CoreBoot {
        crate::resume_gate::CoreBoot::new(self.gate.clone(), epochs)
    }

    /// The right to its first `context_reset`. Once, and only before its first frame.
    pub fn first_context(&self) -> Option<FirstContext> {
        self.first.borrow_mut().take()
    }

    /// Whether what it plays may be heard, count for achievements or go into a history: not while it boots, nor before it
    /// runs on from the moment it was handed.
    pub fn may_report(&self) -> bool {
        self.gate.as_ref().is_none_or(|g| g.open())
    }

    /// Whether it can be asked for a state now without frames in between that nobody sees. In play that is a frame or two
    /// after the last one; a pause or an exit runs them (`calm`).
    pub fn state_ready(&self) -> bool {
        !self.needs_fresh.get() && self.gate.as_ref().is_none_or(|g| g.open() && g.running())
    }

    /// Whether only a new instance of the core can go on: what is in this one is neither the game as it started nor a moment.
    pub fn needs_fresh(&self) -> bool {
        self.needs_fresh.get()
    }

    /// Its graphics context is gone: `calm` never says that it can be taken down.
    pub fn lose_context(&self) {
        self.context_lost.set(true);
    }

    /// Tells the player's stall guard of runs the player doesn't make itself.
    pub fn on_progress(&mut self, progressed: fn()) {
        self.progressed = progressed;
    }

    /// After each run of a game that is played: what it led to. The time counts from one of these to the next, until
    /// `boot_rests`.
    pub fn boot_turn(&self, now: std::time::Instant) -> Turn {
        let Some(gate) = &self.gate else { return Turn::Going };
        let turn = gate.turn(now);
        if gate.running() {
            self.ran.set(true);
        }
        if turn != Turn::Settled || !self.probe.replace(false) {
            return turn;
        }
        // It named the size it has before its graphics are there. Only a state it hands over itself shows that they are; that
        // wakes it once more, so it has to run on from there again.
        if matches!(self.save_paired(usize::MAX), Paired::State(..)) {
            self.ran.set(false);
            gate.hand_over();
            return Turn::Going;
        }
        self.needs_fresh.set(true);
        if gate.ended() { Turn::Died } else { Turn::TimedOut { handed: true } }
    }

    /// The game stands still: a pause, sleep.
    pub fn boot_rests(&self) {
        if let Some(g) = &self.gate {
            g.rest();
        }
    }

    /// `retro_run` with nothing pressed and nothing seen or heard. False: it ended.
    fn run_unseen(&self) -> bool {
        if !self.alive() {
            return false;
        }
        SHARED.with_borrow_mut(|s| {
            s.buttons = 0;
            s.analog = [0; 4];
            s.others = Default::default();
            s.pointer.pressed = false;
        });
        let _ = self.run_core(AV_ALL);
        (self.progressed)();
        self.alive()
    }

    /// Runs the core unseen until `done` says so, at most for `limit`; its context has to be current. A run that never comes
    /// back ends the process: everything the player had to put on the card is there before this.
    fn run_until(&self, limit: std::time::Duration, mut done: impl FnMut() -> bool) -> Calm {
        let (over, watch) = std::sync::mpsc::channel::<()>();
        let _ = std::thread::Builder::new().name("core-watch".into()).spawn(move || {
            if watch.recv_timeout(limit + HUNG_AFTER) == Err(std::sync::mpsc::RecvTimeoutError::Timeout) {
                eprintln!("the core doesn't come back from a frame: the game ends here");
                // SAFETY: ends the process; the core's own exit handlers would wait for the thread that hangs.
                unsafe { libc::_exit(0) };
            }
        });
        let began = std::time::Instant::now();
        let end = loop {
            if !self.alive() {
                break Calm::Dead;
            }
            if done() {
                break Calm::Proven;
            }
            if began.elapsed() >= limit {
                break Calm::Stuck;
            }
            if !self.run_unseen() {
                break Calm::Dead;
            }
            // A core that waits for its thread returns at once.
            std::thread::sleep(std::time::Duration::from_millis(2));
        };
        drop(over);
        end
    }

    /// Before its thread is stopped: that it runs. Costs nothing when that is known, else a few frames nobody sees or hears;
    /// the core's context has to be current. Every other core can be stopped at any time.
    pub fn calm(&self) -> Calm {
        let Some(gate) = self.gate.clone() else { return Calm::Proven };
        if self.context_lost.get() {
            return if gate.ended() { Calm::Dead } else { Calm::Stuck };
        }
        self.run_until(CALM_LIMIT, || gate.running())
    }

    /// After a load from the menu: the core runs on from the moment, however long it kept it to itself.
    fn confirm(&self) -> bool {
        let settled = std::cell::Cell::new(false);
        let ended = self.run_until(CONFIRM_LIMIT, || {
            settled.set(settled.get() || self.boot_turn(std::time::Instant::now()) == Turn::Settled);
            settled.get()
        });
        self.boot_rests();
        ended == Calm::Proven
    }

    /// Asks for the size, which stops the core's thread, and wakes it again with the save it was asked for. Room is found
    /// before. When there is none for a larger state, the core is woken with a few zeros instead.
    fn save_paired(&self, limit: usize) -> Paired {
        let (Some(size), Some(save)) = (self.fns.serialize_size, self.fns.serialize) else { return Paired::Refused };
        let Some(mut buf) = zeros(FIRST_ROOM) else { return Paired::Refused };
        if !self.enter(Entry::Running) {
            return Paired::Refused;
        }
        // SAFETY: the core is loaded and its thread runs (`enter`).
        let n = unsafe { size() };
        if n == 0 || !self.room(&mut buf, n) {
            self.wake();
            return if n > crate::state_file::MAX_STATE.min(limit) { Paired::TooLarge(n) } else { Paired::Refused };
        }
        if !self.alive() {
            return Paired::Refused;
        }
        let started = std::time::Instant::now();
        // SAFETY: `buf` holds at least `n` bytes.
        let ok = unsafe { save(buf.as_mut_ptr().cast(), n) };
        let took = started.elapsed();
        LIFE.woken();
        if !ok || !self.alive() {
            return Paired::Refused;
        }
        self.named_size.set(Some(n));
        if n > limit {
            return Paired::TooLarge(n);
        }
        buf.truncate(n);
        buf.shrink_to_fit();
        Paired::State(buf, took)
    }

    /// Hands `data` over, with the size asked right before. True: the core took it, or keeps it for later.
    fn load_paired(&self, data: &[u8]) -> Result<(), (bool, String)> {
        let error = |called: bool, why: &str| Err((called, why.to_string()));
        let (Some(size), Some(load)) = (self.fns.serialize_size, self.fns.unserialize) else { return error(false, "the core has no states") };
        if data.is_empty() {
            return error(false, "the file is empty");
        }
        if data.len() < self.pad_min.unwrap_or(crate::state_policy::PADDED_STATE_MIN) || data.len() > crate::state_file::MAX_STATE {
            return error(false, &format!("wrong size ({} bytes)", data.len()));
        }
        if !rastate_sections_fit(data) {
            return error(false, "the state is damaged");
        }
        let Some(mut buf) = zeros(data.len().max(FIRST_ROOM)) else { return error(false, "not enough memory") };
        buf[..data.len()].copy_from_slice(data);
        if !self.enter(Entry::Running) {
            return error(false, "the game isn't ready yet");
        }
        // SAFETY: the core is loaded and its thread runs (`enter`).
        let n = unsafe { size() };
        if n == 0 || (n > buf.len() && !self.room_with(&mut buf, n, data)) {
            self.wake();
            return error(false, &format!("wrong size ({} of {n} bytes)", data.len()));
        }
        if !self.alive() {
            return error(false, "the core ended");
        }
        // SAFETY: `buf` holds as many bytes as it is said to, never less than the core just asked for.
        let ok = unsafe { load(buf.as_ptr().cast(), n.max(data.len())) };
        LIFE.woken();
        if !self.alive() {
            return error(true, "the core ended");
        }
        if !ok {
            return error(true, "the core refused it");
        }
        self.named_size.set(Some(n));
        self.probe.set(n == FIRST_ROOM);
        self.ran.set(false);
        if let Some(gate) = &self.gate {
            gate.hand_over();
        }
        Ok(())
    }

    /// Room for `n` bytes, all zeros, in place of `buf`.
    fn room(&self, buf: &mut Vec<u8>, n: usize) -> bool {
        self.room_with(buf, n, &[])
    }

    fn room_with(&self, buf: &mut Vec<u8>, n: usize, data: &[u8]) -> bool {
        if n <= buf.len() {
            return true;
        }
        if n > crate::state_file::MAX_STATE {
            return false;
        }
        let Some(mut more) = zeros(n) else { return false };
        more[..data.len()].copy_from_slice(data);
        *buf = more;
        true
    }

    /// Starts the thread that a size query stopped, without a state: a few zeros, which no core takes. One that does has lost
    /// its game.
    fn wake(&self) {
        let Some(load) = self.fns.unserialize else { return };
        if !self.alive() {
            return;
        }
        let nothing = [0u8; NO_STATE];
        // SAFETY: the buffer has the length it is said to have.
        if unsafe { load(nothing.as_ptr().cast(), nothing.len()) } {
            eprintln!("the core took {NO_STATE} zeros for a state: this game is neither saved nor played on");
            self.needs_fresh.set(true);
        }
        LIFE.woken();
    }

    /// For a save or load the game waits for: the core's thread runs, after some frames nobody sees if need be. Not while it
    /// boots, nor while it has a moment to run on from, and never once its game is no longer one to save (`needs_fresh`).
    fn steady(&self) -> bool {
        !self.needs_fresh.get() && self.gate.as_ref().is_none_or(|g| g.open()) && self.calm() == Calm::Proven
    }

    /// The core runs on from the moment `resume` handed it (`Turn::Settled`): what that comes to. The battery save counts as
    /// it does for every core.
    pub fn settle(&mut self, session: &mut crate::moments::Session) -> Resume {
        let Some(p) = self.pending.take() else { return Resume::NoState };
        if !self.sram_differs() || (p.battery_unsaved && !p.save_is_newer && !self.save_is_beside()) {
            session.accepted();
            return if p.again { Resume::ResumedAgain } else { Resume::Resumed };
        }
        session.refuse();
        self.needs_fresh.set(true);
        Resume::SaveIsNewer
    }

    /// `settle` without waiting for the game's own frames: the core runs on unseen until it does, or never will. Its context has
    /// to be current.
    pub fn settle_now(&mut self, session: &mut crate::moments::Session) -> Resume {
        if self.confirm() { self.settle(session) } else { self.give_up_moment(session) }
    }

    /// What was copied out of the core reaches the card. No call into the core.
    pub fn finish_writes(&self) {
        self.saver.wait();
    }

    /// The moment `resume` handed over came to nothing: it goes aside, and the core with it.
    pub fn give_up_moment(&mut self, session: &mut crate::moments::Session) -> Resume {
        if self.pending.take().is_some() {
            session.refuse();
        }
        self.needs_fresh.set(true);
        Resume::Failed
    }

    /// Whether a moment is on its way into the core.
    pub fn handed(&self) -> bool {
        self.pending.is_some() || self.gate.as_ref().is_some_and(|g| g.handed())
    }

    /// Configures history roots/limits (tests).
    #[cfg(test)]
    pub fn set_history_roots(&mut self, history_root: PathBuf, save_root: PathBuf, limits: crate::save_history::Limits) {
        self.history_root = Some(history_root);
        self.history_save_root = save_root;
        self.history_limits = limits;
    }

    /// Waits for any queued background history capture to finish (tests).
    #[cfg(test)]
    pub fn wait_history(&self) {
        if let Some(w) = &self.history_worker {
            w.wait();
        }
    }

    /// Submits a non-coalescing background history capture of the save about to be overwritten:
    /// - first destructive write of the session: immutable pre-session snapshot (`BeforeOverwrite`)
    /// - subsequent writes after `periodic_cooldown_secs`: previous written save (`Periodic`).
    /// Never blocks `SaveWriter` or Quit, and respects `saves_blocked` / `sram_unreadable`.
    fn capture_history_before_write(&mut self) {
        if self.saves_blocked() || self.sram_unreadable {
            return;
        }
        let Some(history_root) = self.history_root.clone() else { return };
        if !crate::save_history::is_under_save_root(&self.history_save_root, &self.sram_path) {
            return;
        }
        let (reason, sram_bytes, rtc_bytes) = if !self.history_pre_captured {
            self.history_pre_captured = true;
            self.history_last_periodic = Some(std::time::Instant::now());
            let Some(init) = self.initial_sram.clone().filter(|b| !b.is_empty()) else { return };
            (crate::save_history::Reason::BeforeOverwrite, init, self.initial_rtc.clone().filter(|b| !b.is_empty()))
        } else {
            let cooldown = std::time::Duration::from_secs(self.history_limits.periodic_cooldown_secs);
            if self.history_last_periodic.is_some_and(|t| t.elapsed() < cooldown) {
                return;
            }
            // What is known to lie on the card, not what was only handed over for it.
            let Some(saved) = self.saver.confirmed(&self.sram_path).filter(|b| !b.is_empty()) else { return };
            self.history_last_periodic = Some(std::time::Instant::now());
            let rtc = self.saver.confirmed(&self.rtc_path).filter(|b| !b.is_empty());
            (crate::save_history::Reason::Periodic, saved, rtc)
        };
        let rtc_path = rtc_bytes.as_ref().map(|_| self.rtc_path.clone());
        let job = crate::save_history::CaptureJob {
            history_root,
            save_root: self.history_save_root.clone(),
            sram_path: self.sram_path.clone(),
            sram_bytes,
            rtc_path,
            rtc_bytes,
            reason,
            now: crate::save_history::now_secs(),
            limits: self.history_limits,
        };
        #[cfg(all(target_os = "linux", not(test)))]
        let spool_root = job.history_root.clone();
        self.history_worker
            .get_or_insert_with(|| {
                // On the card beside the older saves, not in /tmp: a power cut before pocket-ui's drain keeps them.
                #[cfg(all(target_os = "linux", not(test)))]
                let spool = Some(crate::save_history::spool_dir(&spool_root));
                #[cfg(not(all(target_os = "linux", not(test))))]
                let spool = None;
                crate::save_history::HistoryWorker::start_with_spool(spool)
            })
            .submit(job);
    }

    /// Flush any pending or in-flight history capture jobs to the spool right away without
    /// waiting for SD-card I/O (called before Fast Switch announces handoff).
    pub fn spool_pending_history(&mut self) {
        if let Some(w) = self.history_worker.as_mut() {
            w.flush_to_spool();
        }
    }

    /// From here on [`Core::write_sram`] notes in `notes` which files it wrote and with what (`save_import::note_battery`).
    pub fn note_battery_saves(&mut self, notes: PathBuf) {
        self.battery_notes = Some(notes);
    }

    /// Writes the game's battery save and its cartridge clock (each if the game has one and it changed, or its last
    /// write failed) next to RetroArch's, now and on this thread (quit, sleep), through `fsutil::write_atomic`: a power
    /// cut can't leave half a save behind, and a failed write leaves the last good file in place. A background write
    /// still running finishes first, so it can't land after this one. One try, never a wait for the card to recover:
    /// Err says why a file (this one or an earlier flush's) didn't reach the card (`save_trouble`), also when that is because the
    /// one there couldn't be read and stays: what was played isn't on the card then either.
    pub fn write_sram(&mut self) -> Result<(), crate::save_trouble::Trouble> {
        if self.saves_blocked() { return Err(crate::save_trouble::Trouble::Unwritable); }
        self.saver.wait();
        for id in [MEMORY_SAVE_RAM, MEMORY_RTC] {
            if (id == MEMORY_SAVE_RAM && self.sram_unreadable) || (id == MEMORY_RTC && self.rtc_unreadable) {
                continue;
            }
            let (path, written) = if id == MEMORY_RTC { (&self.rtc_path, &self.rtc_written) } else { (&self.sram_path, &self.sram_written) };
            let Some(mem) = memory_of(self.alive(), &mut self.lib, id) else { continue };
            if !self.saver.failed(path) && mem == written.as_slice() {
                continue;
            }
            let bytes = mem.to_vec();
            let file = on_disk(&bytes, if id == MEMORY_RTC { &self.rtc_file } else { &self.sram_file });
            self.capture_history_before_write();
            let path_owned = if id == MEMORY_RTC { self.rtc_path.clone() } else { self.sram_path.clone() };
            if self.saver.write_now(&path_owned, &file).is_ok() {
                // Only here, where all of `file` just went to the card: an `Ok` of this function says nothing about who
                // wrote what lies there.
                if let Some(notes) = &self.battery_notes {
                    crate::save_import::note_battery(notes, &path_owned, &file);
                }
                if id == MEMORY_RTC {
                    (self.rtc_written, self.rtc_file) = (bytes, file);
                } else {
                    (self.sram_written, self.sram_file) = (bytes, file);
                }
            }
        }
        self.save_trouble().map_or(Ok(()), Err)
    }

    /// Whether a moment taken now holds a newer battery save than the card does (`slots::battery_unsaved`), `battery` being what
    /// the write before it came to: only then may that moment win over the save at the next start. Not when somebody else's lies
    /// there, with or without room for a copy beside it, nor when the one there couldn't be read.
    pub fn newer_than_card(&self, battery: Result<(), crate::save_trouble::Trouble>) -> bool {
        let ours_failed = battery.is_err_and(|t| t != crate::save_trouble::Trouble::Unreadable) && !self.sram_unreadable;
        let clock = (!self.rtc_unreadable).then_some(&self.rtc_path);
        ours_failed && !std::iter::once(&self.sram_path).chain(clock).any(|p| self.saver.somebody_elses(p))
    }

    /// Waits for what was copied out of the core so far, on any thread and also when the core is gone.
    pub fn writes_left(&self) -> crate::save_writer::Rest {
        self.saver.rest()
    }

    /// The periodic flush (every 10 s): like `write_sram`, but the game thread only copies the bytes;
    /// `save_writer` writes them. A failed write is tried again at the next flush.
    /// True when the battery save itself changed and was handed over (the album's camera compares it: `sram_written`).
    pub fn write_sram_in_background(&mut self) -> bool {
        if self.saves_blocked() { return false; }
        let mut changed = false;
        for id in [MEMORY_SAVE_RAM, MEMORY_RTC] {
            if (id == MEMORY_SAVE_RAM && self.sram_unreadable) || (id == MEMORY_RTC && self.rtc_unreadable) {
                continue;
            }
            let failed = {
                let path = if id == MEMORY_RTC { &self.rtc_path } else { &self.sram_path };
                self.saver.failed(path)
            };
            if failed {
                if id == MEMORY_RTC { self.rtc_written.clear(); } else { self.sram_written.clear(); }
            }
            let Some(mem) = memory_of(self.alive(), &mut self.lib, id) else { continue };
            let prev = if id == MEMORY_RTC { self.rtc_written.as_slice() } else { self.sram_written.as_slice() };
            if mem == prev {
                continue;
            }
            let bytes = mem.to_vec();
            let file = on_disk(&bytes, if id == MEMORY_RTC { &self.rtc_file } else { &self.sram_file });
            self.capture_history_before_write();
            let path = if id == MEMORY_RTC { self.rtc_path.clone() } else { self.sram_path.clone() };
            self.saver.submit(path, file.clone());
            if id == MEMORY_RTC {
                (self.rtc_written, self.rtc_file) = (bytes, file);
            } else {
                (self.sram_written, self.sram_file) = (bytes, file);
            }
            changed |= id == MEMORY_SAVE_RAM;
        }
        changed
    }

    /// The battery save as last handed to the card (the periodic flush or the exit's).
    pub fn sram_written(&self) -> &[u8] {
        &self.sram_written
    }

    /// Why the game's saves don't reach the card, if the newest write of one failed (the flushes so far, without
    /// waiting for one under way) or the battery save on the card couldn't be read at the start (nothing is written over
    /// it then): pocket-core's line over the game and pocket-ui's note (`save_trouble`).
    /// After `write_sram`: the battery save and the clock as they were last written (or found at the start), read back
    /// from the card (`fsutil::verify_on_card`), for the exit save's receipt (`exit_receipt`). A file that was never there
    /// and has nothing to hold is fine; an unreadable save is no proof (`save_trouble` says so already). Its folder is
    /// synced too, and an error there (EIO) is no proof either. One the card gave back cut short or lost is written again
    /// at the next flush or quit, even when the game doesn't change it (they skip a memory equal to what was last
    /// written); one of its full size with other bytes is a save put there meanwhile (the file share): it stays, and what
    /// this session holds goes into a copy beside it (`fsutil::SaveConflict`).
    /// Err's flag: that is what happened, not a write of ours that failed.
    pub fn battery_on_card(&mut self) -> Result<(), (std::io::Error, bool)> {
        let check = |path: &Path, file: &[u8]| {
            crate::fsutil::verify_on_card(path, file).and_then(|()| path.parent().map_or(Ok(()), crate::fsutil::sync_dir_checked))
        };
        // Ours, cut short: gone, or the start of what was written and no more. Anything else (another size or other bytes)
        // may be a save the file share put there, which an older memory must not write over.
        let cut_short = |path: &Path, file: &[u8]| match std::fs::read(path) {
            Err(e) => e.kind() == std::io::ErrorKind::NotFound,
            Ok(on_card) => on_card.len() < file.len() && file.starts_with(&on_card),
        };
        let sram = (!self.sram_unreadable && !self.sram_file.is_empty()).then(|| check(&self.sram_path, &self.sram_file));
        let rtc = (!self.rtc_unreadable && !self.rtc_file.is_empty()).then(|| check(&self.rtc_path, &self.rtc_file));
        let sram_short = matches!(sram, Some(Err(_))) && cut_short(&self.sram_path, &self.sram_file);
        let rtc_short = matches!(rtc, Some(Err(_))) && cut_short(&self.rtc_path, &self.rtc_file);
        if sram_short {
            self.sram_written.clear();
        }
        if rtc_short {
            self.rtc_written.clear();
        }
        let mut replaced = false;
        // Somebody else's, as far as it can be read: ours is kept beside it, by the way every write goes.
        let mut apart = |r: Option<std::io::Result<()>>, short: bool, path: &Path, file: &[u8]| match r {
            Some(Err(e)) if !short && std::fs::read(path).is_ok() => {
                // A write that met it already has the newer one in the copy; `file` is what lay on the card before.
                let met = match self.saver.beside(path) {
                    Some(kept) => Err(std::io::Error::other(crate::fsutil::SaveConflict { kept })),
                    None => self.saver.write_now(path, file),
                };
                match met {
                    Err(now) if crate::fsutil::save_conflict(&now).is_some() => {
                        replaced = true;
                        Err(now)
                    }
                    _ => {
                        replaced |= self.saver.somebody_elses(path);
                        Err(e)
                    }
                }
            }
            // No save at the start, and the first one of this session found somebody else's there.
            None if file.is_empty() && self.saver.failed(path) && self.saver.somebody_elses(path) => {
                replaced = true;
                Err(self.saver.beside(path).map_or(std::io::ErrorKind::AlreadyExists.into(), |kept| std::io::Error::other(crate::fsutil::SaveConflict { kept })))
            }
            r => r.unwrap_or(Ok(())),
        };
        let sram = apart(sram, sram_short, &self.sram_path, &self.sram_file);
        let rtc = apart(rtc, rtc_short, &self.rtc_path, &self.rtc_file);
        sram.and(rtc).map_err(|e| (e, replaced))
    }

    pub fn save_trouble(&self) -> Option<crate::save_trouble::Trouble> {
        self.saver.trouble().or((self.sram_unreadable || self.rtc_unreadable).then_some(crate::save_trouble::Trouble::Unreadable))
    }

    /// Snapshot of the whole emulated machine (libretro serialize). A core that refuses because its state grew since
    /// `retro_serialize_size` was asked (Flycast measures and writes in two stops) is asked again once with the new size,
    /// instead of losing the save.
    pub fn save_state(&self) -> Option<Vec<u8>> {
        self.save_state_with_serialize_time().map(|(bytes, _)| bytes)
    }

    /// The elapsed time spent inside `retro_serialize`, excluding size queries, buffer allocation
    /// and file work. Retrying a grown state counts both serialize calls.
    pub fn save_state_with_serialize_time(&self) -> Option<(Vec<u8>, std::time::Duration)> {
        if self.no_states {
            return None;
        }
        if self.watched() {
            return match self.steady().then(|| self.save_paired(usize::MAX)) {
                Some(Paired::State(bytes, took)) => Some((bytes, took)),
                _ => None,
            };
        }
        unsafe {
            let size: Symbol<unsafe extern "C" fn() -> usize> = self.lib.get(b"retro_serialize_size").ok()?;
            let save: Symbol<unsafe extern "C" fn(*mut c_void, usize) -> bool> = self.lib.get(b"retro_serialize").ok()?;
            let mut elapsed = std::time::Duration::ZERO;
            let mut serialize = |buf: &mut [u8]| {
                if buf.is_empty() { return false; }
                let started = std::time::Instant::now();
                let ok = save(buf.as_mut_ptr() as *mut c_void, buf.len());
                elapsed += started.elapsed();
                ok
            };
            let mut buf = vec![0u8; size()];
            if serialize(&mut buf) {
                return Some((buf, elapsed));
            }
            let again = size();
            if again == buf.len() {
                return None;
            }
            buf = vec![0u8; again];
            serialize(&mut buf).then_some((buf, elapsed))
        }
    }

    fn invalidate_state_format(&self) {
        self.state_len.set(0);
        self.state_generation.set(self.state_generation.get().wrapping_add(1));
    }

    /// The core's states vary in size though it didn't say so (`hostsys::HostSystem::states_vary`): shorter ones are
    /// handed to it, as RetroArch hands every state file whatever its length.
    pub fn states_vary_in_size(&self) {
        self.invalidate_state_format();
        SHARED.with_borrow_mut(|s| s.serialization_quirks |= QUIRK_CORE_VARIABLE_SIZE);
    }

    /// The core's state size moves between the moment a state is written and the next start (Flycast: 53217183 bytes
    /// right after the start, 36439543 in the state written at quit): a state of `min` bytes or more that is shorter than
    /// the size now is handed over padded with zeros to that size, with the full length as its size, so that whatever
    /// the core reads stays inside the buffer. That protects memory, not the game: a cut-off state longer than `min`, one
    /// of another game or a damaged one is not recognised (the core's own checks and its version/RAM header decide).
    /// A RetroArch container ("RASTATE\1") must have every section length inside the real file bytes (`rastate_sections_fit`).
    pub fn pad_short_states(&mut self, min: usize) {
        self.invalidate_state_format();
        self.pad_min = Some(min);
    }

    /// What the shared policy (`state_policy`) says about this core's states: none at all (`core_no_states`), states that
    /// vary, or states padded to the size asked now. Linux and Android both call it before the first resume, so a core is
    /// treated alike on either.
    pub fn apply_state_policy(&mut self, core_id: &str) {
        if crate::state_policy::core_no_states(core_id).is_some() {
            self.disable_states();
        }
        self.invalidate_state_format();
        // Only a known constant-size writer can safely reuse a length. The test pattern writes two ints.
        self.fixed_size = core_id == "testpattern";
        if crate::state_policy::core_states_vary(core_id) {
            self.states_vary_in_size();
        }
        if crate::state_policy::core_pads_short_states(core_id) {
            self.pad_short_states(crate::state_policy::PADDED_STATE_MIN);
        }
    }

    /// No saving, loading or rewinding from here on, whatever the core offers (`hostsys::HostSystem::no_states`).
    pub fn disable_states(&mut self) {
        self.invalidate_state_format();
        self.no_states = true;
    }

    /// Whether states were switched off (`disable_states`). Unlike `has_states` it never asks a core.
    pub fn states_off(&self) -> bool {
        self.no_states
    }

    /// Whether the core has save states at all (ScummVM's state size is 0) and they are not switched off. One with a thread
    /// of its own isn't asked: the question alone stops it.
    pub fn has_states(&self) -> bool {
        if self.watched() {
            return !self.no_states && self.fns.serialize_size.is_some() && self.fns.serialize.is_some() && self.fns.unserialize.is_some();
        }
        !self.no_states
            && unsafe { self.lib.get::<unsafe extern "C" fn() -> usize>(b"retro_serialize_size").is_ok_and(|size| size() > 0) }
    }

    /// The size of the core's state (`retro_serialize_size`), None without states. mGBA makes a whole state to tell
    /// it, so it costs about half a save there: asked once, by Earlier's cost guard (`timeline`). Of a core with a thread of
    /// its own it is what it named for the last save or load, None before.
    pub fn state_size(&self) -> Option<usize> {
        if self.no_states {
            return None;
        }
        if self.watched() {
            return self.named_size.get();
        }
        unsafe { self.lib.get::<unsafe extern "C" fn() -> usize>(b"retro_serialize_size").ok().map(|size| size()) }
    }

    /// Like `save_state`, into a buffer that is reused from frame to frame (rewind takes one per frame).
    ///
    /// Reusing capacity is safe for any writer. Reusing the length requires a fixed format.
    pub fn save_state_into(&self, buf: &mut Vec<u8>) -> bool {
        self.capture(buf, false)
    }

    fn capture(&self, buf: &mut Vec<u8>, quick: bool) -> bool {
        self.capture_within(buf, quick, false, usize::MAX) == Captured::State
    }

    /// `zeroed`: `buf` holds nothing but zeros already, so only what is missing gets filled. A size over `limit` is
    /// told before anything is allocated. The core sees the same zeroed buffer either way.
    fn capture_within(&self, buf: &mut Vec<u8>, quick: bool, zeroed: bool, limit: usize) -> Captured {
        if self.no_states || self.saves_blocked() {
            *buf = Vec::new();
            return Captured::Refused;
        }
        if self.watched() {
            // In play only when its thread is known to run: no frames in between for these.
            *buf = Vec::new();
            return match self.state_ready().then(|| self.save_paired(limit)) {
                Some(Paired::State(bytes, _)) => {
                    *buf = bytes;
                    Captured::State
                }
                Some(Paired::TooLarge(n)) => Captured::TooLarge(n),
                Some(Paired::Refused) | None => Captured::Refused,
            };
        }
        let (Some(size), Some(save)) = (self.fns.serialize_size, self.fns.serialize) else {
            *buf = Vec::new();
            return Captured::Refused;
        };
        let fixed = self.fixed_size && self.pad_min.is_none()
            && SHARED.with_borrow(|s| s.serialization_quirks & QUIRK_CORE_VARIABLE_SIZE == 0);
        let mut zeroed = zeroed;
        let mut write = |buf: &mut Vec<u8>, n: usize| {
            // Good for one try: a refusing core may have written into it.
            if !std::mem::take(&mut zeroed) { buf.clear(); }
            if n == 0 || buf.try_reserve_exact(n.saturating_sub(buf.len())).is_err() { return false; }
            buf.resize(n, 0);
            unsafe { save(buf.as_mut_ptr().cast(), n) }
        };
        let kept = self.state_len.take();
        if fixed && kept > 0 && kept <= limit && write(buf, kept) {
            self.state_len.set(kept);
            return Captured::State;
        }
        let start = quick.then(std::time::Instant::now);
        let n = unsafe { size() };
        if let Some(t) = start {
            let (calls, ms) = self.size_queries.get();
            self.size_queries.set((calls + 1, ms + t.elapsed().as_secs_f32() * 1000.0));
        }
        if n > limit {
            *buf = Vec::new();
            return Captured::TooLarge(n);
        }
        let ok = write(buf, n);
        if fixed && ok { self.state_len.set(n); }
        if !ok { *buf = Vec::new(); }
        if ok { Captured::State } else { Captured::Refused }
    }

    /// Run-ahead already captured the real frame, in the same serialization format: copied into `buf` for the history.
    pub fn remember_frame(&self, history: &mut crate::rewind::Rewind, state: &[u8], buf: &mut Vec<u8>, limit: usize) -> Captured {
        history.bind(self.state_generation.get());
        if state.len() > limit {
            *buf = Vec::new();
            return Captured::TooLarge(state.len());
        }
        buf.clear();
        if state.is_empty() || buf.try_reserve_exact(state.len()).is_err() {
            *buf = Vec::new();
            return Captured::Refused;
        }
        buf.extend_from_slice(state);
        Captured::State
    }

    /// The running game's state into `buf`, for a history of the same format: one of another format (a reset, a changed
    /// option) is forgotten here, even if the next size happens to match. `buf` comes empty or all zeros
    /// (`rewind_recorder` clears it off this thread), and nothing larger than `limit` is allocated.
    pub fn capture_rewind(&self, history: &mut crate::rewind::Rewind, buf: &mut Vec<u8>, limit: usize) -> Captured {
        history.bind(self.state_generation.get());
        self.capture_within(buf, false, true, limit)
    }

    /// Neither player may advance a partially restored game. Recovery must load a valid moment first.
    pub fn rewind_frame(&mut self, history: &mut crate::rewind::Rewind) -> Option<(Option<Frame>, Vec<i16>, Option<AvInfo>, Option<Geometry>)> {
        if self.saves_blocked() { return None; }
        history.bind(self.state_generation.get());
        let state = history.step_back()?;
        if let Err((reached, why)) = self.load_own_state(state) {
            history.clear();
            if reached { self.block_saves(true); }
            eprintln!("rewind: {why}");
            return None;
        }
        Some(self.run(0))
    }

    /// The last capture may predate a change in the core's expected size.
    pub fn load_own_state(&self, data: &[u8]) -> Result<(), (bool, String)> {
        self.load_state_reached(data)
    }

    /// Loads a state (libretro unserialize). One shorter than the core's state size (an empty or cut-off file,
    /// a state of another core version) is refused before the core sees it: many cores read their full size
    /// whatever length they are given. Cores whose states vary in size check that themselves; Flycast's get padded
    /// (`pad_short_states`). The error
    /// says why, short enough for a toast.
    pub fn load_state(&self, data: &[u8]) -> Result<(), String> {
        self.load_state_reached(data).map_err(|(_, why)| why)
    }

    /// `load_state`; the error also says whether the core was called (and may have changed part of the game).
    pub fn load_state_reached(&self, data: &[u8]) -> Result<(), (bool, String)> {
        let error = |called: bool, why: String| Err((called, why));
        if let Err(why)=crate::ds::check_state(&self.name,data) {return error(false, why);}
        if self.no_states {
            return error(false, "no save states here".into());
        }
        if self.watched() {
            if !self.steady() {
                return error(false, "the game isn't ready yet".into());
            }
            self.load_paired(data)?;
            if self.confirm() {
                return Ok(());
            }
            // What ran before may still go back into it, should its thread come back.
            if let Some(gate) = &self.gate {
                gate.reopen();
            }
            return error(true, "the game didn't run on from it".into());
        }
        unsafe {
            let (Some(size), Some(load)) = (self.fns.serialize_size, self.fns.unserialize) else {
                return error(false, "the core has no states".into());
            };
            let variable = self.pad_min.is_none() && SHARED.with_borrow(|s| s.serialization_quirks & QUIRK_CORE_VARIABLE_SIZE != 0);
            let expected = size();
            if expected != self.state_len.get() { self.state_len.set(0); }
            if expected == 0 && !variable { return error(false, "the core has no states".into()); }
            if data.is_empty() {
                return error(false, "the file is empty".into());
            }
            let padded;
            let data = if data.len() < expected && !variable {
                match self.pad_min {
                    Some(min) if data.len() >= min => {
                        if !rastate_sections_fit(data) {
                            return error(false, "the state is damaged".into());
                        }
                        let mut buf = Vec::new();
                        if buf.try_reserve_exact(expected).is_err() { return error(false, format!("wrong size ({} of {expected} bytes)", data.len())); }
                        buf.extend_from_slice(data);
                        buf.resize(expected, 0);
                        padded = buf;
                        padded.as_slice()
                    }
                    _ => return error(false, format!("wrong size ({} of {expected} bytes)", data.len())),
                }
            } else {
                data
            };
            if load(data.as_ptr() as *const c_void, data.len()) {
                Ok(())
            } else {
                self.state_len.set(0);
                Err((true, "the core refused it".into()))
            }
        }
    }

    /// Instant resume at start: loads the game's Continue (`moments::Session::claim`), unless the battery
    /// save is newer (`Resume::SaveIsNewer`).
    ///
    /// Most cores keep the battery save inside their states. A state older than the save on disk would
    /// put the older save back into the game, and the 10 s flush (`write_sram`) would then write it over
    /// the newer file: the in-game save made after the state was taken would be gone (a session that
    /// crashed after an in-game save, or one played in RetroArch or standalone melonDS in between).
    /// Restoring only the newer save into the resumed game is not enough either: the game keeps its own
    /// copy of the older one in its RAM and writes that back at its next save. So the game starts fresh.
    ///
    /// The state is claimed before it loads (`moments::Session::claim`): marked on the card, then moved to a name that
    /// says a core had it. A clean exit or a sleep writes a new one. When a session ends without that (a crash, a dead
    /// battery), the next start finds only the claimed state. It is still the quit point of the session before, so it is
    /// tried once more (the battery-save check above applies the same way). If that start ends the same way, maybe because
    /// of the state, the one after starts fresh. A state the core refuses is not tried again: it goes into a free slot.
    ///
    /// A state that can't be read (a compressed one whose length or checksum fails: a card that confirmed a write it
    /// never finished) never reaches the core; the next one in Continue's order is read instead, usually the one the
    /// session that wrote it had started from.
    pub fn resume(&mut self, session: &mut crate::moments::Session, boot: &dyn crate::resume_gate::Boot) -> Resume {
        use crate::moments::Claim;
        // States switched off: the core never sees one, and a state file left from before stays as it is.
        if self.no_states {
            return Resume::NoState;
        }
        let moment = match session.claim(boot) {
            Claim::Ready(m) | Claim::InPlace(m) => m,
            Claim::Nothing => {
                self.nobody_elses();
                return Resume::NoState;
            }
            Claim::NotNow => return Resume::NotReady,
            Claim::Unprotected(_) | Claim::Held(_) => return Resume::Unprotected,
            // Kept for recovery; the game starts from its battery save.
            Claim::GivenUp | Claim::PutAside(_) => {
                self.nobody_elses();
                return Resume::Failed;
            }
        };
        // The note belongs to the exit that wrote the state passed over, never to an older one: that one must not win over
        // the battery save on the card. Nor may any when that save was somebody else's: it is the game's from here on.
        let theirs = [&self.sram_path, &self.rtc_path].iter().any(|p| crate::fsutil::is_theirs(p));
        let battery_unsaved = crate::slots::take_battery_unsaved(&moment.root) && !moment.passed_over && !theirs;
        self.nobody_elses();
        let save_is_newer = matches!((self.sram_time, moment.at), (Some(save_at), Some(state_at)) if save_at > state_at);
        // The game as it starts, to go back to: a whole snapshot only when the clock already says the battery save is
        // newer (it costs a serialize at start), else at least its battery save (small) and a reset.
        // One with a thread of its own goes back to nothing: a new instance takes its place.
        if self.watched() {
            return match self.load_paired(&moment.bytes) {
                Ok(()) => {
                    self.pending = Some(PendingResume { again: moment.again, battery_unsaved, save_is_newer });
                    Resume::Handed
                }
                Err((reached, why)) => {
                    eprintln!("resume: {why}");
                    session.refuse();
                    if reached {
                        self.needs_fresh.set(true);
                    }
                    Resume::Failed
                }
            };
        }
        let fresh = if save_is_newer { self.save_state() } else { None };
        let sram_at_start = self.memories_now();
        if let Err((reached, why)) = self.load_state_reached(&moment.bytes) {
            eprintln!("resume: {why}");
            session.refuse();
            // The core may have put part of the state in place before it gave up, its battery save among it, which the
            // next flush would write over the one on disk: back to the start.
            if reached {
                self.back_to_start(fresh, sram_at_start);
            }
            return Resume::Failed;
        }
        // The contents decide, not the clock: a battery save on disk that differs from the one in the state
        // was written later (pocket-core writes the battery save before the state) or brought in from elsewhere.
        // Unless the state's own exit couldn't write the battery save and nothing wrote one since: then the state's is
        // the newer one, and the next flush puts it on the card. Not when somebody else's save was why: then the state's lies
        // in a copy beside that one, which is the game's save from here on.
        if !self.sram_differs() || (battery_unsaved && !save_is_newer && !self.save_is_beside()) {
            session.accepted();
            return if moment.again { Resume::ResumedAgain } else { Resume::Resumed };
        }
        session.refuse();
        self.back_to_start(fresh, sram_at_start);
        Resume::SaveIsNewer
    }

    /// The saves on the card are the ones this session goes on from, whoever wrote them (`fsutil::is_theirs`).
    fn nobody_elses(&self) {
        for path in [&self.sram_path, &self.rtc_path] {
            if crate::fsutil::is_theirs(path) {
                crate::fsutil::mark_theirs(path, false);
            }
        }
    }

    /// At start: a state that is no moment of the game's own (`showcase::continue_from`). Refused after the core had it, the
    /// game is as it started, its battery save and clock the same to the byte, or this core writes nothing any more and only
    /// a new one goes on (`needs_fresh`).
    pub fn adopt(&mut self, state: &[u8]) -> Result<(), String> {
        let sram_at_start = self.memories_now();
        let fresh = self.save_state();
        let Err((reached, why)) = self.load_state_reached(state) else { return Ok(()) };
        if reached {
            self.back_to_start(fresh, sram_at_start.clone());
            if self.memories_now() != sram_at_start {
                self.back_to_start(None, sram_at_start.clone());
            }
            if self.memories_now() != sram_at_start {
                self.needs_fresh.set(true);
            }
        }
        Err(why)
    }

    /// The game as it started, after a state that must not stay: the snapshot taken before (`fresh`), else a reset with
    /// the battery save it had then.
    fn back_to_start(&mut self, fresh: Option<Vec<u8>>, sram_at_start: [Option<Vec<u8>>; 2]) {
        if fresh.is_some_and(|f| self.load_state(&f).is_ok()) {
            return;
        }
        self.reset();
        for (id, start) in [MEMORY_SAVE_RAM, MEMORY_RTC].into_iter().zip(sram_at_start) {
            if let (Some(mem), Some(start)) = (memory_of(self.alive(), &mut self.lib, id), start) {
                let n = mem.len().min(start.len());
                mem[..n].copy_from_slice(&start[..n]);
            }
        }
    }

    /// The battery save and the cartridge clock as they are now (`back_to_start` puts them back after a reset).
    fn memories_now(&mut self) -> [Option<Vec<u8>>; 2] {
        [MEMORY_SAVE_RAM, MEMORY_RTC].map(|id| memory_of(self.alive(), &mut self.lib, id).map(|m| m.to_vec()))
    }

    /// Path to this session's battery save file (isolated per active patch when patched).
    pub fn sram_path(&self) -> &Path {
        &self.sram_path
    }

    /// Path to this session's cartridge RTC file (isolated per active patch when patched).
    pub fn rtc_path(&self) -> &Path {
        &self.rtc_path
    }

    /// From the start: the console's reset button. The battery save and cartridge clock stay as they are.
    pub fn restart(&mut self) {
        // ROCKNIX Gambatte resets its RTC base in retro_reset. A real cartridge's clock survives reset.
        // Copy the live memory (not the last disk flush), and reacquire its pointer after the reset.
        let rtc = memory_of(self.alive(), &mut self.lib, MEMORY_RTC).map(|m| m.to_vec());
        self.reset();
        if let (Some(saved), Some(mem)) = (rtc, memory_of(self.alive(), &mut self.lib, MEMORY_RTC)) {
            if mem.len() == saved.len() {
                mem.copy_from_slice(&saved);
            }
        }
    }

    /// retro_reset: the console's reset button.
    fn reset(&self) {
        // A core with a thread of its own crashes on it or hangs: the player starts a new instance (`needs_fresh`).
        if self.watched() {
            self.needs_fresh.set(true);
            return;
        }
        self.invalidate_state_format();
        // Yabause makes a new cheat list in retro_reset but keeps the old one's count, and then reads past the new one:
        // the list is emptied first, and the codes are given again (`cheats_due`).
        let cheats_again = self.name.eq_ignore_ascii_case("yabause") && self.handover.get() == Handover::Active;
        if cheats_again {
            self.reset_cheats();
        }
        unsafe {
            if let Ok(f) = self.lib.get::<VoidFn>(b"retro_reset") {
                f();
            }
        }
        if cheats_again {
            self.cheats_due.set(true);
        }
    }

    /// Loads a core without a game, only to read the options it declares (`pocket-core --dump-options`).
    pub fn probe_options(core_path: &Path) -> Result<OptionSet, String> {
        SHARED.with_borrow_mut(|s| {
            *s = Shared::default();
            s.opts = OptionSet::new(core_options::curation(&core_options::core_id(core_path)), &[]);
        });
        let lib = unsafe { Library::new(core_path) }.map_err(|e| format!("load {}: {e}", core_path.display()))?;
        unsafe {
            let set_env: Symbol<unsafe extern "C" fn(unsafe extern "C" fn(c_uint, *mut c_void) -> bool)> = lib.get(b"retro_set_environment").map_err(|e| e.to_string())?;
            set_env(environment);
            if let Ok(init) = lib.get::<VoidFn>(b"retro_init") {
                init();
            }
            if let Ok(deinit) = lib.get::<VoidFn>(b"retro_deinit") {
                deinit();
            }
        }
        Ok(SHARED.with_borrow_mut(|s| std::mem::take(&mut s.opts)))
    }

    /// The pause menu changed a core option. True when the value changed. The core is told afterwards,
    /// so it can show or hide the options that depend on this one.
    pub fn set_option(&self, key: &str, value: &str) -> bool {
        let changed = SHARED.with_borrow_mut(|s| s.opts.set(key, value));
        if changed {
            self.notify_options();
        }
        changed
    }

    /// Back to the defaults plus the saved `opt.*` values (after Save changes or Restore defaults).
    pub fn reload_options(&self, saved: &[(String, String)]) -> bool {
        let changed = SHARED.with_borrow_mut(|s| s.opts.reload(saved));
        if changed {
            self.notify_options();
        }
        changed
    }

    fn notify_options(&self) {
        self.invalidate_state_format();
        // Outside the borrow: the core answers with SET_CORE_OPTIONS_DISPLAY calls.
        if let Some(cb) = SHARED.with_borrow(|s| s.update_display).filter(|_| self.alive()) {
            unsafe { cb() };
        }
        SHARED.with_borrow_mut(|s| s.opts.mark_dirty());
    }

    /// Options the menu should show now, and their values.
    pub fn options_snapshot(&self) -> (Vec<core_options::FileCategory>, Vec<core_options::FileOption>) {
        SHARED.with_borrow(|s| s.opts.snapshot())
    }

    /// RetroArch underlay entries that are active for visible `options` (not overridden by curation or a profile).
    pub fn options_retroarch_underlay(&self, options: &[core_options::FileOption]) -> std::collections::BTreeMap<String, String> {
        SHARED.with_borrow(|s| s.opts.active_underlay(options))
    }

    /// True once after options, their visibility or the button names changed: time to rewrite the snapshot file.
    pub fn take_snapshot_dirty(&self) -> bool {
        SHARED.with_borrow_mut(|s| s.opts.take_dirty() | std::mem::take(&mut s.inputs_dirty))
    }

    /// The core's names for player 1's buttons.
    pub fn described_inputs(&self) -> Vec<Described> {
        SHARED.with_borrow(|s| s.described.clone())
    }

    /// Enable bounded diagnostic observations of player 1's actual joypad callback reads.
    pub fn input_probe(&self, enabled:bool) {
        SHARED.with_borrow_mut(|s| {s.input_probe=enabled;s.input_probe_reads=0;s.input_probe_bits=0;});
    }
    /// Reads and clears the diagnostic interval, without changing any button state.
    pub fn take_input_probe(&self)->(u64,u16) {
        SHARED.with_borrow_mut(|s|(std::mem::take(&mut s.input_probe_reads),std::mem::take(&mut s.input_probe_bits)))
    }

    /// Analog sticks for cores that read them: left x/y, right x/y.
    pub fn set_analog(&self, analog: [i16; 4]) {
        SHARED.with_borrow_mut(|s| s.analog = analog);
    }

    /// The finger on the touch screen for the next frame, as -32767..32767 across the picture (`None`: no
    /// finger). Cores read it as RETRO_DEVICE_POINTER, as a light gun's aim, or as mouse movement.
    pub fn set_pointer(&self, at: Option<(i16, i16)>) {
        let (w, h) = (self.av.geometry.base_width as f32, self.av.geometry.base_height as f32);
        SHARED.with_borrow_mut(|s| {
            let old = s.pointer;
            s.pointer = match at {
                Some((x, y)) if old.pressed => {
                    Pointer { pressed: true, x, y, dx: ((x as f32 - old.x as f32) / 65534.0 * w) as i16, dy: ((y as f32 - old.y as f32) / 65534.0 * h) as i16 }
                }
                Some((x, y)) => Pointer { pressed: true, x, y, dx: 0, dy: 0 },
                None => Pointer { pressed: false, dx: 0, dy: 0, ..old },
            };
        });
    }

    /// The current value of a core option.
    pub fn option_value(&self, key: &str) -> Option<String> {
        SHARED.with_borrow(|s| s.opts.get(key).map(String::from))
    }

    /// True when the loaded core declared a known aspect-ratio option (`handheld_profile::ASPECT_OPTION_KEYS`).
    pub fn has_aspect_option(&self) -> bool {
        SHARED.with_borrow(|s| s.opts.has_any_option(crate::handheld_profile::ASPECT_OPTION_KEYS))
    }

    /// True when the player explicitly saved a known aspect-ratio option (`handheld_profile::ASPECT_OPTION_KEYS`).
    pub fn has_saved_aspect_option(&self) -> bool {
        SHARED.with_borrow(|s| s.opts.has_any_saved(crate::handheld_profile::ASPECT_OPTION_KEYS))
    }

    /// The pads a game of `system` starts with, on Linux and Android: where `controls::analog_pad` says so, the analog
    /// pad in every port; elsewhere player 1's port stays as the core has it and players 2 to 4 get the plain joypad.
    /// Before the first frame, and again for a fresh instance of the core. Returns one line per port plugged, for the
    /// log, and whether players 2 to 4 got a pad.
    pub fn plug_pads(&self, system: &str) -> (Vec<String>, bool) {
        let analog = crate::controls::analog_pad(system);
        let first = analog.then(|| format!("player 1: {}", self.use_analog_pad()));
        let others = self.plug_other_players(analog);
        let multiplayer = !others.is_empty();
        (first.into_iter().chain(others).collect(), multiplayer)
    }

    /// Plugs an analog pad (DualShock-style) into player 1's port. The core's own list of controller
    /// types decides the device id (some cores use sub-classes of DEVICE_ANALOG). Cores whose standard
    /// pad has the sticks already (Dreamcast, N64: no type named "analog") get that one, the plain
    /// joypad, as RetroArch plugs in: Flycast without it has no controller and so no memory card.
    /// Returns the description of the pad chosen.
    pub(crate) fn use_analog_pad(&self) -> String {
        let types = SHARED.with_borrow(|s| s.pad_types.clone());
        let (desc, id) = pad_for(&types, true);
        self.plug(0, id);
        format!("{desc} (device {id})")
    }

    /// Plugs a pad into the ports of players 2 to 4 that the core lists (SET_CONTROLLER_INFO), as RetroArch does at
    /// the start: the analog pad where player 1 has one (`analog`), else the plain joypad. Ports the core doesn't
    /// list keep what the core plugged in itself. Returns one line per port plugged, for the log.
    pub(crate) fn plug_other_players(&self, analog: bool) -> Vec<String> {
        let ports = SHARED.with_borrow(|s| s.port_types.clone());
        ports
            .iter()
            .enumerate()
            .skip(1)
            .take(OTHER_PORTS)
            .filter(|(_, types)| !types.is_empty())
            .map(|(port, types)| {
                let (desc, id) = pad_for(types, analog);
                self.plug(port as c_uint, id);
                format!("player {}: {desc} (device {id})", port + 1)
            })
            .collect()
    }

    fn plug(&self, port: c_uint, device: c_uint) {
        if !self.alive() {
            return;
        }
        unsafe {
            if let Ok(f) = self.lib.get::<unsafe extern "C" fn(c_uint, c_uint)>(b"retro_set_controller_port_device") {
                f(port, device);
            }
        }
    }

    /// Players 2 to 4 (`player` 1..3) for the next frames: joypad bits and sticks. Player 1's buttons go with `run`.
    pub fn set_player(&self, player: usize, buttons: u16, analog: [i16; 4]) {
        if let Some(p) = player.checked_sub(1).filter(|p| *p < OTHER_PORTS) {
            SHARED.with_borrow_mut(|s| s.others[p] = (buttons, analog));
        }
    }

    /// One byte of the core's work RAM (test aid: shows whether a cheat has written its value).
    pub fn peek_ram(&mut self, offset: usize) -> Option<u8> {
        self.memory(2).and_then(|m| m.get(offset).copied())
    }

    /// Hands the core exactly these cheat codes (`retro_cheat_reset`, then `retro_cheat_set` for each, all enabled). None: takes
    /// back what it was given, with one reset; a core that was given none isn't called.
    ///
    /// PPSSPP writes codes into a file of the player's (`vfs::guard_ppsspp`). It is given any only when this very library is on
    /// the list of those proven to reach that file through our file interface alone (`cheats::psp_core_listed`), it took that
    /// interface, and the private folder stands in for the player's; else it isn't called at all.
    pub fn set_cheats(&self, codes: &[String]) -> CheatsSet {
        self.set_cheats_if(codes, crate::cheats::psp_core_listed)
    }

    /// `set_cheats` with another list of PPSSPP libraries (tests: their core is built on the spot).
    #[doc(hidden)]
    pub fn set_cheats_if(&self, codes: &[String], listed: fn(&str) -> bool) -> CheatsSet {
        let set = self.hand_cheats(codes, listed);
        if self.psp_cheats.is_some() {
            // Off, its default, PPSSPP works by a code once, when it is given. It asks for the option in its next frame, so its
            // thread finds the whole file.
            let hold = |value| SHARED.with_borrow_mut(|s| s.opts.hold(PSP_CHEATS_OPTION, value));
            match set {
                CheatsSet::On => hold(Some("enabled")),
                CheatsSet::Off | CheatsSet::Locked | CheatsSet::Incomplete => hold(None),
                CheatsSet::Unclear if codes.is_empty() => hold(None),
                CheatsSet::Unclear | CheatsSet::Waits => {}
            }
        }
        set
    }

    fn hand_cheats(&self, codes: &[String], listed: fn(&str) -> bool) -> CheatsSet {
        self.cheats_due.set(false);
        let before = self.look_at_handover();
        if before == Handover::Unclear {
            return CheatsSet::Unclear;
        }
        // A core that boots, or was just handed a moment, isn't called: it is asked again once it runs (`cheats_due`).
        // So is YabaSanshiro before its graphics are there.
        let waits = self.psp_cheats.is_some() && !self.takes_codes() || self.cheat_list_missing();
        if codes.is_empty() {
            if before == Handover::Active && waits {
                self.cheats_due.set(true);
                return CheatsSet::Waits;
            }
            if before == Handover::Active && self.alive() {
                self.take_back_cheats();
            }
            return if self.look_at_handover() == Handover::Unclear { CheatsSet::Unclear } else { CheatsSet::Off };
        }
        let Some(psp) = &self.psp_cheats else {
            if waits {
                self.cheats_due.set(true);
                return CheatsSet::Waits;
            }
            self.give_cheats(codes, 0);
            return CheatsSet::On;
        };
        if psp.closed.get() {
            return CheatsSet::Incomplete;
        }
        if !psp.loaded || !SHARED.with_borrow(|s| s.took_vfs) || !psp.listed(listed) {
            return CheatsSet::Locked;
        }
        if waits {
            self.cheats_due.set(true);
            return CheatsSet::Waits;
        }
        if !crate::vfs::redirect_cheats() {
            return CheatsSet::Locked;
        }
        if before == Handover::Never {
            psp.refused_before.set(crate::vfs::cheat_refusals());
        }
        self.give_cheats(codes, PSP_FIRST_INDEX);
        if self.look_at_handover() == Handover::Unclear {
            return CheatsSet::Unclear;
        }
        let there = crate::vfs::private_cheats().unwrap_or_default();
        let whole = codes.iter().enumerate().all(|(i, code)| {
            let entry = psp_entry(PSP_FIRST_INDEX + i, code);
            there.iter().any(|file| file.windows(entry.len()).any(|w| w == entry.as_bytes()))
        });
        if whole && self.alive() {
            return CheatsSet::On;
        }
        eprintln!("cheats: the core didn't take every code");
        psp.closed.set(true);
        self.take_back_cheats();
        if self.look_at_handover() == Handover::Unclear { CheatsSet::Unclear } else { CheatsSet::Incomplete }
    }

    /// Where the hand-over stands now. PPSSPP reads its cheat file again while the game runs: a refusal then counts too.
    fn look_at_handover(&self) -> Handover {
        let refused = |p: &PspCheats| crate::vfs::cheat_refusals() != p.refused_before.get();
        if matches!(self.handover.get(), Handover::Active | Handover::Cleared) && self.psp_cheats.as_ref().is_some_and(refused) {
            eprintln!("cheats: the core was refused a cheat file; it gets no more codes");
            self.handover.set(Handover::Unclear);
        }
        self.handover.get()
    }

    /// Whether codes may go on working though nobody can take them back: only a new process is free of them.
    pub fn cheats_unclear(&self) -> bool {
        self.look_at_handover() == Handover::Unclear
    }

    /// The same, once: when it has come about.
    pub fn cheats_turned_unclear(&self) -> bool {
        self.cheats_unclear() && !self.unclear_said.replace(true)
    }

    /// Codes were asked for before the core could take them, and it can now.
    pub fn cheats_due(&self) -> bool {
        self.cheats_due.get() && if self.psp_cheats.is_some() { self.takes_codes() } else { !self.cheat_list_missing() }
    }

    /// YabaSanshiro makes its cheat list at its first `context_reset` (`YabauseInit`) and drops codes handed before.
    fn cheat_list_missing(&self) -> bool {
        self.name.eq_ignore_ascii_case("yabasanshiro") && self.first.borrow().is_some()
    }

    /// Whether the game is known to run, on from its start or from the moment it was handed.
    fn takes_codes(&self) -> bool {
        self.may_report() && self.ran.get() && !self.handed() && !self.needs_fresh()
    }

    /// The one reset that takes the codes back. PPSSPP says nothing when it couldn't write its file: what is in it counts.
    fn take_back_cheats(&self) {
        self.handover.set(Handover::Cleared);
        self.reset_cheats();
        let left = |file: &Vec<u8>| file.windows(3).any(|w| w == b"\n_C");
        if self.psp_cheats.is_some() && crate::vfs::private_cheats().is_some_and(|files| files.iter().any(left)) {
            eprintln!("cheats: the core still has its codes after the reset; it gets no more");
            self.handover.set(Handover::Unclear);
        }
    }

    fn reset_cheats(&self) {
        // SAFETY: the core is alive (every caller asked).
        unsafe {
            if let Ok(reset) = self.lib.get::<VoidFn>(b"retro_cheat_reset") {
                if self.alive() {
                    reset();
                }
            }
        }
    }

    fn give_cheats(&self, codes: &[String], first: usize) {
        if !self.alive() {
            return;
        }
        self.handover.set(Handover::Active);
        self.reset_cheats();
        unsafe {
            let Ok(set) = self.lib.get::<unsafe extern "C" fn(c_uint, bool, *const c_char)>(b"retro_cheat_set") else { return };
            let codes = codes.iter().flat_map(|code| crate::cheats::core_codes(&self.name, code));
            for (i, code) in codes.enumerate() {
                if let Ok(c) = CString::new(code) {
                    if !self.alive() || self.look_at_handover() == Handover::Unclear {
                        return;
                    }
                    set((first + i) as c_uint, true, c.as_ptr());
                }
            }
        }
    }

    /// Where RetroAchievements reads the game's memory (`achievements::session`): the memory map the core gave
    /// (SET_MEMORY_MAPS) and its memory functions.
    pub fn achievement_memory(&self) -> AchievementMemory {
        unsafe {
            AchievementMemory {
                descriptors: SHARED.with_borrow(|s| s.memory_map.clone()),
                data: self.lib.get::<unsafe extern "C" fn(c_uint) -> *mut c_void>(b"retro_get_memory_data").ok().map(|f| *f),
                size: self.lib.get::<unsafe extern "C" fn(c_uint) -> usize>(b"retro_get_memory_size").ok().map(|f| *f),
            }
        }
    }

    /// Screen rotation the core asked for: quarter turns counter-clockwise (0 = upright).
    pub fn rotation(&self) -> u32 {
        SHARED.with_borrow(|s| s.rotation)
    }

    /// Number of discs the core knows about (0 when it has no disc control).
    pub fn disc_count(&self) -> u32 {
        SHARED.with_borrow(|s| s.disk).filter(|_| self.alive()).map_or(0, |d| unsafe { (d.get_num_images)() })
    }

    /// The disc in the drive (0-based, as the core says it) and how many discs the core knows; None without disc
    /// control. The pause menu's Disc row (`pocket_ui::disc`).
    pub fn disc(&self) -> Option<(u32, u32)> {
        let d = SHARED.with_borrow(|s| s.disk).filter(|_| self.alive())?;
        unsafe { Some(((d.get_image_index)(), (d.get_num_images)())) }
    }

    /// Swaps to the next disc of a multi-disc game (wraps around); returns the new 1-based number the core confirmed.
    pub fn next_disc(&self) -> Option<u32> {
        let (at, n) = self.disc()?;
        let next = (at + 1) % n.max(1);
        self.change_disc(next).ok().map(|i| i + 1)
    }

    /// Puts disc `index` (0-based) in (`change_disc`). False on any refusal or an unconfirmed result.
    pub fn set_disc(&self, index: u32) -> bool {
        self.change_disc(index).is_ok()
    }

    /// Puts disc `index` (0-based) in, the way the disk control interface asks for it: tray open, the disc set, tray
    /// closed. Every step's answer counts, and the disc is only taken as changed when the core reads back the tray closed
    /// and `index` in the drive. Returns the confirmed index. When setting the disc is refused, the tray is closed again
    /// on the disc that was in, so the game goes on as before.
    pub fn change_disc(&self, index: u32) -> Result<u32, DiscChange> {
        let Some(d) = SHARED.with_borrow(|s| s.disk).filter(|_| self.alive()) else { return Err(DiscChange::NoControl) };
        unsafe {
            let count = (d.get_num_images)();
            if count < 2 || index >= count {
                return Err(DiscChange::NoSuchDisc);
            }
            if !(d.set_eject_state)(true) {
                return Err(DiscChange::Open);
            }
            if !(d.set_image_index)(index) {
                if !(d.set_eject_state)(false) {
                    return Err(DiscChange::Close);
                }
                return Err(DiscChange::Insert);
            }
            if !(d.set_eject_state)(false) {
                return Err(DiscChange::Close);
            }
            if (d.get_eject_state)() || (d.get_image_index)() != index {
                return Err(DiscChange::Unconfirmed);
            }
            Ok(index)
        }
    }

    /// Runs one emulated frame with the given joypad bits; returns the new frame (if any) and audio.
    pub fn run(&self, buttons: u16) -> (Option<Frame>, Vec<i16>, Option<AvInfo>, Option<Geometry>) {
        self.run_with(buttons, AV_ALL)
    }

    /// Pending `SET_SYSTEM_AV_INFO` or `SET_GEOMETRY` updates emitted outside `run_with` (for example during `context_reset`).
    pub fn take_av_changes(&self) -> (Option<AvInfo>, Option<Geometry>) {
        SHARED.with_borrow_mut(|s| (s.av_changed.take(), s.geometry_changed.take()))
    }

    /// Standard libretro feedback, immediately before the frame. The callback
    /// runs outside Shared's lock because a core may query its environment.
    pub fn audio_buffer_status(&self, active: bool, occupancy: u32, underrun_likely: bool) {
        let callback = SHARED.with_borrow(|s| s.audio_buffer.and_then(|c| c.callback)).filter(|_| self.alive());
        if let Some(callback) = callback { unsafe { callback(active, occupancy.min(100), underrun_likely); } }
    }

    /// `run`, making only what `enable` asks for (AV_VIDEO, AV_AUDIO): the rest is dropped, and a core that asks
    /// (GET_AUDIO_VIDEO_ENABLE) can skip drawing or mixing it. For frames that are never shown or heard:
    /// run-ahead's (`run_ahead`) and fast-forward's.
    pub fn run_with(&self, buttons: u16, enable: u32) -> (Option<Frame>, Vec<i16>, Option<AvInfo>, Option<Geometry>) {
        if self.saves_blocked() { return (None, Vec::new(), None, None); }
        SHARED.with_borrow_mut(|s| s.buttons = buttons);
        let (frame, mut audio, av, geometry) = self.run_core(enable);
        // The sound of a boot nobody asked for, or from before the moment the core was handed.
        if !self.may_report() {
            audio.clear();
        }
        (frame, audio, av, geometry)
    }

    fn run_core(&self, enable: u32) -> (Option<Frame>, Vec<i16>, Option<AvInfo>, Option<Geometry>) {
        if !self.alive() { return (None, Vec::new(), None, None); }
        // Its first frame: no first graphics start after this.
        self.first.borrow_mut().take();
        let frame_time = SHARED.with_borrow_mut(|s| {
            s.av_skip = AV_ALL & !enable;
            // This frame's sound goes into the handed-back buffer (`recycle`), unless a threaded core already began it.
            if s.audio.is_empty() && s.audio.capacity() < s.spare_audio.capacity() {
                s.audio = std::mem::take(&mut s.spare_audio);
            }
            s.frame_time
        });
        unsafe {
            // Outside the lock: the core may call back into the environment from it.
            if let Some(FrameTime { callback: Some(cb), reference }) = frame_time {
                cb(reference);
            }
            if let Some(run) = self.fns.run.filter(|_| self.alive()) {
                LIFE.run();
                run();
            }
        }
        SHARED.with_borrow_mut(|s| {
            s.av_skip = 0;
            (s.frame.take(), std::mem::take(&mut s.audio), s.av_changed.take(), s.geometry_changed.take())
        })
    }

    /// Hands back what `run` returned once the caller is done with it: the next frames reuse the buffers (`spare_frame`).
    /// Optional; whatever is not handed back is simply freed. One spare of each is kept.
    pub fn recycle(&self, frame: Option<Frame>, mut audio: Vec<i16>) {
        audio.clear();
        SHARED.with_borrow_mut(|s| {
            if let Some(f) = frame {
                if s.spare_frame.as_ref().is_none_or(|k| k.data.capacity() < f.data.capacity()) {
                    s.spare_frame = Some(f);
                }
            }
            if audio.capacity() > s.spare_audio.capacity() {
                s.spare_audio = audio;
            }
        });
    }

    /// What the core said about its states (SET_SERIALIZATION_QUIRKS, `QUIRK_*`).
    pub fn serialization_quirks(&self) -> u64 {
        SHARED.with_borrow(|s| s.serialization_quirks)
    }

    /// `save_state_into` for run-ahead: the state stays in memory and this core loads it again
    /// (`load_quick`), which the core hears as "fast savestates" (GET_AUDIO_VIDEO_ENABLE).
    pub fn save_quick(&self, buf: &mut Vec<u8>) -> bool {
        SHARED.with_borrow_mut(|s| s.quick_state = true);
        let ok = self.capture(buf, true);
        SHARED.with_borrow_mut(|s| s.quick_state = false);
        ok
    }

    /// How often `save_quick` asked for the state size since the last call, and how long that took (ms).
    pub fn take_size_queries(&self) -> (u32, f32) {
        self.size_queries.take()
    }

    /// Run-ahead shares rewind's size and padding checks.
    pub fn load_quick(&mut self, data: &[u8]) -> bool {
        SHARED.with_borrow_mut(|s| s.quick_state = true);
        let result = self.load_own_state(data);
        SHARED.with_borrow_mut(|s| s.quick_state = false);
        if matches!(result, Err((true, _))) { self.block_saves(true); }
        result.is_ok()
    }
}

/// The end of a core, and the only one. One with a thread of its own is unloaded only when `calm` found that thread running
/// and nothing woke it since; else everything of it stays as it is, and the player ends the process.
impl Drop for Core {
    fn drop(&mut self) {
        if !self.enter(Entry::Running) || (self.watched() && self.context_lost.get()) {
            // What was copied out of it still reaches the card.
            self.saver.wait();
            std::mem::forget((std::mem::take(&mut self._game_data), std::mem::take(&mut self._game_path)));
            return;
        }
        let _ = self.write_sram();
        for step in [b"retro_unload_game".as_slice(), b"retro_deinit"] {
            if !self.alive() {
                return;
            }
            // SAFETY: the core is loaded, and nothing calls into it after these two.
            unsafe {
                if let Ok(f) = self.lib.get::<VoidFn>(step) {
                    f();
                }
            }
        }
        if self.psp_cheats.is_some() {
            crate::vfs::forget_private_cheats();
        }
        // Unloaded in order: its library may go.
        self.lib.stays = !self.alive();
    }
}

/// The file a battery save (or cartridge clock) write puts on the card: the core's bytes, then everything an existing
/// longer file holds past them, byte for byte. Another core may have written a bigger save of the same game (gpSP's
/// 128 KB GBA save, 32 KB of game data plus padding, beside mGBA's 32 KB); a write never makes a save file shorter, so
/// switching cores can't cut off what the other one keeps there. A shorter file grows to the core's size.
fn on_disk(core: &[u8], file: &[u8]) -> Vec<u8> {
    let mut out = core.to_vec();
    if file.len() > core.len() {
        out.extend_from_slice(&file[core.len()..]);
    }
    out
}

/// RETRO_DEVICE_ID_JOYPAD_* bit numbers.
pub mod joypad {
    pub const B: u16 = 0;
    pub const Y: u16 = 1;
    pub const SELECT: u16 = 2;
    pub const START: u16 = 3;
    pub const UP: u16 = 4;
    pub const DOWN: u16 = 5;
    pub const LEFT: u16 = 6;
    pub const RIGHT: u16 = 7;
    pub const A: u16 = 8;
    pub const X: u16 = 9;
    pub const L: u16 = 10;
    pub const R: u16 = 11;
    pub const L2: u16 = 12;
    pub const R2: u16 = 13;
    pub const L3: u16 = 14;
    pub const R3: u16 = 15;
}

impl Frame {
    /// The frame as packed 8-bit RGB, for previews.
    pub fn to_rgb(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity((self.width * self.height * 3) as usize);
        for y in 0..self.height as usize {
            let row = &self.data[y * self.pitch..];
            for x in 0..self.width as usize {
                // Widen before scaling: a 5-bit value times 255 doesn't fit in a u8.
                let c = |v: u16, bits: u32| ((v as u32 * 255) / ((1 << bits) - 1)) as u8;
                let (r, g, b) = match self.format {
                    PIXEL_XRGB8888 => (row[x * 4 + 2], row[x * 4 + 1], row[x * 4]),
                    PIXEL_RGB565 => {
                        let v = u16::from_le_bytes([row[x * 2], row[x * 2 + 1]]);
                        (c((v >> 11) & 0x1f, 5), c((v >> 5) & 0x3f, 6), c(v & 0x1f, 5))
                    }
                    _ => {
                        let v = u16::from_le_bytes([row[x * 2], row[x * 2 + 1]]);
                        (c((v >> 10) & 0x1f, 5), c((v >> 5) & 0x1f, 5), c(v & 0x1f, 5))
                    }
                };
                out.extend_from_slice(&[r, g, b]);
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn psp_memstick_keeps_psp_subdirectory_even_when_mount_is_named_psp() {
        for core in ["ppsspp_libretro.so", "libppsspp_libretro.so"] {
            for root in ["/storage/saves/psp", "/storage/roms/psp", "/media/EASYROMS/My Games/psp", "/sdcard/data/saves/0123456789abcdef"] {
                let dir = super::core_save_directory(std::path::Path::new(core), std::path::Path::new(root));
                // PPSSPP selects its shortcut from the literal final component.
                let filename = dir.to_str().unwrap().rsplit('/').next().unwrap();
                assert!(!filename.eq_ignore_ascii_case("psp"), "{root}: PPSSPP would strip PSP from mkdir but not file opens");
                assert_eq!(std::path::Path::new(dir.to_str().unwrap()).join("PSP/SAVEDATA"), std::path::Path::new(root).join("PSP/SAVEDATA"));
            }
        }
    }

    #[test]
    fn other_cores_keep_their_shared_memory_card_paths() {
        for core in ["flycast_libretro.so", "melondsds_libretro.so", "dolphin_libretro.so", "pcsx_rearmed_libretro.so"] {
            let dir = super::core_save_directory(std::path::Path::new(core), std::path::Path::new("/media/EASYROMS/My Games/saves"));
            assert_eq!(dir.to_bytes(), b"/media/EASYROMS/My Games/saves");
        }
    }

    #[test]
    fn a_core_stuck_in_an_error_loop_writes_at_most_its_limit() {
        let written = AtomicUsize::new(0);
        let line = "GBA: Illegal opcode: 0000ea00\n".len();
        let mut logged = 0;
        let mut told = 0;
        // 2.3 GB of it, as Boktai wrote: counted, not written.
        for _ in 0..(2_300_000_000usize / line) {
            match core_log_turn(&written, line, CORE_LOG_MOST) {
                CoreLog::Write => logged += line,
                CoreLog::LimitReached => {
                    logged += line;
                    told += 1;
                }
                CoreLog::Drop => {}
            }
        }
        assert!((CORE_LOG_MOST..CORE_LOG_MOST + line).contains(&logged), "the limit, and at most the line that reached it: {logged}");
        assert_eq!(told, 1, "said once");
        assert_eq!(core_log_turn(&AtomicUsize::new(0), line, usize::MAX), CoreLog::Write, "POCKET_CORE_TRACE: no limit");
    }

    use super::*;

    #[test]
    fn past_the_limit_new_lines_and_errors_still_come_but_repeats_and_floods_do_not() {
        let mut t = CoreLogTail::default();
        assert!(t.lets_through("GBA: Illegal opcode\n", true));
        assert!(!t.lets_through("GBA: Illegal opcode\n", true), "a repeat");
        assert!(t.lets_through("FATAL: bus error at 0x1234\n", true), "the last words of a crash");
        let mut passed = 0;
        for i in 0..1_000_000 {
            passed += t.lets_through(&format!("warn {i}\n"), false) as usize;
        }
        assert!(passed > 0 && passed * 8 < CORE_LOG_EXTRA_WARN + 8, "a flood of different warnings stays within its budget: {passed}");
        assert!(t.lets_through("FATAL: after the flood\n", true), "errors have their own room");
    }

    /// What a core reads of the touch screen as a pointer, a light gun and a mouse (port 0 only).
    #[test]
    fn the_touch_screen_answers_pointer_light_gun_and_mouse() {
        SHARED.with_borrow_mut(|s| s.pointer = Pointer { pressed: true, x: -1000, y: 2000, dx: 7, dy: -3 });
        unsafe {
            assert_eq!(input_state(0, DEVICE_POINTER, 0, 0), -1000);
            assert_eq!(input_state(0, DEVICE_POINTER, 0, 1), 2000);
            assert_eq!(input_state(0, DEVICE_POINTER, 0, 2), 1, "pressed");
            assert_eq!(input_state(0, DEVICE_POINTER, 1, 2), 0, "no second finger");
            assert_eq!(input_state(0, DEVICE_LIGHTGUN, 0, 13), -1000);
            assert_eq!(input_state(0, DEVICE_LIGHTGUN, 0, 2), 1, "trigger");
            assert_eq!(input_state(0, DEVICE_LIGHTGUN, 0, 15), 0, "on the screen");
            assert_eq!(input_state(0, DEVICE_MOUSE, 0, 0), 7);
            assert_eq!(input_state(0, DEVICE_MOUSE, 0, 2), 1, "left button");
            assert_eq!(input_state(1, DEVICE_POINTER, 0, 0), 0, "port 1 has no touch screen");
        }
        SHARED.with_borrow_mut(|s| s.pointer = Pointer { pressed: false, x: -1000, y: 2000, dx: 0, dy: 0 });
        unsafe {
            assert_eq!(input_state(0, DEVICE_POINTER, 0, 2), 0);
            assert_eq!(input_state(0, DEVICE_LIGHTGUN, 0, 15), 1, "off the screen when not touched");
        }
        SHARED.with_borrow_mut(|s| s.pointer = Pointer::default());
    }
}

/// The resume tests' stub core (`resume_tests::STUB`), built with `defines` into `dir` as `name` (one copy per test: a core's
/// globals are per file), for tests elsewhere that need a real core's state load (`romm_states`). Its state holds its
/// battery save and moves on with every frame; it loads only a state of its own size, as Gambatte does.
#[cfg(test)]
pub(crate) fn build_stub_core(dir: &Path, name: &str, defines: &[&str]) -> PathBuf {
    std::fs::write(dir.join("stub.c"), resume_tests::STUB).unwrap();
    let core = dir.join(name);
    let out = std::process::Command::new("cc")
        .args(["-shared", "-fPIC"])
        .args(defines)
        .arg("-o")
        .arg(&core)
        .arg(dir.join("stub.c"))
        .output()
        .expect("the stub core needs a C compiler (cc)");
    assert!(out.status.success(), "cc: {}", String::from_utf8_lossy(&out.stderr));
    core
}

/// A start's Continue from the Auto at `auto`, as the players ask for it. What the session wrote or moved stays.
#[cfg(test)]
pub(crate) fn resume_at(core: &mut Core, auto: &Path) -> Resume {
    let base = PathBuf::from(auto.to_str().unwrap().strip_suffix(".pstate.auto.z").expect("an Auto's name"));
    let mut session = crate::moments::open(&base, base.parent().unwrap(), crate::moments::Rotates::No).begin(std::time::Duration::ZERO);
    let boot = crate::resume_gate::Loaded::new(session.epochs());
    core.resume(&mut session, &boot)
}

/// `Core::load` resets `hw_render`'s globals: tests that load a core hold this.
#[cfg(test)]
pub(crate) fn core_test_globals() -> std::sync::MutexGuard<'static, ()> {
    crate::hw_render::TEST_GLOBALS.lock().unwrap_or_else(|e| e.into_inner())
}

#[cfg(test)]
mod resume_tests {
    //! Instant resume against the battery save, with a stub core built from C here: its battery save
    //! (SRAM) is part of its save state, as in most real cores, and `retro_run` moves the "game" on.
    use super::*;
    use crate::frozen_phone::{kept, Aside};
    use crate::moments::{self, Packed, Rotates, Session};
    use crate::resume_gate::{Loaded, MomentSaved};
    use crate::testutil::TestDir;
    use std::sync::Arc;
    use std::time::{Duration, SystemTime};

    pub(super) const STUB: &str = r#"
#include <stdbool.h>
#include <stddef.h>
#include <string.h>
#include <stdio.h>
struct info { const char *name, *version, *exts; bool need_fullpath, block_extract; };
struct av { unsigned bw, bh, mw, mh; float aspect; double fps, rate; };
/* The battery save's size: 64 unless built with -DSRAM_SIZE=n (32768: mGBA's GBA flash save). */
#ifndef SRAM_SIZE
#define SRAM_SIZE 64
#endif
static unsigned char sram[SRAM_SIZE];
static unsigned char pos[16];
/* The cartridge clock: none unless built with -DRTC_SIZE=n; -DRTC_PTR with size 0 hands out a pointer of size 0 (as
   mGBA does for a GBA game). */
#ifndef RTC_SIZE
#define RTC_SIZE 0
#endif
static unsigned char rtc[RTC_SIZE + 1];
void retro_set_environment(void *f) {}
void retro_set_video_refresh(void *f) {}
void retro_set_audio_sample(void *f) {}
void retro_set_audio_sample_batch(void *f) {}
void retro_set_input_poll(void *f) {}
void retro_set_input_state(void *f) {}
void retro_init(void) { memset(sram, 0, sizeof sram); memset(pos, 0, sizeof pos); }
void retro_deinit(void) {}
void retro_get_system_info(struct info *i) {
    memset(i, 0, sizeof *i); i->name = "stub"; i->need_fullpath = true;
#ifdef LIB_NAME
    i->name = LIB_NAME;
#endif
#ifdef CONTENT_EXTENSIONS
    i->exts = CONTENT_EXTENSIONS;
    i->need_fullpath = CONTENT_NEED_PATH;
    i->block_extract = CONTENT_BLOCK_EXTRACT;
#else
    i->exts = "gb";
#endif
}
void retro_get_system_av_info(struct av *a) { memset(a, 0, sizeof *a); a->bw = a->mw = 160; a->bh = a->mh = 144; a->fps = 60; a->rate = 48000; }
struct game_info { const char *path; const void *data; size_t size; const char *meta; };
bool retro_load_game(const struct game_info *g) {
#if defined(CONTENT_EXTENSIONS) && CONTENT_NEED_PATH
    if (!g || g->data || g->size) return false;
    FILE *f = fopen(g->path, "rb");
    if (!f) return false;
    int first = fgetc(f);
    fclose(f);
    return first != EOF;
#else
    return true;
#endif
}
void retro_unload_game(void) {}
void retro_reset(void) {
    memset(pos, 0, sizeof pos);
#ifdef RESET_RTC
    memset(rtc, 0, sizeof rtc); /* ROCKNIX Gambatte loses its cartridge-clock base on reset. */
#endif
}
void retro_run(void) { pos[0]++; }
void *retro_get_memory_data(unsigned id) {
    if (id == 0) return sram;
#if RTC_SIZE > 0 || defined(RTC_PTR)
    if (id == 1) return rtc;
#endif
    return NULL;
}
size_t retro_get_memory_size(unsigned id) { return id == 0 ? sizeof sram : id == 1 ? RTC_SIZE : 0; }
#ifdef MOVING_SIZE
static size_t reported = 3 << 20;
void stub_smaller_state(void) { reported = 2 << 20; }
#else
/* -DEXTRA_STATE=n: another build of the same core whose state has n more bytes (a browser build's Game Boy core). */
#ifndef EXTRA_STATE
#define EXTRA_STATE 0
#endif
static size_t reported = sizeof sram + sizeof pos + EXTRA_STATE;
#endif
size_t retro_serialize_size(void) { return reported; }
bool retro_serialize(void *d, size_t n) {
    if (n < reported) return false;
    memset(d, 0, n);
    memcpy(d, sram, sizeof sram); memcpy((char *)d + sizeof sram, pos, sizeof pos); return true;
}
bool retro_unserialize(const void *d, size_t n) {
    if (n != reported) return false;
    /* A state marked 0xEE in pos[1]: the battery save is restored, then the core gives up. */
    memcpy(sram, d, sizeof sram);
    if (((const unsigned char *)d)[sizeof sram + 1] == 0xEE) return false;
    memcpy(pos, (const char *)d + sizeof sram, sizeof pos); return true;
}
"#;

    /// `Core::load` resets `hw_render`'s globals, which its own test checks.
    fn globals() -> std::sync::MutexGuard<'static, ()> {
        crate::hw_render::TEST_GLOBALS.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// One game in its own folder, with its own copy of the stub core (a core's globals are per file).
    struct Game {
        dir: crate::testutil::TestDir,
        core: PathBuf,
        rom: PathBuf,
        state: PathBuf,
        save_ext: &'static str,
        /// The run of the game that `start` began.
        session: std::cell::RefCell<Option<Session>>,
    }

    impl Game {
        fn new(name: &str, save_ext: &'static str) -> Game {
            Game::built(name, save_ext, &[])
        }

        /// With the stub core built with `defines` (`-DRTC_SIZE=8`: a cartridge clock).
        fn built(name: &str, save_ext: &'static str, defines: &[&str]) -> Game {
            let dir = TestDir::new(&format!("resume-{name}"));
            std::fs::write(dir.join("stub.c"), STUB).unwrap();
            let core = dir.join("stub_libretro.so");
            let out = std::process::Command::new("cc")
                .args(["-shared", "-fPIC"])
                .args(defines)
                .arg("-o")
                .arg(&core)
                .arg(dir.join("stub.c"))
                .output()
                .expect("the resume tests build a stub core and need a C compiler (cc)");
            assert!(out.status.success(), "cc: {}", String::from_utf8_lossy(&out.stderr));
            let rom = dir.join("Game.gb");
            let state = crate::slots::auto_path(&dir.join("Game"));
            Game { dir, core, rom, state, save_ext, session: Default::default() }
        }

        fn base(&self) -> PathBuf {
            self.dir.join("Game")
        }

        /// pocket-core's start: load the core and the game, read the battery save, resume.
        fn start(&self) -> (Core, Resume) {
            let mut core = Core::load(&self.core, &self.rom, &self.dir, &self.dir, &[]).unwrap();
            core.use_save_extension(self.save_ext);
            let r = self.resume(&mut core);
            (core, r)
        }

        fn open(&self) -> Session {
            self.session.take();
            let mut session = moments::open(&self.base(), &self.dir, Rotates::No).begin(Duration::ZERO);
            session.arrive();
            session
        }

        /// `core` goes on from the moment on the card. The run before is over, however it ended.
        fn resume(&self, core: &mut Core) -> Resume {
            let mut session = self.open();
            let boot = Loaded::new(session.epochs());
            let r = core.resume(&mut session, &boot);
            session.settled_behind();
            self.session.replace(Some(session));
            r
        }

        /// The session's Continue, as an exit or a sleep writes it. Under a raw name: what players before 0.2.1 did.
        fn save_moment(&self, core: &Core, battery_unsaved: bool) {
            let state = core.save_state().unwrap();
            if crate::state_file::legacy_path(&self.state).is_none() {
                std::fs::write(&self.state, &state).unwrap();
                crate::slots::auto_written(&self.state);
                return;
            }
            let mut session = self.session.take().unwrap_or_else(|| self.open());
            let boot = Loaded::new(session.epochs());
            let attempt = session.attempt(&boot).unwrap();
            let done = session.save(attempt, &boot, Packed::new(&state, None).unwrap().battery_unsaved(battery_unsaved));
            assert_eq!(done.saved(), MomentSaved::Written, "{done:?}");
            self.session.replace(Some(session));
        }

        /// pocket-core's clean exit: battery save, then the auto-resume state.
        fn quit(&self, mut core: Core) {
            core.write_sram().unwrap();
            self.save_moment(&core, false);
            self.session.take();
        }

        /// pocket-core's quit without saving (`App::exit_without_saving`): battery save, no new auto-resume state.
        fn quit_without_saving(&self, mut core: Core) {
            core.write_sram().unwrap();
            self.session.take().unwrap().park_for_load();
        }

        /// Where this start's moment went that it doesn't go on from.
        fn aside(&self) -> Option<Aside> {
            self.session.borrow().as_ref().and_then(Session::put_aside)
        }

        /// Whether one of the kept moments is exactly `bytes`.
        fn keeps(&self, bytes: &[u8]) -> bool {
            kept(&self.base()).iter().any(|p| std::fs::read(p).unwrap() == bytes)
        }

        fn taken(&self) -> PathBuf {
            crate::slots::taken_auto_path(&self.state)
        }

        fn retry(&self) -> PathBuf {
            crate::slots::retry_auto_path(&self.state)
        }

        fn battery_save(&self) -> PathBuf {
            self.dir.join(format!("Game.{}", self.save_ext))
        }

        /// The battery save on disk.
        fn saved(&self) -> String {
            String::from_utf8_lossy(&std::fs::read(self.battery_save()).unwrap()[..6]).into_owned()
        }
    }


    /// Android device check 01.12.2026: a GBA file of zeros gave a white picture forever on arqGBA and "couldn't start"
    /// on mGBA. arqGBA (the stub under its name and its older one, armGBA, which starts anything) now refuses a blank file the same way, by path and
    /// by bytes; anything with content loads, and another core still gets every file.
    #[test]
    fn armgba_refuses_a_file_that_is_no_game_as_mgba_does() {
        let _g = globals();
        let mut gba = vec![0u8; 0x400];
        gba[3] = 0xEA;
        let mut gb = vec![0u8; 0x400];
        gb[0x104..0x108].copy_from_slice(&[0xCE, 0xED, 0x66, 0x66]);
        for (id, name, need_path) in [("arqgba_path", "arqGBA", 1), ("arqgba_bytes", "arqGBA", 0),
                                      ("armgba_path", "armGBA", 1), ("armgba_bytes", "armGBA", 0)] {
            let flags = [format!("-DLIB_NAME=\"{name}\""), "-DCONTENT_EXTENSIONS=\"gba|gb|gbc|gba2|gb2|duck\"".to_string(),
                format!("-DCONTENT_NEED_PATH={need_path}"), "-DCONTENT_BLOCK_EXTRACT=0".to_string()];
            let g = Game::built(id, "srm", &flags.each_ref().map(String::as_str));
            for (file, bytes, starts) in [("Zeros.gba", vec![0u8; 0x8000], false), ("Empty.gba", Vec::new(), false),
                                          ("ZEROS.GB", vec![0u8; 0x8000], false), ("Erased.gbc", vec![0xFFu8; 0x8000], false),
                                          ("Link.gba2", b"Game A.gba\nGame B.gba\n".to_vec(), true), ("Cart.duck", vec![1u8; 0x8000], true),
                                          ("Game.gba", gba.clone(), true), ("Game.gb", gb.clone(), true), ("Xploder.gb", vec![7u8; 0x8000], true)] {
                let rom = g.dir.join(file);
                std::fs::write(&rom, &bytes).unwrap();
                match Core::load(&g.core, &rom, &g.dir, &g.dir, &[]) {
                    Ok(core) => { assert!(starts, "{id}: {name} must not start {file}"); assert_eq!(core.name, name); }
                    Err(e) => { assert!(!starts, "{id}: {file} is a game: {e}"); assert!(e.contains(&format!("{name} could not load")), "{e}"); }
                }
            }
        }
        // Not arqGBA: the check is its own, every other core decides for itself.
        let g = Game::built("other_core", "srm", &["-DCONTENT_EXTENSIONS=\"gba\"", "-DCONTENT_NEED_PATH=0", "-DCONTENT_BLOCK_EXTRACT=0"]);
        let rom = g.dir.join("Zeros.gba");
        std::fs::write(&rom, vec![0u8; 0x8000]).unwrap();
        assert!(Core::load(&g.core, &rom, &g.dir, &g.dir, &[]).is_ok());
    }

    #[test]
    fn archive_delivery_follows_the_core_system_info() {
        use ArchiveDelivery::*;
        #[derive(Clone, Copy)]
        enum ArchiveDelivery {
            Staged,
            RomBytes,
            ArchivePath,
            ArchiveBytes,
        }

        let _lock = globals();
        let profiles = [
            // The system list and alternate cores, with the system info from the shipped libraries.
            ("armgba", "gba", "gba|bin|gb|gbc|gb2|gba2|duck|md0|md1|md2|md20s|md25s", 0, 0, RomBytes),
            ("beetle_ngp", "ngp", "ngp|ngc|ngpc|npc", 1, 0, Staged),
            ("beetle_pce_fast", "pce", "pce|cue|ccd|chd|toc|m3u", 1, 0, Staged),
            ("beetle_supergrafx", "sgx", "pce|sgx|cue|ccd|chd|toc|m3u", 1, 0, Staged),
            ("beetle_vb", "vb", "vb|vboy|bin", 0, 0, RomBytes),
            ("beetle_wswan", "ws", "ws|wsc|pc2", 0, 0, RomBytes),
            ("bsnes", "sfc", "smc|sfc|gb|gbc|bs", 1, 0, Staged),
            ("bsnes_hd_beta", "sfc", "smc|sfc|gb|gbc|bs", 1, 0, Staged),
            ("clownmdemu", "md", "bin|md|gen|cue|iso|chd", 1, 0, Staged),
            ("dosbox_pure", "exe", "zip|dosz|exe|com|bat|iso|chd|cue|ins|img|ima|vhd|jrc|m3u|m3u8|conf|/", 1, 1, ArchivePath),
            ("dsperate", "nds", "nds|zip", 1, 1, ArchivePath),
            ("fake08", "p8", "p8|png", 0, 0, RomBytes),
            ("fbneo", "chd", "zip|7z|cue|ccd|chd", 1, 1, ArchivePath),
            ("fceumm", "nes", "fds|nes|unf|unif", 1, 0, Staged),
            ("flycast", "chd", "chd|cdi|elf|cue|gdi|lst|bin|dat|zip|7z|m3u", 1, 1, ArchivePath),
            ("gambatte", "gb", "gb|gbc|dmg", 0, 0, RomBytes),
            ("gba_ds", "gba", "gba|zip|7z", 1, 0, Staged),
            ("gearsystem", "sms", "sms|gg|sg|mv|bin|rom", 0, 0, RomBytes),
            ("genesis_plus_gx", "md", "m3u|mdx|md|smd|gen|bin|cue|iso|chd|bms|sms|gg|sg|68k|sgd", 1, 0, Staged),
            ("gpsp", "gba", "gba|bin|agb|gbz|u1", 1, 0, Staged),
            ("handy", "lnx", "lnx|lyx|o", 0, 0, RomBytes),
            ("mednafen_ngp", "ngp", "ngp|ngc|ngpc|npc", 1, 0, Staged),
            ("mednafen_pce_fast", "pce", "pce|cue|ccd|chd|toc|m3u", 1, 0, Staged),
            ("mednafen_supergrafx", "sgx", "pce|sgx|cue|ccd|chd", 1, 0, Staged),
            ("mednafen_vb", "vb", "vb|vboy|bin", 0, 0, RomBytes),
            ("mednafen_wswan", "ws", "ws|wsc|pc2", 0, 0, RomBytes),
            ("melondsds", "nds", "nds|ids|dsi", 0, 0, RomBytes),
            ("mgba", "gba", "gba|gb|gbc|sgb", 0, 0, RomBytes),
            ("mupen64plus_next", "z64", "n64|v64|z64|bin|u1", 0, 0, RomBytes),
            ("nestopia", "nes", "nes|fds|unf|unif|nsf", 0, 0, RomBytes),
            ("pcsx_rearmed", "pbp", "bin|cue|img|mdf|pbp|toc|cbn|m3u|chd|iso|exe", 1, 0, Staged),
            ("picodrive", "32x", "bin|gen|smd|md|32x|cue|iso|chd|m3u|sms|gg|sg|sc|68k|sgd|pco|vgm|vgz", 1, 0, Staged),
            ("pokemini", "min", "min", 0, 0, RomBytes),
            ("ppsspp", "cso", "elf|iso|cso|prx|pbp|chd", 1, 0, Staged),
            ("prosystem", "a78", "a78|bin|cdf", 0, 0, RomBytes),
            ("race", "ngp", "ngp|ngc|ngpc|npc", 1, 0, Staged),
            ("scummvm", "scummvm", "scummvm", 1, 0, Staged),
            ("snes9x", "sfc", "smc|sfc|swc|fig|bs|st", 0, 0, RomBytes),
            ("stella", "a26", "a26|bin", 0, 0, RomBytes),
            ("stella2014", "a26", "a26|bin|mvc", 0, 0, RomBytes),
            ("tic80", "tic", "tic|png", 0, 0, RomBytes),
            ("yabause", "chd", "cue|iso|mds|ccd|zip|chd|m3u", 1, 1, ArchivePath),
            ("yabasanshiro", "chd", "cue|iso|mds|ccd|chd", 1, 1, ArchivePath),
            ("zip_only", "gba", "gba|zip", 1, 0, ArchivePath),
            ("block_in_memory", "gba", "gba", 0, 1, ArchiveBytes),
        ];
        for (id, ext, extensions, need_path, block_extract, delivery) in profiles {
            let flags = [
                format!("-DCONTENT_EXTENSIONS=\"{extensions}\""),
                format!("-DCONTENT_NEED_PATH={need_path}"),
                format!("-DCONTENT_BLOCK_EXTRACT={block_extract}"),
            ];
            let g = Game::built(id, "srm", &flags.each_ref().map(String::as_str));
            let core_path = g.dir.join(format!("{id}_libretro.so"));
            std::fs::rename(&g.core, &core_path).unwrap();
            let check = |rom: &Path, member: &str, payload: &[u8], delivery| {
                let original = std::fs::read(rom).unwrap();
                let core = Core::load(&core_path, rom, &g.dir, &g.dir, &[])
                    .unwrap_or_else(|error| panic!("{id} for {}: {error}", rom.display()));
                let path = PathBuf::from(core._game_path.to_str().unwrap());
                match delivery {
                    Staged => {
                        assert_ne!(path, g.dir.join(member), "{id}: a private path for the ROM");
                        assert_eq!(path.file_name().unwrap(), member, "{id}: the file-based core opens the member");
                        assert!(core._game_data.is_empty(), "{id}: path only");
                        assert_eq!(std::fs::read(&path).unwrap(), payload, "{id}: unpacked ROM bytes");
                        #[cfg(unix)]
                        {
                            use std::os::unix::fs::PermissionsExt;
                            let mode = std::fs::metadata(path.parent().unwrap()).unwrap().permissions().mode() & 0o777;
                            assert_eq!(mode, 0o700, "{id}: staged directory must be 0700");
                        }
                    }
                    RomBytes => {
                        assert_eq!(path, g.dir.join(member), "{id}: the path describes the member");
                        assert_eq!(core._game_data, payload, "{id}: unpacked ROM bytes");
                    }
                    ArchivePath => {
                        assert_eq!(path, rom, "{id}: original archive path");
                        assert!(core._game_data.is_empty(), "{id}: path only");
                    }
                    ArchiveBytes => {
                        assert_eq!(path, rom, "{id}: original archive path");
                        assert_eq!(core._game_data, original, "{id}: original archive bytes");
                    }
                }
                assert_eq!(core.sram_path, rom.with_extension("srm"), "{id}: saves use the original archive name");
                drop(core);
                if matches!(delivery, Staged) {
                    assert!(!path.exists(), "{id}: staged ROM removed on unload");
                }
                assert_eq!(std::fs::read(rom).unwrap(), original, "{id}: original archive unchanged");
            };

            let rom = g.dir.join("Archive title.ZIP");
            let member = format!("Game.{ext}");
            let output = std::process::Command::new("python3").args(["-I", "-c", r#"
import sys, zipfile
with zipfile.ZipFile(sys.argv[1], 'w', zipfile.ZIP_DEFLATED) as z:
    z.writestr('readme.txt', 'Test archive')
    z.writestr(sys.argv[2], b'Synthetic cartridge')
"#]).arg(&rom).arg(&member).output().expect("python3 to make a test archive");
            assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
            check(&rom, &member, b"Synthetic cartridge", delivery);

            // gpSP, gba_ds and a core that supports ZIP alone still need .7z unpacked. The two
            // cores below either advertise .7z or explicitly require the original file.
            if matches!(id, "gpsp" | "zip_only" | "flycast" | "dsperate" | "gba_ds") {
                let archive = g.dir.join("Other archive.7z");
                std::fs::write(&archive, include_bytes!("../testdata/7z/game.7z")).unwrap();
                let (name, payload) = crate::archive::extract_rom(&archive, &["gba"]).unwrap();
                let expected = if matches!(id, "gpsp" | "zip_only" | "gba_ds") { Staged } else { ArchivePath };
                check(&archive, &name, &payload, expected);
            }
        }
    }

    /// `gba_ds` builds static libmgba without libzip/minizip while still advertising `zip|7z` and
    /// `need_fullpath=true`. Both `.zip` and `.7z` must unpack through the frontend into private `0700`
    /// fullpath staging and keep the exact same `.srm` save stem as an unpacked `.gba` ROM.
    #[test]
    fn gba_ds_unpacks_zip_and_7z_into_private_fullpath_staging_with_identical_save_stem() {
        let _lock = globals();
        let flags = [
            "-DCONTENT_EXTENSIONS=\"gba|zip|7z\"",
            "-DCONTENT_NEED_PATH=1",
            "-DCONTENT_BLOCK_EXTRACT=0",
        ];
        let g = Game::built("gba-ds-archives", "srm", &flags);
        let core_path = g.dir.join("libgba_ds_libretro.so");
        std::fs::rename(&g.core, &core_path).unwrap();

        let payload = b"Synthetic GBA cartridge payload";
        let raw_rom = g.dir.join("Golden Sun.gba");
        std::fs::write(&raw_rom, payload).unwrap();
        let raw_core = Core::load(&core_path, &raw_rom, &g.dir, &g.dir, &[]).unwrap();
        let raw_sram = raw_core.sram_path.clone();
        assert_eq!(PathBuf::from(raw_core._game_path.to_str().unwrap()), raw_rom);
        assert!(raw_core._game_data.is_empty());
        drop(raw_core);

        let zip_rom = g.dir.join("Golden Sun.zip");
        std::fs::write(&zip_rom, crate::archive::tests::zip_of(&[("readme.txt", b"notes"), ("Golden Sun.gba", payload)])).unwrap();
        let zip_core = Core::load(&core_path, &zip_rom, &g.dir, &g.dir, &[]).unwrap();
        let staged_zip = PathBuf::from(zip_core._game_path.to_str().unwrap());
        assert_ne!(staged_zip, zip_rom, "gba_ds must not receive the raw .zip file");
        assert_eq!(staged_zip.file_name().unwrap(), "Golden Sun.gba");
        assert!(zip_core._game_data.is_empty(), "need_fullpath core receives a staged path");
        assert_eq!(std::fs::read(&staged_zip).unwrap(), payload);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(staged_zip.parent().unwrap()).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o700, "staged directory must be private 0700");
        }
        assert_eq!(zip_core.sram_path, raw_sram, "zipped GBA ROM must share the unpacked .gba save stem");
        drop(zip_core);
        assert!(!staged_zip.exists(), "staged file must be cleaned up on unload");

        let sz_rom = g.dir.join("Golden Sun.7z");
        std::fs::write(&sz_rom, include_bytes!("../testdata/7z/game.7z")).unwrap();
        let (sz_member, sz_payload) = crate::archive::extract_rom(&sz_rom, &["gba"]).unwrap();
        let sz_core = Core::load(&core_path, &sz_rom, &g.dir, &g.dir, &[]).unwrap();
        let staged_sz = PathBuf::from(sz_core._game_path.to_str().unwrap());
        assert_ne!(staged_sz, sz_rom, "gba_ds must stage .7z through the bounded Rust extractor");
        assert_eq!(staged_sz.file_name().unwrap(), sz_member.as_str());
        assert!(sz_core._game_data.is_empty());
        assert_eq!(std::fs::read(&staged_sz).unwrap(), sz_payload);
        assert_eq!(sz_core.sram_path, raw_sram, "7z GBA ROM must share the unpacked .gba save stem");
        drop(sz_core);
        assert!(!staged_sz.exists(), "staged 7z file must be cleaned up on unload");
    }

    /// Moves a file's time `secs` into the past (the time that passes between sessions).
    fn age(path: &Path, secs: u64) {
        let f = std::fs::File::options().write(true).open(path).unwrap();
        f.set_modified(SystemTime::now() - Duration::from_secs(secs)).unwrap();
    }

    fn set_sram(core: &mut Core, data: &[u8]) {
        core.memory(MEMORY_SAVE_RAM).unwrap()[..data.len()].copy_from_slice(data);
    }

    /// The battery save the game sees.
    fn sram(core: &mut Core) -> String {
        String::from_utf8_lossy(&core.memory(MEMORY_SAVE_RAM).unwrap()[..6]).into_owned()
    }

    /// How far the stub game has run (frames since boot or the loaded state).
    fn position(core: &Core) -> u8 {
        core.save_state().unwrap()[64]
    }

    fn play(core: &Core, frames: u32) {
        for _ in 0..frames {
            core.run(0);
        }
    }

    /// Session 1 ends normally a minute ago: battery save A, and a resume state 5 frames in with A in it.
    fn first_session(g: &Game) {
        let (mut core, r) = g.start();
        assert_eq!(r, Resume::NoState);
        set_sram(&mut core, b"SAVE-A");
        play(&core, 5);
        g.quit(core);
        age(&g.state, 60);
        age(&g.battery_save(), 60);
    }

    #[test]
    fn an_upgrade_resumes_raw_auto_without_a_migration_write() {
        let _l = globals();
        let mut g = Game::new("legacy-upgrade", "srm");
        let compressed = g.state.clone();
        g.state = crate::state_file::legacy_path(&compressed).unwrap();
        first_session(&g);
        let raw = std::fs::read(&g.state).unwrap();
        g.state = compressed;
        let (mut core, resumed) = g.start();
        assert_eq!((resumed, position(&core)), (Resume::Resumed, 5));
        assert_eq!(sram(&mut core), "SAVE-A");
        let old = crate::state_file::legacy_path(&g.state).unwrap();
        assert_eq!(std::fs::read(crate::slots::taken_auto_path(&old)).unwrap(), raw);
        assert_eq!(g.session.borrow().as_ref().unwrap().origin(), Some(crate::slots::taken_auto_path(&old)), "what Earlier copies as the session start");
        assert!(!g.taken().exists(), "raw upgrade did no conversion write");
        g.quit(core);
        assert!(!old.exists() && !crate::slots::taken_auto_path(&old).exists());
        assert_eq!(g.start().1, Resume::Resumed);
    }

    #[test]
    fn android_preserves_the_rejected_legacy_moment_when_a_compressed_crash_point_exists() {
        let _l = globals();
        let g = Game::new("android-downgrade-rejected", "srm");
        first_session(&g);
        // An upgraded session crashes; a downgraded player then writes a different, newer raw Auto.
        drop(g.start().0);
        let old = crate::state_file::legacy_path(&g.state).unwrap();
        let mut older = Core::load(&g.core, &g.rom, &g.dir, &g.dir, &[]).unwrap();
        older.use_save_extension(g.save_ext);
        play(&older, 23);
        let legacy = older.save_state().unwrap();
        std::fs::write(&old, &legacy).unwrap();
        std::fs::write(crate::slots::preview_path(&g.state), b"old preview").unwrap();
        std::fs::write(crate::slots::preview_path(&old), b"legacy preview").unwrap();
        drop(older);
        // A newer in-game save must win, while the rejected moment remains available in Load.
        put_battery_save(&g, b"SAVE-C", 0);
        let (mut core, resumed) = g.start();
        assert_eq!(resumed, Resume::SaveIsNewer);
        assert_eq!(sram(&mut core), "SAVE-C");
        let base = g.dir.join("Game");
        let notice = crate::frozen_phone::after_resume(&base, resumed, g.aside());
        assert!(notice.iter().any(|s| s.contains("slot 1")));
        assert_eq!(std::fs::read(crate::slots::state_path(&base, 0)).unwrap(), legacy,
            "Load must retain the actual rejected moment, not an older crash point");
        assert_eq!(std::fs::read(crate::slots::preview_path(&crate::slots::state_path(&base, 0))).unwrap(), b"legacy preview",
            "the retained moment keeps its own picture");
        g.quit(core);
        let loaded = g.start().0;
        loaded.load_state(&crate::state_file::read(&crate::slots::state_path(&base, 0)).unwrap()).unwrap();
        assert_eq!(position(&loaded), 23, "the rejected moment survives the next automatic save");
    }

    #[test]
    fn android_keeps_the_legacy_state_the_core_refused_instead_of_an_older_compressed_retry() {
        let _l = globals();
        let g = Game::new("android-legacy-refused", "srm");
        first_session(&g);
        std::fs::rename(&g.state, g.retry()).unwrap();
        let old = crate::state_file::legacy_path(&g.state).unwrap();
        let older = Core::load(&g.core, &g.rom, &g.dir, &g.dir, &[]).unwrap();
        play(&older, 23);
        let mut rejected = older.save_state().unwrap();
        rejected[65] = 0xEE; // The stub refuses this state after touching battery memory.
        std::fs::write(&old, &rejected).unwrap();
        drop(older);
        let (core, resumed) = g.start();
        assert_eq!(resumed, Resume::Failed);
        let base = g.dir.join("Game");
        let note = crate::frozen_phone::after_resume(&base, resumed, g.aside());
        assert!(note.iter().any(|s| s.contains("slot 1")));
        g.quit(core);
        assert_eq!(std::fs::read(crate::slots::state_path(&base, 0)).unwrap(), rejected,
            "a subsequent Auto must not delete the actual refused legacy moment");
    }

    #[test]
    fn a_downgrade_uses_battery_and_cannot_overwrite_the_compressed_quit_moment() {
        let _l = globals();
        let g = Game::new("downgrade", "srm");
        first_session(&g);
        let kept = std::fs::read(&g.state).unwrap();
        let old = crate::state_file::legacy_path(&g.state).unwrap();
        // Exactly the paths 0.1.14/0.2.0 use: no new-format reader is involved in this old launch or quit.
        let mut older = Core::load(&g.core, &g.rom, &g.dir, &g.dir, &[]).unwrap();
        older.use_save_extension(g.save_ext);
        assert!(!old.exists() && !crate::slots::taken_auto_path(&old).exists());
        assert_eq!(sram(&mut older), "SAVE-A");
        assert_eq!(position(&older), 0);
        set_sram(&mut older, b"SAVE-B");
        play(&older, 23);
        older.write_sram().unwrap();
        std::fs::write(&old, older.save_state().unwrap()).unwrap();
        crate::slots::auto_written(&old);
        drop(older);
        assert_eq!(std::fs::read(&g.state).unwrap(), kept, "legacy quit leaves the compressed moment byte-for-byte");
        let (mut core, resumed) = g.start();
        assert_eq!((resumed, position(&core)), (Resume::Resumed, 23), "upgrade also reads the newer legacy quit");
        assert_eq!(sram(&mut core), "SAVE-B");
        assert!(g.keeps(&kept), "the older compressed one stays, for Load only");
        g.quit(core);
        assert!(!old.exists() && !crate::slots::taken_auto_path(&old).exists());
        assert_eq!(g.start().1, Resume::Resumed);
    }

    /// A downgraded player's raw quit, newer than the compressed one an upgrade left: its quit (session 1), an old
    /// player's start from the battery save and its quit 23 frames in (session 2). Both Auto files are on disk.
    fn downgraded_quit(g: &Game) -> PathBuf {
        first_session(g);
        let old = crate::state_file::legacy_path(&g.state).unwrap();
        let mut older = Core::load(&g.core, &g.rom, &g.dir, &g.dir, &[]).unwrap();
        older.use_save_extension(g.save_ext);
        play(&older, 23);
        older.write_sram().unwrap();
        std::fs::write(&old, older.save_state().unwrap()).unwrap();
        crate::slots::auto_written(&old);
        assert!(g.state.exists() && old.exists());
        old
    }

    #[test]
    fn after_a_downgrade_a_crash_resumes_the_newer_raw_moment_not_the_older_compressed_one() {
        let _l = globals();
        let g = Game::new("downgrade-crash", "srm");
        downgraded_quit(&g);
        let (core, resumed) = g.start();
        assert_eq!((resumed, position(&core)), (Resume::Resumed, 23));
        drop(core); // the session ends without a quit (a crash, a dead battery)
        let (core, resumed) = g.start();
        assert_eq!((resumed, position(&core)), (Resume::ResumedAgain, 23), "the moment the crashed session started from");
    }

    #[test]
    fn after_a_downgrade_quit_without_saving_does_not_bring_back_the_older_compressed_moment() {
        let _l = globals();
        let g = Game::new("downgrade-nosave", "srm");
        downgraded_quit(&g);
        let (core, resumed) = g.start();
        assert_eq!((resumed, position(&core)), (Resume::Resumed, 23));
        g.quit_without_saving(core);
        assert_eq!(g.start().1, Resume::NoState, "the next start is as if no moment had been kept");
        let set = crate::states::StateSet::pocket_core(&g.dir.join("Game"));
        assert!(set.path(crate::states::Target::Auto).is_some(), "both moments stay for Load");
    }

    #[test]
    fn corrupt_compressed_auto_starts_from_battery_without_calling_unserialize() {
        let _l = globals();
        let g = Game::new("compressed-corrupt", "srm");
        first_session(&g);
        let mut corrupt = std::fs::read(&g.state).unwrap();
        corrupt[0] ^= 0x80;
        std::fs::write(&g.state, &corrupt).unwrap();
        let (mut core, resumed) = g.start();
        assert_eq!(resumed, Resume::Failed);
        assert_eq!((position(&core), sram(&mut core).as_str()), (0, "SAVE-A"));
        assert!(g.keeps(&corrupt), "damaged input stays available for recovery");
        core.write_sram().unwrap();
        assert_eq!(g.saved(), "SAVE-A");
        assert_eq!(g.start().1, Resume::NoState, "no repeated damaged-state boot");
    }

    /// The battery save on disk replaced by `text` (padded to the stub's 64 bytes), its time `secs` in the past.
    fn put_battery_save(g: &Game, text: &[u8], secs: u64) {
        let mut bytes = text.to_vec();
        bytes.resize(64, 0);
        std::fs::write(g.battery_save(), bytes).unwrap();
        age(&g.battery_save(), secs);
    }

    #[test]
    fn hardened_rewind_never_runs_or_flushes_a_partially_restored_game() {
        let _l = globals();
        let g = Game::new("rewind-refusal", "srm");
        put_battery_save(&g, b"SAVE-B", 10);
        let (mut core, _) = g.start();
        let mut history = crate::rewind::Rewind::new(4096, 8);
        let mut bytes = core.save_state().unwrap();
        history.push(&bytes);
        bytes[..6].copy_from_slice(b"SAVE-A");
        bytes[65] = 0xee;
        history.push(&bytes);
        history.push(&bytes);
        let before = position(&core);
        let frame = core.rewind_frame(&mut history);
        assert!(frame.is_none() && history.is_empty());
        core.run(0);
        assert_eq!(position(&core), before);
        assert_eq!(sram(&mut core), "SAVE-A", "the native reader changed SRAM before refusing");
        assert!(!core.write_sram_in_background());
        assert!(core.write_sram().is_err());
        drop(core);
        assert_eq!(g.saved(), "SAVE-B");
    }

    #[test]
    fn a_state_the_core_gives_up_on_halfway_does_not_bring_back_its_battery_save() {
        // A: the core restored the state's battery save (A) and then refused the rest. The newer one on disk
        // (B) must stay, on disk and in the game.
        let _l = globals();
        let g = Game::new("late-refusal", "srm");
        first_session(&g);
        let mut state = crate::state_file::read(&g.state).unwrap();
        state[64 + 1] = 0xEE;
        crate::state_file::lay_out(&g.state, &state).unwrap();
        age(&g.state, 60);
        put_battery_save(&g, b"SAVE-B", 10);
        let (mut core, r) = g.start();
        assert_eq!(r, Resume::Failed);
        assert_eq!((position(&core), sram(&mut core).as_str()), (0, "SAVE-B"), "a fresh start with the save on disk");
        core.write_sram().unwrap();
        assert_eq!(g.saved(), "SAVE-B", "the battery save on disk is not rolled back");
    }

    #[test]
    fn a_different_battery_save_wins_whatever_the_clock_says() {
        // B: a newer battery save (another device, a copy that kept its time, a clock set back) whose time is
        // not after the state's: the contents differ, so the game starts fresh with it instead of rolling it back.
        for (name, secs) in [("same-time", 60), ("older-time", 3600)] {
            let _l = globals();
            let g = Game::new(name, "srm");
            first_session(&g);
            put_battery_save(&g, b"SAVE-B", secs);
            let (mut core, r) = g.start();
            assert_eq!(r, Resume::SaveIsNewer, "{name}");
            assert_eq!((position(&core), sram(&mut core).as_str()), (0, "SAVE-B"), "{name}");
            core.write_sram().unwrap();
            assert_eq!(g.saved(), "SAVE-B", "{name}");
        }
    }

    #[test]
    fn a_longer_battery_save_differs_only_in_what_the_core_sees() {
        // Rest asked for SaveIsNewer when a save differed only past the core's length, because the next write
        // cut that part off. Writes keep it now (`on_disk`), and the core never sees it: the state resumes, and the
        // data past the core's length is still on the card after the exit.
        let _l = globals();
        let g = Game::new("longer", "srm");
        first_session(&g);
        let mut bytes = b"SAVE-A".to_vec();
        bytes.resize(64, 0);
        bytes.extend_from_slice(b"MORE SAVE DATA");
        std::fs::write(g.battery_save(), &bytes).unwrap();
        age(&g.battery_save(), 10);
        let (mut core, r) = g.start();
        assert_eq!(r, Resume::Resumed);
        set_sram(&mut core, b"SAVE-B");
        g.quit(core);
        let disk = std::fs::read(g.battery_save()).unwrap();
        assert_eq!((&disk[..6], &disk[64..]), (&b"SAVE-B"[..], &b"MORE SAVE DATA"[..]));
        // Past the core's length differs, inside it too: the save on disk wins.
        let mut bytes = b"SAVE-X".to_vec();
        bytes.resize(64, 0);
        bytes.extend_from_slice(b"OTHER DATA");
        std::fs::write(g.battery_save(), &bytes).unwrap();
        let (_core, r) = g.start();
        assert_eq!(r, Resume::SaveIsNewer);
        // Padding past the end (0x00 or 0xFF) is no difference.
        let g = Game::new("padded", "srm");
        first_session(&g);
        let mut bytes = std::fs::read(g.battery_save()).unwrap();
        bytes.extend_from_slice(&[0xff; 64]);
        std::fs::write(g.battery_save(), &bytes).unwrap();
        let (_core, r) = g.start();
        assert_eq!(r, Resume::Resumed);
    }

    /// Flycast reports a large launch state, saves a smaller machine, then reports the launch size again.
    /// Exercise the disk resume lifecycle, rather than only accepting a buffer of a different length.
    #[test]
    fn dreamcast_continue_restores_the_saved_marker_after_state_size_changes() {
        let _l = globals();
        let g = Game::built("moving-size", "srm", &["-DMOVING_SIZE"]);
        let start = || {
            let mut core = Core::load(&g.core, &g.rom, &g.dir, &g.dir, &[]).unwrap();
            core.apply_state_policy("flycast");
            core.use_save_extension(g.save_ext);
            let resume = g.resume(&mut core);
            (core, resume)
        };
        let (mut core, _) = start();
        assert_eq!(core.state_size(), Some(3 << 20));
        set_sram(&mut core, b"SAVE-A");
        play(&core, 37);
        unsafe { core.lib.get::<unsafe extern "C" fn()>(b"stub_smaller_state").unwrap()() };
        g.quit(core);
        let previous = crate::state_file::read(&g.state).unwrap();
        assert_eq!(previous.len(), 2 << 20, "the valid quit state is shorter than next launch's size");
        let (mut core, resume) = start();
        assert_eq!(core.state_size(), Some(3 << 20), "restart reports the larger launch size again");
        assert_eq!(resume, Resume::Resumed);
        assert_eq!((position(&core), sram(&mut core)), (37, "SAVE-A".into()), "Continue restores progress");
        let mut corrupt = previous.clone();
        corrupt[65] = 0xEE; // The core rejects this after reading its battery data.
        assert!(core.load_state(&corrupt).is_err());
        assert!(core.load_state(&previous[..32]).is_err(), "truncated input is rejected too");
        assert_eq!(crate::state_file::read(&g.taken()).unwrap(), previous, "failed loads cannot replace the previous Continue moment");
        drop(core);
        let (mut core, resume) = start();
        assert_eq!(resume, Resume::ResumedAgain);
        assert_eq!((position(&core), sram(&mut core)), (37, "SAVE-A".into()), "Continue still restores the last good moment");
    }

    #[test]
    fn quit_and_start_again_resumes() {
        let _l = globals();
        let g = Game::new("quit", "srm");
        first_session(&g);
        let (mut core, r) = g.start();
        assert_eq!(r, Resume::Resumed);
        assert_eq!((position(&core), sram(&mut core).as_str()), (5, "SAVE-A"));
        play(&core, 2);
        g.quit(core);
        // A battery save written after the state with the same contents (exits before this fix) still resumes.
        age(&g.state, 30);
        let (core, r) = g.start();
        assert_eq!(r, Resume::Resumed);
        assert_eq!(position(&core), 7);
        drop(core);
        assert_eq!(g.saved(), "SAVE-A");
    }

    #[test]
    fn a_crash_after_an_in_game_save_keeps_the_newer_save() {
        let _l = globals();
        let g = Game::new("crash", "srm");
        first_session(&g);
        // Session 2 resumes, the player saves in the game (B), the 10 s flush writes it, then a crash:
        // no exit save.
        let (mut core, r) = g.start();
        assert_eq!(r, Resume::Resumed);
        set_sram(&mut core, b"SAVE-B");
        core.write_sram().unwrap();
        drop(core);
        assert_eq!(g.saved(), "SAVE-B");
        // Session 3 must not bring back A, neither on disk (the 10 s flush) nor in the game.
        let (mut core, r) = g.start();
        core.write_sram().unwrap();
        assert_eq!(g.saved(), "SAVE-B", "the battery save on disk is rolled back to the one from before session 2");
        assert_eq!(sram(&mut core), "SAVE-B", "the game sees the save from before the crash");
        assert_eq!(r, Resume::SaveIsNewer, "the state session 2 took is older than the save");
        assert_eq!(position(&core), 0, "a fresh start");
    }

    fn set_rtc(core: &mut Core, data: &[u8]) {
        core.memory(MEMORY_RTC).unwrap()[..data.len()].copy_from_slice(data);
    }

    fn rtc_file(g: &Game) -> PathBuf {
        g.dir.join("Game.rtc")
    }

    #[test]
    fn the_cartridge_clock_comes_back_after_an_in_game_save_and_a_cold_start() {
        // Pokémon Crystal on Gambatte: the clock (8 bytes, `RETRO_MEMORY_RTC`) is no part of the battery save. In-game
        // save, quit, and a start without a resume state (the state deleted, or Quit without saving on a first run).
        let _l = globals();
        for ext in ["srm", "sav"] {
            let g = Game::built(&format!("rtc-{ext}"), ext, &["-DRTC_SIZE=8"]);
            let (mut core, _) = g.start();
            set_sram(&mut core, b"SAVE-A");
            set_rtc(&mut core, b"CLOCK-01");
            g.quit(core);
            assert_eq!(std::fs::read(rtc_file(&g)).unwrap(), b"CLOCK-01", "RetroArch's name, beside the .{ext}");
            std::fs::remove_file(&g.state).unwrap();
            // Read before the first frame, like the battery save.
            let mut core = Core::load(&g.core, &g.rom, &g.dir, &g.dir, &[]).unwrap();
            core.use_save_extension(ext);
            assert_eq!(core.memory(MEMORY_RTC).unwrap(), b"CLOCK-01");
            assert_eq!(sram(&mut core), "SAVE-A");
            // The 10 s flush writes a clock the game set, as it writes the battery save.
            set_rtc(&mut core, b"CLOCK-02");
            core.write_sram_in_background();
            core.saver.wait();
            assert_eq!(std::fs::read(rtc_file(&g)).unwrap(), b"CLOCK-02");
        }
    }

    #[test]
    fn clock_regression_start_over_keeps_the_live_cartridge_clock_and_its_file() {
        let _l = globals();
        let g = Game::built("rtc-reset", "srm", &["-DRTC_SIZE=8", "-DRESET_RTC"]);
        let (mut core, _) = g.start();
        set_rtc(&mut core, b"CLOCK-01");
        core.write_sram().unwrap();
        // Keep the LIVE clock, even if it has changed since the last flush.
        set_rtc(&mut core, b"CLOCK-02");
        core.run(0);
        let continued_at = position(&core);
        g.quit(core);
        let (mut core, resumed) = g.start();
        assert_eq!(resumed, Resume::Resumed, "Continue resumes the game as well as its cartridge");
        assert_eq!(position(&core), continued_at);
        assert_eq!(core.memory(MEMORY_RTC).unwrap(), b"CLOCK-02", "Continue keeps the saved cartridge clock");
        set_rtc(&mut core, b"CLOCK-03"); // Clock has ticked since the last disk flush.
        assert_ne!(position(&core), 0);
        core.restart();
        assert_eq!(position(&core), 0, "Start over still resets the console");
        assert_eq!(core.memory(MEMORY_RTC).unwrap(), b"CLOCK-03", "the cartridge keeps ticking");
        core.write_sram_in_background();
        core.saver.wait();
        assert_eq!(std::fs::read(rtc_file(&g)).unwrap(), b"CLOCK-03", "periodic flush must not persist a reset clock");
        core.restart();
        core.write_sram().unwrap();
        drop(core);
        let (mut core, _) = g.start();
        assert_eq!(core.memory(MEMORY_RTC).unwrap(), b"CLOCK-03", "a later cold start keeps the same clock");
    }

    /// The cartridge clock's file is there and the card won't hand it over at the start (EIO): the game runs, nothing is
    /// written over the clock on the card, and the player is told, as for the battery save. Before, the read error left the
    /// comparison empty and the next flush replaced the player's clock with the core's fresh one;
    /// the unreadable-save test only covered the battery save.
    #[test]
    fn an_unreadable_cartridge_clock_is_never_written_over() {
        use crate::save_trouble::Trouble;
        let _l = globals();
        let g = Game::built("rtc-unreadable", "srm", &["-DRTC_SIZE=8"]);
        let (mut core, _) = g.start();
        set_sram(&mut core, b"SAVE-A");
        set_rtc(&mut core, b"CLOCK-01");
        g.quit(core);
        UNREADABLE_SAVE.with(|p| *p.borrow_mut() = Some(rtc_file(&g)));
        let (mut core, _) = g.start();
        UNREADABLE_SAVE.with(|p| *p.borrow_mut() = None);
        assert_eq!(core.save_trouble(), Some(Trouble::Unreadable), "the player is told");
        set_rtc(&mut core, b"CLOCK-99");
        core.write_sram_in_background();
        core.saver.wait();
        assert_eq!(std::fs::read(rtc_file(&g)).unwrap(), b"CLOCK-01", "the 10 s flush leaves the clock on the card");
        set_sram(&mut core, b"SAVE-B");
        let _ = core.write_sram();
        drop(core);
        assert_eq!(std::fs::read(rtc_file(&g)).unwrap(), b"CLOCK-01", "the exit's save leaves it too");
        assert_eq!(g.saved(), "SAVE-B", "the battery save is still written");
        let (mut core, _) = g.start();
        assert_eq!(core.save_trouble(), None, "readable again: a normal start");
        assert_eq!(core.memory(MEMORY_RTC).unwrap(), b"CLOCK-01");
    }

    #[test]
    fn no_clock_or_a_clock_of_size_0_leaves_no_rtc_file() {
        let _l = globals();
        for (name, defines) in [("rtc-none", &[][..]), ("rtc-zero", &["-DRTC_PTR"][..])] {
            let g = Game::built(name, "srm", defines);
            let (mut core, _) = g.start();
            assert!(core.memory(MEMORY_RTC).is_none(), "{name}");
            set_sram(&mut core, b"SAVE-A");
            core.write_sram_in_background();
            g.quit(core);
            assert_eq!(g.saved(), "SAVE-A");
            assert!(!rtc_file(&g).exists(), "{name}: no .rtc");
        }
    }

    /// A card that is full while `full` says so (ENOSPC, nothing written, the file there left as it was), and the
    /// card itself otherwise. No real card is filled.
    fn card(core: &mut Core, full: &Arc<std::sync::atomic::AtomicBool>) {
        let full = full.clone();
        core.saver = crate::save_writer::SaveWriter::with(move |path, bytes| {
            if full.load(std::sync::atomic::Ordering::SeqCst) {
                Err(std::io::Error::from_raw_os_error(libc::ENOSPC))
            } else {
                crate::fsutil::write_atomic(path, bytes)
            }
        });
    }

    #[test]
    fn a_full_card_is_reported_keeps_the_last_good_save_and_is_tried_again() {
        use crate::save_trouble::Trouble;
        use std::sync::atomic::{AtomicBool, Ordering};
        let _l = globals();
        let g = Game::built("full", "srm", &["-DRTC_SIZE=8"]);
        first_session(&g);
        let (mut core, _) = g.start();
        let full = Arc::new(AtomicBool::new(true));
        card(&mut core, &full);
        set_sram(&mut core, b"SAVE-B");
        core.write_sram_in_background();
        core.saver.wait();
        assert_eq!(core.save_trouble(), Some(Trouble::Full), "the flush learns it, without waiting");
        assert_eq!(g.saved(), "SAVE-A", "the last good save stays");
        // Quit and sleep: one try, an answer, no waiting for the card.
        assert_eq!(core.write_sram(), Err(Trouble::Full));
        // Space freed: the next flush writes the same save again, and the trouble is over.
        full.store(false, Ordering::SeqCst);
        core.write_sram_in_background();
        core.saver.wait();
        assert_eq!((core.save_trouble(), g.saved().as_str()), (None, "SAVE-B"));
        assert_eq!(core.write_sram(), Ok(()));
        // A read-only card: the other kind.
        core.saver = crate::save_writer::SaveWriter::with(|_, _| Err(std::io::Error::from_raw_os_error(libc::EROFS)));
        set_sram(&mut core, b"SAVE-C");
        assert_eq!(core.write_sram(), Err(Trouble::Unwritable));
        assert_eq!(g.saved(), "SAVE-B");
        core.saver = crate::save_writer::SaveWriter::new();
        core.saver.opened(&g.battery_save(), Basis::Bytes(std::fs::read(g.battery_save()).unwrap()));
        core.saver.opened(&rtc_file(&g), std::fs::read(rtc_file(&g)).map_or(Basis::Absent, Basis::Bytes));
    }

    /// The file share, or a sync, puts another save (C) of the same length at the path while the game runs on from A, and then
    /// the game saves B: C stays where it is and is what the next start reads, B is whole beside it, tail and all, and the
    /// player hears of it. Every way a save goes to the card does that, the last one at the core's end too, and for the
    /// cartridge's clock as for the save. Without C, B lies at the path and nothing beside it.
    #[test]
    fn a_save_put_there_meanwhile_stays_and_this_sessions_is_kept_beside_it() {
        use crate::save_trouble::Trouble;
        let _l = globals();
        #[derive(Clone, Copy, Debug, PartialEq)]
        enum Way { Flush, NoWorker, Now, ReadBack, End }
        for way in [Way::Flush, Way::NoWorker, Way::Now, Way::ReadBack, Way::End] {
            for (foreign_save, foreign_clock) in [(false, false), (true, false), (false, true), (true, true)] {
                let at = format!("{way:?}, save {foreign_save}, clock {foreign_clock}");
                let g = Game::built(&format!("foreign-{way:?}-{foreign_save}-{foreign_clock}"), "srm", &["-DRTC_SIZE=8"]);
                let whole = |s: &[u8]| [s, &[b'-'; 58], &[b't'; 64]].concat();
                std::fs::write(g.battery_save(), whole(b"SAVE-A")).unwrap();
                std::fs::write(rtc_file(&g), b"CLOCK-0A").unwrap();
                let (mut core, _) = g.start();
                if way == Way::NoWorker {
                    core.saver.lose_worker();
                }
                let arrive = || {
                    if foreign_save { std::fs::write(g.battery_save(), whole(b"SAVE-C")).unwrap(); }
                    if foreign_clock { std::fs::write(rtc_file(&g), b"CLOCK-0C").unwrap(); }
                };
                if way != Way::ReadBack { arrive(); }
                set_sram(&mut core, b"SAVE-B");
                set_rtc(&mut core, b"CLOCK-0B");
                let conflict = foreign_save || foreign_clock;
                match way {
                    Way::Flush | Way::NoWorker => {
                        core.write_sram_in_background();
                        core.saver.wait();
                        assert_eq!(core.save_trouble(), conflict.then_some(Trouble::Conflict), "{at}");
                    }
                    Way::Now => assert_eq!(core.write_sram(), if conflict { Err(Trouble::Conflict) } else { Ok(()) }, "{at}"),
                    // It arrives between the write and the look at what the card has.
                    Way::ReadBack => {
                        core.write_sram().unwrap();
                        arrive();
                    }
                    Way::End => {}
                }
                if way != Way::End {
                    let seen = core.battery_on_card();
                    assert_eq!(seen.as_ref().err().map(|(e, r)| (Trouble::of(e), *r)), conflict.then_some((Trouble::Conflict, true)), "{at}: {seen:?}");
                }
                drop(core);
                let read = |p: PathBuf| std::fs::read(&p).map(|b| String::from_utf8_lossy(&b).into_owned()).ok();
                let beside = |p: PathBuf| crate::fsutil::with_suffix(&p, ".conflict");
                let text = |s: &[u8]| Some(String::from_utf8(whole(s)).unwrap());
                assert_eq!(read(g.battery_save()), text(if foreign_save { b"SAVE-C" } else { b"SAVE-B" }), "{at}");
                assert_eq!(read(beside(g.battery_save())), foreign_save.then(|| text(b"SAVE-B")).flatten(), "{at}");
                assert_eq!(read(rtc_file(&g)).as_deref(), Some(if foreign_clock { "CLOCK-0C" } else { "CLOCK-0B" }), "{at}");
                assert_eq!(read(beside(rtc_file(&g))).as_deref(), foreign_clock.then_some("CLOCK-0B"), "{at}");
                let others = std::fs::read_dir(&*g.dir).unwrap().flatten().filter(|e| e.file_name().to_string_lossy().contains(".save-")).count();
                assert_eq!(others, 0, "{at}: nothing half done is left");
                let (mut core, _) = g.start();
                assert_eq!(sram(&mut core), if foreign_save { "SAVE-C" } else { "SAVE-B" }, "{at}: the next start");
                assert_eq!(core.save_trouble(), None, "{at}: a conflict ends with its session");
            }
        }
    }

    /// The copy of the save before a write is the one that lay on the card, not one that never got there: with the card full for
    /// a while, B is handed over and fails, and the write of C that gets through replaced A.
    #[test]
    fn the_older_saves_hold_what_was_on_the_card_not_what_was_on_its_way() {
        let _l = globals();
        let g = Game::new("history-confirmed", "srm");
        let hist = g.dir.join("backup/pocket-ui-history");
        first_session(&g);
        let (mut core, _) = g.start();
        core.set_history_roots(hist.clone(), g.dir.to_path_buf(), crate::save_history::Limits { min_free_bytes: 0, periodic_cooldown_secs: 0, ..Default::default() });
        let kept = |core: &mut Core| {
            core.wait_history();
            let dir = crate::save_history::game_dir(&hist, &g.dir, &g.battery_save());
            let mut all: Vec<String> = crate::save_history::list_entries(&hist, &g.dir, &g.battery_save()).iter()
                .map(|e| String::from_utf8_lossy(&std::fs::read(dir.join(&e.stored)).unwrap()[..6]).into_owned()).collect();
            all.sort();
            all
        };
        set_sram(&mut core, b"SAVE-B");
        core.write_sram().unwrap();
        assert_eq!(kept(&mut core), ["SAVE-A"]);
        crate::fsutil::card_refuses(&g.dir, libc::ENOSPC);
        set_sram(&mut core, b"SAVE-C");
        core.write_sram_in_background();
        core.saver.wait();
        crate::fsutil::card_works_again(&g.dir);
        set_sram(&mut core, b"SAVE-D");
        core.write_sram().unwrap();
        assert_eq!((kept(&mut core), g.saved().as_str()), (vec!["SAVE-A".to_string(), "SAVE-B".to_string()], "SAVE-D"));
    }

    #[test]
    fn a_state_written_when_the_battery_save_was_not_wins_at_the_next_start() {
        // A failing card took the exit's battery save (B) but the auto state with B in it got through. Without the
        // note the next start would take the older save on the card (A) for a newer one and throw B away.
        let _l = globals();
        for noted in [true, false] {
            let g = Game::new(if noted { "unsaved" } else { "unsaved-unnoted" }, "srm");
            first_session(&g);
            let (mut core, _) = g.start();
            let full = Arc::new(std::sync::atomic::AtomicBool::new(true));
            card(&mut core, &full);
            set_sram(&mut core, b"SAVE-B");
            play(&core, 3);
            // pocket-core's `save_auto`.
            let battery = core.write_sram();
            assert!(battery.is_err());
            g.save_moment(&core, noted && battery.is_err());
            // The card is still failing when the process ends (`Drop` tries once more).
            drop(core);
            let (mut core, r) = g.start();
            if noted {
                assert_eq!((r, sram(&mut core).as_str()), (Resume::Resumed, "SAVE-B"));
                core.write_sram().unwrap();
                assert_eq!(g.saved(), "SAVE-B", "and on the SD card now");
            } else {
                assert_eq!((r, sram(&mut core).as_str()), (Resume::SaveIsNewer, "SAVE-A"), "what the note prevents");
            }
        }
    }

    /// Somebody else's save arrives while the game runs, with a save on the card at the start or none yet, and the exit's
    /// moment is written after it. The next start plays from the save that lies there, whoever wrote the moment's note: one
    /// that says so after any failed write, one that asks what the card has (pocket-core), or one that asks the writes
    /// (Android's player). That goes for a full card too, which has no room for a copy.
    #[test]
    fn a_moment_never_wins_over_a_save_that_took_the_place_of_its_own() {
        let _l = globals();
        for before in [true, false] {
            for (asks, full) in [(Asks::Nobody, false), (Asks::Nobody, true), (Asks::TheCard, false), (Asks::TheCard, true), (Asks::TheWrites, false), (Asks::TheWrites, true)] {
                let at = format!("a save before: {before}, asks: {asks:?}, full: {full}");
                let g = Game::new(&format!("noted-foreign-{before}-{asks:?}-{full}"), "srm");
                if before {
                    first_session(&g);
                }
                let (mut core, _) = g.start();
                std::fs::write(g.battery_save(), b"SAVE-C").unwrap();
                set_sram(&mut core, b"SAVE-B");
                play(&core, 3);
                if full {
                    crate::fsutil::card_refuses(&g.dir, libc::ENOSPC);
                }
                let battery = core.write_sram();
                assert!(battery.is_err(), "{at}");
                let unsaved = match asks {
                    Asks::Nobody => true,
                    Asks::TheWrites => {
                        let ours = core.newer_than_card(battery);
                        assert!(!ours, "{at}: it isn't an older one of ours that lies there");
                        ours
                    }
                    Asks::TheCard => {
                        let seen = core.battery_on_card();
                        assert!(seen.as_ref().is_err_and(|(_, theirs)| *theirs), "{at}: {seen:?}");
                        false
                    }
                };
                crate::fsutil::card_works_again(&g.dir);
                g.save_moment(&core, unsaved);
                if full {
                    // The process ends with the card still full.
                    crate::fsutil::card_refuses(&g.dir, libc::ENOSPC);
                }
                drop(core);
                crate::fsutil::card_works_again(&g.dir);
                let (mut core, r) = g.start();
                assert_eq!((r, sram(&mut core).as_str()), (Resume::SaveIsNewer, "SAVE-C"), "{at}");
                // It is the game's save from here on: a write over it that fails is this session's own again.
                set_sram(&mut core, b"SAVE-D");
                crate::fsutil::card_refuses(&g.dir, libc::ENOSPC);
                let battery = core.write_sram();
                assert!(core.newer_than_card(battery), "{at}");
                crate::fsutil::card_works_again(&g.dir);
                g.save_moment(&core, true);
                crate::fsutil::card_refuses(&g.dir, libc::ENOSPC);
                drop(core);
                crate::fsutil::card_works_again(&g.dir);
                let (mut core, r) = g.start();
                assert_eq!((r, sram(&mut core).as_str()), (Resume::Resumed, "SAVE-D"), "{at}");
                g.quit(core);
                assert_eq!(g.saved(), "SAVE-D", "{at}");
                let left = std::fs::read_dir(&*g.dir).unwrap().flatten().filter(|e| e.file_name().to_string_lossy().contains(".save-")).count();
                assert_eq!(left, 0, "{at}");
            }
        }
    }

    /// Who says whether a moment holds a newer battery save than the card.
    #[derive(Clone, Copy, Debug)]
    enum Asks { Nobody, TheCard, TheWrites }

    /// A save that is there and can't be read (the battery save's or the clock's file) is never written over, so what is played
    /// now isn't on the card: every write says so, and a quit that asks it can't report a success. The moment doesn't win over
    /// the save once it can be read again.
    #[test]
    fn a_save_that_cant_be_read_is_never_reported_as_saved() {
        use crate::save_trouble::Trouble;
        let _l = globals();
        for clock in [false, true] {
            let g = Game::built(&format!("unreadable-quit-{clock}"), "srm", &["-DRTC_SIZE=8"]);
            let (mut core, _) = g.start();
            set_sram(&mut core, b"SAVE-A");
            set_rtc(&mut core, b"CLOCK-01");
            g.quit(core);
            let file = if clock { rtc_file(&g) } else { g.battery_save() };
            let before = std::fs::read(&file).unwrap();
            UNREADABLE_SAVE.with(|p| *p.borrow_mut() = Some(file.clone()));
            let (mut core, _) = g.start();
            UNREADABLE_SAVE.with(|p| *p.borrow_mut() = None);
            for played in [false, true] {
                if played {
                    set_sram(&mut core, b"SAVE-B");
                    set_rtc(&mut core, b"CLOCK-02");
                }
                let battery = core.write_sram();
                assert_eq!(battery, Err(Trouble::Unreadable), "clock: {clock}, played: {played}");
                assert!(!core.newer_than_card(battery), "clock: {clock}, played: {played}");
            }
            assert_eq!(std::fs::read(&file).unwrap(), before, "clock: {clock}");
            g.save_moment(&core, false);
            drop(core);
            let (mut core, r) = g.start();
            if !clock {
                assert_eq!((r, sram(&mut core).as_str()), (Resume::SaveIsNewer, "SAVE-A"));
            }
            assert_eq!(core.save_trouble(), None);
            assert_eq!(std::fs::read(&file).unwrap(), before, "clock: {clock}");
        }
    }

    #[test]
    fn a_battery_save_written_after_the_noted_state_still_wins() {
        // The note says the state's exit couldn't write the save; a save written later (Syncthing, RetroArch) is newer.
        let _l = globals();
        let g = Game::new("unsaved-later", "srm");
        first_session(&g);
        crate::slots::battery_unsaved(&g.state, true);
        put_battery_save(&g, b"SAVE-C", 10);
        let (mut core, r) = g.start();
        assert_eq!((r, sram(&mut core).as_str()), (Resume::SaveIsNewer, "SAVE-C"));
        assert!(!crate::slots::take_battery_unsaved(&g.state), "read once");
    }

    #[test]
    fn the_10_s_flush_reaches_the_disk_and_quit_waits_for_it() {
        let _l = globals();
        let g = Game::new("flush", "srm");
        first_session(&g);
        let (mut core, _) = g.start();
        set_sram(&mut core, b"SAVE-B");
        core.write_sram_in_background();
        set_sram(&mut core, b"SAVE-C");
        core.write_sram_in_background();
        core.saver.wait();
        assert_eq!(core.save_trouble(), None);
        assert_eq!(g.saved(), "SAVE-C");
        set_sram(&mut core, b"SAVE-D");
        core.write_sram_in_background();
        g.quit(core);
        assert_eq!(g.saved(), "SAVE-D");
    }

    #[test]
    fn save_safety_a_moment_not_claimed_for_retry_never_reaches_the_core() {
        let _globals = globals();
        let g = Game::new("claim-refused", "srm");
        let source = Core::load(&g.core, &g.rom, &g.dir, &g.dir, &[]).unwrap();
        for _ in 0..20 { source.run(0); }
        let previous = source.save_state().unwrap();
        crate::state_file::lay_out(&g.state, &previous).unwrap();
        drop(source);
        // Even root cannot replace this directory by a state file: deterministic rename failure.
        std::fs::create_dir(g.taken()).unwrap();
        crate::slots::battery_unsaved(&g.state, true);
        let mut core = Core::load(&g.core, &g.rom, &g.dir, &g.dir, &[]).unwrap();
        let fresh = core.save_state().unwrap();
        assert_ne!(fresh, previous);
        let resumed = g.resume(&mut core);
        assert_eq!(core.save_state().unwrap(), fresh, "unclaimed crash-inducing Auto must not be tried repeatedly");
        assert_eq!(resumed, Resume::Unprotected);
        assert_eq!(crate::state_file::read(&g.state).unwrap(), previous, "the previous moment stays whole");
        assert!(crate::slots::take_battery_unsaved(&g.state), "an unattempted moment retains its battery provenance");
    }

    #[test]
    fn a_crash_without_an_in_game_save_resumes_from_the_quit_point() {
        let _l = globals();
        let g = Game::new("lost", "srm");
        first_session(&g);
        // Session 2 resumes and plays for an hour without saving in the game, then the battery dies.
        let (core, r) = g.start();
        assert_eq!(r, Resume::Resumed);
        play(&core, 30);
        drop(core);
        // Nothing would be rolled back: session 3 goes back to where session 1 quit.
        let (mut core, r) = g.start();
        assert_eq!(r, Resume::ResumedAgain);
        assert_eq!((position(&core), sram(&mut core).as_str()), (5, "SAVE-A"), "the quit point of session 1");
        assert!(!g.taken().exists() && !g.retry().exists() && kept(&g.base()).len() == 1, "under a name no start loads from");
    }

    #[test]
    fn a_state_that_crashes_the_game_is_tried_twice_only() {
        let _l = globals();
        let g = Game::new("twice", "srm");
        first_session(&g);
        // The state "crashes" the game right after loading: no exit save, three starts in a row.
        let (core, r) = g.start();
        assert_eq!(r, Resume::Resumed);
        drop(core);
        let (core, _) = g.start();
        assert_eq!(position(&core), 5, "the second start tries the state once more");
        drop(core);
        let (core, r) = g.start();
        assert_eq!((r, position(&core)), (Resume::NoState, 0), "the third start is fresh");
    }

    #[test]
    fn a_new_resume_state_clears_the_one_before_and_keeps_what_it_did_not_write() {
        let _l = globals();
        let g = Game::new("clear", "srm");
        first_session(&g);
        let (core, _) = g.start();
        std::fs::write(g.retry(), b"from an earlier crash").unwrap();
        assert!(g.taken().exists());
        g.quit(core);
        assert!(g.state.exists());
        assert!(!g.taken().exists() && !g.retry().exists(), "about 40 MB each for a PSP game");
        assert!(g.keeps(b"from an earlier crash") && kept(&g.base()).len() == 1, "nobody knows whose that is");
    }

    #[test]
    fn a_crash_after_a_sleep_autosave_keeps_the_newer_save() {
        let _l = globals();
        let g = Game::new("sleep", "srm");
        first_session(&g);
        // Session 2 writes the state before a suspend (`autosave`), plays on after waking, saves in the
        // game, the 10 s flush writes it, then a crash. This state was written in session 2, so it is still there.
        let (mut core, _) = g.start();
        play(&core, 3);
        core.write_sram().unwrap();
        g.save_moment(&core, false);
        age(&g.state, 30);
        set_sram(&mut core, b"SAVE-B");
        core.write_sram().unwrap();
        drop(core);
        let (mut core, r) = g.start();
        assert_eq!(r, Resume::SaveIsNewer);
        assert_eq!((position(&core), sram(&mut core).as_str()), (0, "SAVE-B"), "a fresh start with the newer save");
        core.write_sram().unwrap();
        assert_eq!(g.saved(), "SAVE-B");
    }

    #[test]
    fn quit_without_saving_keeps_the_newer_in_game_save() {
        let _l = globals();
        let g = Game::new("nosave-b1", "srm");
        first_session(&g);
        // Session 2 resumes from session 1's quit, the player saves in the game (B) and quits without saving.
        let (mut core, r) = g.start();
        assert_eq!(r, Resume::Resumed);
        play(&core, 3);
        set_sram(&mut core, b"SAVE-B");
        g.quit_without_saving(core);
        assert_eq!(g.saved(), "SAVE-B", "the battery save is written as on every exit");
        // Session 3: the older moment from session 1 is not the start, so A is not brought back, on disk or in the game.
        let (mut core, r) = g.start();
        assert_eq!((r, position(&core), sram(&mut core).as_str()), (Resume::NoState, 0, "SAVE-B"), "a fresh start with the newer save");
        core.write_sram().unwrap();
        assert_eq!(g.saved(), "SAVE-B");
    }

    #[test]
    fn quit_without_saving_leaves_a_state_that_lost_to_a_newer_in_game_save_in_its_slot() {
        let _l = globals();
        let g = Game::new("nosave-lost", "srm");
        first_session(&g);
        put_battery_save(&g, b"SAVE-B", 30);
        let (core, r) = g.start();
        assert_eq!(r, Resume::SaveIsNewer, "the auto state is older than the in-game save");
        assert_eq!(g.aside(), Some(Aside::Slot(0)));
        // It would lose (and say so) at every start: it has a slot, where only Load reaches it.
        g.quit_without_saving(core);
        assert!(!g.state.exists() && !g.taken().exists() && !g.retry().exists());
        let (mut core, r) = g.start();
        assert_eq!((r, sram(&mut core).as_str()), (Resume::NoState, "SAVE-B"));
    }

    #[test]
    fn quit_without_saving_leaves_the_older_moment_for_load_not_for_the_next_start() {
        let _l = globals();
        let g = Game::new("nosave", "srm");
        first_session(&g);
        // Session 2 continues from session 1's quit, plays on and quits without saving.
        let (mut core, r) = g.start();
        assert_eq!((r, position(&core), sram(&mut core).as_str()), (Resume::Resumed, 5, "SAVE-A"));
        play(&core, 20);
        g.quit_without_saving(core);
        assert!(!g.state.exists() && !g.taken().exists(), "nothing for the next start to take");
        assert!(g.retry().exists(), "the older moment stays on the card");
        assert_eq!(g.saved(), "SAVE-A");
        // Load still lists it as Auto, with its picture's place, and it is the moment of session 1.
        let set = crate::states::StateSet::pocket_core(&g.dir.join("Game"));
        assert_eq!(set.path(crate::states::Target::Auto), Some(g.retry().as_path()));
        assert!(set.load_targets().contains(&crate::states::Target::Auto));
        // Session 3 starts as the game does without a moment, and Load brings the old one back.
        let (core, r) = g.start();
        assert_eq!((r, position(&core)), (Resume::NoState, 0));
        core.load_state(&crate::state_file::read(&g.retry()).unwrap()).unwrap();
        assert_eq!(position(&core), 5, "the moment of session 1");
        // A second quit without saving changes nothing about it; a saving quit replaces it as any Auto is replaced.
        g.quit_without_saving(core);
        assert!(g.retry().exists() && !g.state.exists());
        let (core, _) = g.start();
        play(&core, 2);
        g.quit(core);
        assert!(g.state.exists() && !g.retry().exists());
        let (core, r) = g.start();
        assert_eq!((r, position(&core)), (Resume::Resumed, 2));
    }

    #[test]
    fn quit_without_saving_after_a_crash_leaves_the_state_tried_again_for_load() {
        let _l = globals();
        let g = Game::new("nosave-again", "srm");
        first_session(&g);
        let (core, _) = g.start();
        drop(core);
        let (core, r) = g.start();
        assert_eq!(r, Resume::ResumedAgain);
        g.quit_without_saving(core);
        // It was in the retry place already: it stays there, and the next start is fresh.
        assert!(g.retry().exists() && !g.state.exists() && !g.taken().exists());
        let (core, r) = g.start();
        assert_eq!((r, position(&core)), (Resume::NoState, 0));
    }

    #[test]
    fn from_the_start_only_restarts_and_the_moment_on_disk_stays_until_the_next_quit() {
        let _l = globals();
        let g = Game::new("start-over", "srm");
        first_session(&g);
        let (mut core, r) = g.start();
        assert_eq!((r, position(&core)), (Resume::Resumed, 5));
        play(&core, 20);
        set_sram(&mut core, b"SAVE-B");
        core.write_sram().unwrap();
        let before: Vec<_> = std::fs::read_dir(&g.dir).unwrap().map(|e| e.unwrap().file_name()).collect();
        core.restart();
        assert_eq!(position(&core), 0, "the game begins again");
        assert_eq!(sram(&mut core), "SAVE-B", "its own save stays");
        let after: Vec<_> = std::fs::read_dir(&g.dir).unwrap().map(|e| e.unwrap().file_name()).collect();
        assert_eq!(before, after, "no file written, none removed");
        // Playing on and quitting replaces the waiting moment, as it always does.
        play(&core, 3);
        g.quit(core);
        let (core, r) = g.start();
        assert_eq!((r, position(&core)), (Resume::Resumed, 3));
    }

    #[test]
    fn a_parking_that_fails_keeps_the_saved_moment_for_one_more_start() {
        let _l = globals();
        let g = Game::new("nosave-obstructed", "srm");
        first_session(&g);
        let (core, r) = g.start();
        assert_eq!(r, Resume::Resumed);
        play(&core, 20);
        // Something is in the way of the retry name, so the rename fails.
        std::fs::create_dir_all(g.retry()).unwrap();
        let moment = std::fs::read(g.taken()).unwrap();
        g.quit_without_saving(core);
        assert_eq!(std::fs::read(g.taken()).unwrap(), moment, "the moment is still there");
        // An inconvenience, never a loss: the next start goes on from it, once.
        let (core, r) = g.start();
        assert_eq!((r, position(&core)), (Resume::ResumedAgain, 5));
        assert!(g.keeps(&moment), "the saved moment remains available for recovery");
    }

    #[test]
    fn quit_without_saving_after_a_sleep_keeps_the_sleep_state() {
        let _l = globals();
        let g = Game::new("nosave-sleep", "srm");
        first_session(&g);
        // Session 2 writes the auto state before a suspend (`autosave`), plays on and quits without saving.
        let (mut core, _) = g.start();
        play(&core, 3);
        core.write_sram().unwrap();
        g.save_moment(&core, false);
        play(&core, 10);
        g.quit_without_saving(core);
        let (core, r) = g.start();
        assert_eq!((r, position(&core)), (Resume::Resumed, 8), "the state written before the sleep");
    }

    #[test]
    fn a_state_the_core_refuses_is_tried_once() {
        let _l = globals();
        let g = Game::new("broken", "srm");
        crate::state_file::lay_out(&g.state, b"not a state").unwrap();
        assert_eq!(g.start().1, Resume::Failed);
        assert_eq!(g.start().1, Resume::NoState);
    }

    /// A DraStic save as copied from Android: `SAVE-D` at the start, 512 bytes, with DeSmuME's footer.
    fn dsv_file(footer: bool) -> Vec<u8> {
        let mut v = [b"SAVE-D".as_slice(), &[0; 506]].concat();
        if footer {
            v.extend_from_slice(b"|<--Snip above here to create a raw sav by excluding this DeSmuME savedata footer:");
            for f in [512u32, 512, 1, 1, 512, 0] {
                v.extend_from_slice(&f.to_le_bytes());
            }
            v.extend_from_slice(b"|-DESMUME SAVE-|");
        }
        v
    }

    #[test]
    fn a_dsv_next_to_the_game_becomes_the_sav_once_and_the_game_sees_it() {
        let _l = globals();
        for footer in [true, false] {
            let g = Game::new(&format!("dsv-{footer}"), "sav");
            let dsv = dsv_file(footer);
            std::fs::write(g.dir.join("Game.dsv"), &dsv).unwrap();
            let mut core = Core::load(&g.core, &g.rom, &g.dir, &g.dir, &[]).unwrap();
            assert!(core.use_save_extension("sav"), "footer {footer}: the toast is due");
            assert_eq!(sram(&mut core), "SAVE-D", "footer {footer}");
            assert_eq!(std::fs::read(g.battery_save()).unwrap(), &dsv[..512], "footer {footer}: the raw save");
            assert_eq!(std::fs::read(g.dir.join("Game.dsv")).unwrap(), dsv, "the .dsv stays");
            // The next start finds the .sav: no second toast, and what the player saved since is kept.
            std::fs::write(g.battery_save(), [b"SAVE-E".as_slice(), &[0; 506]].concat()).unwrap();
            let mut core = Core::load(&g.core, &g.rom, &g.dir, &g.dir, &[]).unwrap();
            assert!(!core.use_save_extension("sav"), "footer {footer}: once");
            assert_eq!(sram(&mut core), "SAVE-E", "footer {footer}");
        }
    }

    #[test]
    fn a_dsv_does_not_replace_a_srm_carried_over_or_count_for_other_systems() {
        let _l = globals();
        // A RetroArch `.srm` is the save already; a `.srm` start (every system but the DS) never looks at a `.dsv`.
        for ext in ["sav", "srm"] {
            let g = Game::new(&format!("dsv-srm-{ext}"), ext);
            std::fs::write(g.dir.join("Game.dsv"), dsv_file(true)).unwrap();
            std::fs::write(g.dir.join("Game.srm"), [b"SAVE-R".as_slice(), &[0; 58]].concat()).unwrap();
            let mut core = Core::load(&g.core, &g.rom, &g.dir, &g.dir, &[]).unwrap();
            assert!(!core.use_save_extension(ext), "{ext}");
            assert_eq!(sram(&mut core), "SAVE-R", "{ext}");
            assert!(ext == "srm" || !g.battery_save().exists(), "{ext}: nothing written by the take-over");
        }
    }

    #[test]
    fn a_dsv_of_a_wrong_size_leaves_the_game_without_a_save_and_says_nothing_on_screen() {
        let _l = globals();
        let g = Game::new("dsv-odd", "sav");
        std::fs::write(g.dir.join("Game.dsv"), b"not a save").unwrap();
        let mut core = Core::load(&g.core, &g.rom, &g.dir, &g.dir, &[]).unwrap();
        assert!(!core.use_save_extension("sav"));
        assert!(!g.battery_save().exists());
        assert_eq!(std::fs::read(g.dir.join("Game.dsv")).unwrap(), b"not a save");
    }

    #[test]
    fn a_save_written_by_another_emulator_wins_over_an_older_state() {
        // RetroArch (`.srm`) or standalone melonDS (`.sav`, `HostSystem::save_ext`) played the game in between.
        let _l = globals();
        for ext in ["srm", "sav"] {
            let g = Game::new(&format!("switch-{ext}"), ext);
            first_session(&g);
            std::fs::write(g.battery_save(), [b"SAVE-B".as_slice(), &[0; 58]].concat()).unwrap();
            let (mut core, r) = g.start();
            core.write_sram().unwrap();
            assert_eq!(g.saved(), "SAVE-B", "{ext}: the battery save on disk is rolled back");
            assert_eq!(r, Resume::SaveIsNewer, "{ext}");
            assert_eq!((position(&core), sram(&mut core).as_str()), (0, "SAVE-B"), "{ext}: a fresh start with the newer save");
        }
    }

    // Each of these failed before its fix (see the review).

    #[test]
    fn a_damaged_newer_moment_gives_way_to_the_intact_one_before_it() {
        let _l = globals();
        let g = Game::new("torn", "srm");
        first_session(&g);
        let (core, r) = g.start();
        assert_eq!(r, Resume::Resumed);
        play(&core, 10);
        // The quit's moment reached the card cut off: a card that confirmed a flush it had not made.
        let whole = g.dir.join("whole.pstate.auto.z");
        crate::state_file::lay_out(&whole, &core.save_state().unwrap()).unwrap();
        let bytes = std::fs::read(&whole).unwrap();
        let torn = &bytes[..bytes.len() / 2];
        std::fs::write(&g.state, torn).unwrap();
        std::fs::remove_file(&whole).unwrap();
        drop(core);
        let (mut core, r) = g.start();
        assert_eq!((r, position(&core), sram(&mut core).as_str()), (Resume::ResumedAgain, 5, "SAVE-A"), "the moment the session started from");
        assert!(!g.state.exists() && g.keeps(torn), "the damaged one is out of Continue's way, and nothing of it is lost");
        play(&core, 2);
        g.quit(core);
        assert_eq!(g.start().1, Resume::Resumed, "the next quit is a normal moment again");
    }

    #[test]
    fn a_moment_of_a_newer_format_is_passed_over_but_never_removed() {
        // After a rollback: a newer player's Auto in a format this one doesn't know is not damage of ours to delete.
        let _l = globals();
        let g = Game::new("newer-format", "srm");
        first_session(&g);
        let (core, _) = g.start();
        drop(core);
        let newer = b"PCKSTZ\x02\0 a later version's moment".to_vec();
        std::fs::write(&g.state, &newer).unwrap();
        let (core, r) = g.start();
        assert_eq!((r, position(&core)), (Resume::ResumedAgain, 5), "the moment before it");
        assert!(g.keeps(&newer), "kept as it is");
    }

    #[test]
    fn a_damaged_moment_after_a_failed_battery_save_does_not_let_the_older_one_win() {
        // The note that the exit's battery save failed belongs to the damaged moment: the older one it gives way to must
        // not roll back the battery save written during that session.
        let _l = globals();
        let g = Game::new("torn-note", "srm");
        first_session(&g);
        let (mut core, _) = g.start();
        set_sram(&mut core, b"SAVE-B");
        core.write_sram().unwrap();
        // Its time says nothing (a clock set back, a save copied in): only the note could have let the older moment win.
        age(&g.battery_save(), 120);
        std::fs::write(&g.state, b"PCKSTZ\x01\0 cut off").unwrap();
        crate::slots::battery_unsaved(&g.state, true);
        drop(core);
        let (mut core, r) = g.start();
        assert_eq!((r, sram(&mut core).as_str()), (Resume::SaveIsNewer, "SAVE-B"));
        core.write_sram().unwrap();
        assert_eq!(g.saved(), "SAVE-B");
    }

    #[test]
    fn an_unreadable_battery_save_is_never_written_over() {
        use crate::save_trouble::Trouble;
        let _l = globals();
        let g = Game::new("unreadable", "srm");
        put_battery_save(&g, b"SAVE-A", 60);
        // A read that fails while writing still works: a failing card's worn sector, here `UNREADABLE_SAVE`.
        UNREADABLE_SAVE.with(|p| *p.borrow_mut() = Some(g.battery_save()));
        let (mut core, _) = g.start();
        assert_eq!(core.save_trouble(), Some(Trouble::Unreadable), "the player is told, over the game and on the shelf");
        set_sram(&mut core, b"SAVE-X");
        core.write_sram_in_background();
        let battery = core.write_sram();
        assert_eq!(battery, Err(Trouble::Unreadable), "what was played is not on the card");
        assert!(!core.newer_than_card(battery), "nothing is written, and the exit's note stays off");
        drop(core);
        UNREADABLE_SAVE.with(|p| *p.borrow_mut() = None);
        assert_eq!(g.saved(), "SAVE-A", "the player's save on the card is as it was");
        let (core, _) = g.start();
        assert_eq!(core.save_trouble(), None, "readable again: a normal start");
    }

    #[test]
    fn a_moment_the_core_refuses_is_kept_in_a_free_slot_past_the_next_quit() {
        // Runs on changed (mGBA's moment, gpSP now), or the core's version: before, it waited as `.taken.retry` and the next
        // Save & quit removed it (`slots::auto_written`), the only copy of that progress.
        let _l = globals();
        let g = Game::new("refused-kept", "srm");
        first_session(&g);
        let base = g.dir.join("Game");
        let foreign = vec![9u8; 200];
        crate::state_file::lay_out(&g.state, &foreign).unwrap();
        crate::state_file::lay_out(&crate::slots::state_path(&base, 0), b"the player's slot 1").unwrap();
        let (core, r) = g.start();
        assert_eq!(r, Resume::Failed);
        assert_eq!(g.aside(), Some(Aside::Slot(1)), "the first free slot; slot 1 stays the player's");
        g.quit(core);
        assert_eq!(std::fs::read(crate::slots::state_path(&base, 1)).unwrap(), foreign, "still there after the next quit");
        assert_eq!(std::fs::read(crate::slots::state_path(&base, 0)).unwrap(), b"the player's slot 1");
        // A damaged one no player can load doesn't take a slot. It is kept all the same.
        std::fs::write(&g.state, b"PCKSTZ\x01\0 cut off").unwrap();
        assert_eq!(g.start().1, Resume::Failed);
        assert_eq!(g.aside(), Some(Aside::Kept));
        assert!(g.keeps(b"PCKSTZ\x01\0 cut off"));
    }

    /// A DS game switching between its two cores (Runs on, or the 0.9.1 default: DSperate on the Snapdragon handhelds for a game
    /// without melonDS moments) keeps its in-game save: the battery save is `<game>.sav` beside the game for every core of the
    /// system (`hostsys::find("nds").save_ext`, not per core), and both cores keep the DS's raw save memory in it. Only moments
    /// are per core (`ds::state_base`).
    #[test]
    fn a_ds_game_s_in_game_save_is_one_file_for_either_core() {
        let _l = globals();
        let g = Game::new("ds-core-switch", "sav");
        let ext = crate::hostsys::find("nds").unwrap().save_ext;
        assert_eq!(ext, "sav");
        let (mut core, _) = g.start();
        set_sram(&mut core, b"SAVE-M");
        core.write_sram().unwrap();
        drop(core);
        assert_eq!(g.saved(), "SAVE-M");
        // Another core library (a copy of the stub under its own name, as DSperate's beside melonDS DS) starts the same game.
        let other = g.dir.join("other_libretro.so");
        std::fs::copy(&g.core, &other).unwrap();
        let mut core = Core::load(&other, &g.rom, &g.dir, &g.dir, &[]).unwrap();
        core.use_save_extension(ext);
        assert_eq!(sram(&mut core), "SAVE-M", "the other core reads the same in-game save");
        set_sram(&mut core, b"SAVE-D");
        core.write_sram().unwrap();
        drop(core);
        assert_eq!(g.saved(), "SAVE-D", "and writes it back to the same file");
    }

    #[test]
    fn full_card_regression_a_set_aside_moment_survives_the_next_successful_quit() {
        let _l = globals();
        let g = Game::new("refused-full-card", "srm");
        first_session(&g);
        let base = g.dir.join("Game");
        let foreign = vec![9u8; 200];
        crate::state_file::lay_out(&g.state, &foreign).unwrap();
        std::fs::write(crate::slots::preview_path(&g.state), b"old picture").unwrap();
        // A free slot exists, but the raw copy for it doesn't fit on the card.
        let full = |step: &'static str, _: &Path| (step == "write").then_some(libc::ENOSPC);
        let ((core, resumed), _) = crate::fsutil::owned::steps::record(full, || g.start());
        assert_eq!((resumed, g.aside()), (Resume::Failed, Some(Aside::Kept)));
        // Space becomes available again.
        g.quit(core);
        let kept = kept(&base);
        assert_eq!(kept.len(), 1, "the promised old moment must survive the next successful quit");
        assert_eq!(crate::state_file::read(&kept[0]).unwrap(), foreign);
        assert_eq!(std::fs::read(crate::slots::preview_path(&kept[0])).unwrap(), b"old picture");
        g.start();
        assert_eq!(std::fs::read(crate::slots::state_path(&base, 0)).unwrap(), foreign, "Load can reach it once space is available");
    }

    #[test]
    fn a_moment_of_another_file_or_emulator_is_kept_and_full_slots_hand_it_on_later() {
        let _l = globals();
        let g = Game::new("other-kept", "srm");
        first_session(&g);
        let base = g.dir.join("Game");
        let moment = crate::state_file::read(&g.state).unwrap();
        for n in 0..crate::slots::SLOTS {
            std::fs::write(crate::slots::state_path(&base, n), format!("slot {n}")).unwrap();
        }
        // pocket-ui said this start isn't for that moment (`frozen::SKIP_RESUME_ENV`).
        assert_eq!(g.open().set_all_aside(), Some(Aside::Kept), "every slot taken");
        let (core, r) = g.start();
        assert_eq!(r, Resume::NoState);
        g.quit(core);
        std::fs::remove_file(crate::slots::state_path(&base, 3)).unwrap();
        g.start();
        assert_eq!(std::fs::read(crate::slots::state_path(&base, 3)).unwrap(), moment, "past the quit, into the slot freed later");
        assert_eq!(std::fs::read(crate::slots::state_path(&base, 0)).unwrap(), b"slot 0");
    }

    /// The quit's saves cut off at every write step, as a power cut or `kill -9` would (`fsutil::crash_point`): the battery
    /// save, the moment's picture, the moment, the retired moments, the battery note. At any step the next start goes on
    /// from a whole moment, the new one or the one before, and never puts an older battery save back on the card.
    #[test]
    fn a_quit_cut_off_at_any_write_step_keeps_a_whole_moment_and_the_newest_battery_save() {
        if let Some(dir) = std::env::var_os("POCKETUI_TEST_QUIT_DIR") {
            // The child: session 2 continues, saves in the game, plays on and quits as pocket-core does (`App::save_auto`).
            let dir = PathBuf::from(dir);
            let mut core = Core::load(&dir.join("stub_libretro.so"), &dir.join("Game.gb"), &dir, &dir, &[]).unwrap();
            let mut session = moments::open(&dir.join("Game"), &dir, Rotates::No).begin(Duration::ZERO);
            let boot = Loaded::new(session.epochs());
            assert_eq!(core.resume(&mut session, &boot), Resume::Resumed);
            session.settled_behind();
            set_sram(&mut core, b"SAVE-B");
            play(&core, 10);
            let battery = core.write_sram();
            let attempt = session.attempt(&boot).unwrap();
            let new = Packed::new(&core.save_state().unwrap(), Some(b"the moment's picture".to_vec())).unwrap().battery_unsaved(battery.is_err());
            assert_eq!(session.save(attempt, &boot, new).saved(), MomentSaved::Written);
            std::mem::forget((core, session));
            return;
        }
        let _l = globals();
        let cut = |g: &Game, at: usize| -> (std::process::ExitStatus, Vec<String>) {
            let log = g.dir.join("steps.log");
            let _ = std::fs::remove_file(&log);
            let status = std::process::Command::new(std::env::current_exe().unwrap())
                .args(["--exact", "libretro::resume_tests::a_quit_cut_off_at_any_write_step_keeps_a_whole_moment_and_the_newest_battery_save"])
                .args(["--nocapture", "--test-threads=1"])
                .env("POCKETUI_TEST_QUIT_DIR", &*g.dir)
                .env("POCKETUI_TEST_KILL_AT", at.to_string())
                .env("POCKETUI_TEST_KILL_LOG", &log)
                .output()
                .unwrap()
                .status;
            (status, std::fs::read_to_string(&log).unwrap_or_default().lines().map(str::to_string).collect())
        };
        let g = Game::new("cut-count", "srm");
        first_session(&g);
        let (status, steps) = cut(&g, 0);
        assert!(status.success() && steps.len() >= 15, "a whole quit, every step logged: {steps:?}");
        println!("{} write steps, each cut by SIGKILL: {steps:?}", steps.len());
        use std::os::unix::process::ExitStatusExt;
        for at in 1..=steps.len() {
            let g = Game::new(&format!("cut-{at}"), "srm");
            first_session(&g);
            let (status, reached) = cut(&g, at);
            let step = reached.last().cloned().unwrap_or_default();
            assert_eq!(status.signal(), Some(libc::SIGKILL), "cut at {step}");
            // In the middle of its write it has no name of its own: the next start gives it one again.
            let there = std::fs::read(g.battery_save()).ok();
            let taken = !crate::slots::auto_path(&g.base()).exists();
            assert!(crate::fsutil::reap_temp_files(&g.dir, 0, Duration::ZERO).iter().all(|p| p.extension().is_some_and(|e| e == "tmp")));
            let (mut core, r) = g.start();
            let got = (r, position(&core), sram(&mut core));
            let on_card = std::fs::read(g.battery_save()).unwrap();
            assert_eq!(on_card.len(), 64, "cut at {step}: the battery save is whole");
            assert!(there.is_none_or(|there| there == on_card), "cut at {step}: what was there stays");
            let on_card = g.saved();
            let ok = match on_card.as_str() {
                // The new battery save reached the card: the new moment with it, or a fresh start with it.
                "SAVE-B" => got == (Resume::Resumed, 15, "SAVE-B".into()) || got == (Resume::SaveIsNewer, 0, "SAVE-B".into()),
                // It didn't: the moment the session started from, with the save it had. Cut before the core got it, that is
                // the first try.
                _ => got == (Resume::ResumedAgain, 5, "SAVE-A".into()) || got == (Resume::Resumed, 5, "SAVE-A".into()) && !taken,
            };
            assert!(ok, "cut at {step}: card has {on_card}, the next start gave {got:?}");
            core.write_sram().unwrap();
            assert_eq!(g.saved(), on_card, "cut at {step}: the start never puts an older battery save back");
        }
        println!("{} cuts, and each time the next start had a whole moment and the newest battery save", steps.len());
    }

    /// A battery save file bigger than the core's: gpSP's 128 KB GBA save (Mario Golf: 32 KB of game data, then
    /// padding) read by mGBA/armGBA with 32 KB. The first flush cut the file to 32 KB (device check 01.12.); with real
    /// data in the tail (another core's layout or save type) switching cores lost it.
    fn other_cores_save(len: usize) -> Vec<u8> {
        (0..len).map(|i| (i * 7 + i / 251) as u8).collect()
    }

    /// A second card's 32 KB save for a core that asks for 128 KB, as gpSP and mGBA do: taken over means the core holds it. A
    /// copy the core could not read is not taken over, and the other system's file is as it was either way.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_second_card_save_counts_once_the_core_holds_it() {
        let _l = globals();
        let g = Game::built("second-card", "srm", &["-DSRAM_SIZE=131072"]);
        let games = g.dir.join("card/roms");
        let rom = games.join("gba/Game.gba");
        let theirs = g.dir.join("card/saves/gba/Game.srm");
        for dir in [rom.parent().unwrap(), theirs.parent().unwrap()] {
            std::fs::create_dir_all(dir).unwrap();
        }
        let save = other_cores_save(32 << 10);
        std::fs::write(&theirs, &save).unwrap();
        let (mut core, _) = g.start();
        for unreadable in [true, false] {
            let _ = std::fs::remove_file(g.battery_save());
            UNREADABLE_SAVE.with(|p| *p.borrow_mut() = unreadable.then(|| g.battery_save()));
            let taken = core.take_over_card_save(&games, "gba", &rom, "gpsp").unwrap();
            UNREADABLE_SAVE.with(|p| *p.borrow_mut() = None);
            assert_eq!(taken.as_deref(), (!unreadable).then_some("saves/gba"));
        }
        assert_eq!(&core.memory(MEMORY_SAVE_RAM).unwrap()[..32 << 10], &save[..], "the core holds the save");
        assert_eq!(std::fs::read(&theirs).unwrap(), save);
    }

    #[test]
    fn a_save_file_longer_than_the_cores_keeps_its_tail_byte_for_byte() {
        let _l = globals();
        let g = Game::built("keep-tail", "srm", &["-DSRAM_SIZE=32768"]);
        let hist = g.dir.join("backup/pocket-ui-history");
        let limits = crate::save_history::Limits { min_free_bytes: 0, periodic_cooldown_secs: 0, ..Default::default() };
        let old = other_cores_save(128 << 10);
        std::fs::write(g.battery_save(), &old).unwrap();
        let (mut core, _) = g.start();
        core.set_history_roots(hist.clone(), g.dir.to_path_buf(), limits);
        assert_eq!(core.memory(MEMORY_SAVE_RAM).unwrap(), &old[..32 << 10], "the core reads the first 32 KB");
        // Unchanged: nothing is written, the file stays as it is.
        core.write_sram().unwrap();
        assert_eq!(std::fs::read(g.battery_save()).unwrap(), old);
        // The game saves: the background flush and the exit's write both keep the tail.
        set_sram(&mut core, b"SAVE-B");
        assert!(core.write_sram_in_background());
        core.write_sram().unwrap();
        core.wait_history();
        let disk = std::fs::read(g.battery_save()).unwrap();
        assert_eq!(disk.len(), 128 << 10, "the file never gets shorter");
        assert_eq!(&disk[..6], b"SAVE-B");
        assert_eq!(&disk[6..32 << 10], &old[6..32 << 10]);
        assert_eq!(&disk[32 << 10..], &old[32 << 10..], "everything past the core's save is untouched");
        set_sram(&mut core, b"SAVE-C");
        g.quit(core);
        let disk = std::fs::read(g.battery_save()).unwrap();
        assert_eq!((&disk[..6], &disk[32 << 10..]), (&b"SAVE-C"[..], &old[32 << 10..]), "the exit's write too");
        // The older saves keep the whole file from before the first write.
        let entries = crate::save_history::list_entries(&hist, &g.dir, &g.battery_save());
        let first = entries.iter().find(|e| e.reason == crate::save_history::Reason::BeforeOverwrite).expect("a copy before the first write");
        let copy = std::fs::read(crate::save_history::game_dir(&hist, &g.dir, &g.battery_save()).join(&first.stored)).unwrap();
        assert_eq!(copy, old, "the copy is the other core's whole file");
        // The next start resumes (the tail is no difference) and reads the newer save.
        let (mut core, r) = g.start();
        assert_eq!(r, Resume::Resumed);
        assert_eq!(sram(&mut core), "SAVE-C");
        drop(core);
        assert_eq!(std::fs::read(g.battery_save()).unwrap().len(), 128 << 10);
    }

    /// An import throws an old battery save away only when the player wrote the very bytes that lie there: a file that was
    /// only loaded has no note, however often the player says `Ok`, and the note tells of the whole file, not of the
    /// core's share of it.
    #[test]
    fn a_found_battery_save_is_never_the_players_own() {
        use crate::save_import::tests::{zip, Phone, GBA};
        use crate::save_import::Imported;
        let _l = globals();
        let name = format!("saves/{GBA}/Zelda.srm");
        let stub = Game::built("found-battery", "srm", &["-DSRAM_SIZE=32768"]);
        let start = |phone: &Phone| {
            let rom = phone.dir.join("Zelda.gba");
            std::fs::write(&rom, b"rom").unwrap();
            let mut core = Core::load(&stub.core, &rom, &phone.dir, phone.dir.join(&name).parent().unwrap(), &[]).unwrap();
            core.note_battery_saves(phone.dir.join(crate::save_import::NOTES).join(GBA));
            core
        };
        let theirs = other_cores_save(32 << 10).into_iter().rev().collect::<Vec<u8>>();
        let backup = zip(&[(&name, &theirs)]);

        // As large as the core's memory, loaded, played and never changed.
        let phone = Phone::new();
        let found = other_cores_save(32 << 10);
        phone.put(&name, &found);
        let mut core = start(&phone);
        play(&core, 5);
        for _ in 0..2 {
            assert_eq!(core.write_sram(), Ok(()));
        }
        drop(core);
        assert!(!phone.dir.join(crate::save_import::NOTES).join(GBA).exists(), "nothing was written, so nothing is noted");
        assert!(matches!(phone.import(&backup), Imported::Done(Some(_))));
        assert_eq!(phone.read(&name).as_deref(), Some(&theirs[..]));
        assert!(phone.kept("old").get(&name) == Some(&found), "a save the player never wrote is gone");

        // Longer than the core's memory: the player writes all of it. Somebody cuts it to the core's share afterwards.
        let phone = Phone::new();
        phone.put(&name, &other_cores_save(128 << 10));
        let mut core = start(&phone);
        set_sram(&mut core, b"!");
        assert_eq!(core.write_sram(), Ok(()));
        drop(core);
        let whole = phone.read(&name).unwrap();
        assert_eq!((whole.len(), whole[0]), (128 << 10, b'!'));
        let cut = whole[..32 << 10].to_vec();
        phone.put(&name, &cut);
        assert!(matches!(phone.import(&backup), Imported::Done(Some(_))), "a save that isn't what the player wrote is gone");
        assert!(phone.kept("old").get(&name) == Some(&cut), "a save that isn't what the player wrote is gone");

        // What the player wrote, all of it and unchanged since, makes way.
        let phone = Phone::new();
        phone.put(&name, &other_cores_save(128 << 10));
        let mut core = start(&phone);
        set_sram(&mut core, b"!");
        assert_eq!(core.write_sram(), Ok(()));
        drop(core);
        assert!(matches!(phone.import(&backup), Imported::Done(None)));
        assert_eq!(phone.read(&name).as_deref(), Some(&theirs[..]));
    }

    #[test]
    fn a_save_file_as_long_or_shorter_than_the_cores_is_written_at_the_cores_size() {
        let _l = globals();
        for (name, len) in [("same-size", 32 << 10), ("shorter", 8 << 10)] {
            let g = Game::built(name, "srm", &["-DSRAM_SIZE=32768"]);
            let old = other_cores_save(len);
            std::fs::write(g.battery_save(), &old).unwrap();
            let (mut core, _) = g.start();
            assert_eq!(&core.memory(MEMORY_SAVE_RAM).unwrap()[..len], &old[..], "{name}");
            set_sram(&mut core, b"SAVE-B");
            core.write_sram().unwrap();
            let disk = std::fs::read(g.battery_save()).unwrap();
            assert_eq!(disk.len(), 32 << 10, "{name}: the core's size");
            assert_eq!(&disk[..6], b"SAVE-B", "{name}");
            assert_eq!(&disk[6..len], &old[6..], "{name}: the rest of the old save stays");
        }
    }

    #[test]
    fn the_tail_survives_a_failed_background_write() {
        // A full card fails the first flush; the retry (same bytes) still puts the tail back.
        use std::sync::atomic::{AtomicBool, Ordering};
        let _l = globals();
        let g = Game::new("keep-tail-after-failure", "srm");
        let old = other_cores_save(256);
        std::fs::write(g.battery_save(), &old).unwrap();
        let (mut core, _) = g.start();
        let full = std::sync::Arc::new(AtomicBool::new(true));
        let f = full.clone();
        core.saver = crate::save_writer::SaveWriter::with(move |p, b| {
            if f.swap(false, Ordering::SeqCst) { Err(std::io::Error::other("card full")) } else { crate::fsutil::write_atomic(p, b) }
        });
        set_sram(&mut core, b"SAVE-B");
        assert!(core.write_sram_in_background());
        core.saver.wait();
        assert_eq!(std::fs::read(g.battery_save()).unwrap(), old, "the failed write left the file as it was");
        assert!(core.write_sram_in_background(), "tried again at the next flush");
        core.saver.wait();
        let disk = std::fs::read(g.battery_save()).unwrap();
        assert_eq!((&disk[..6], &disk[64..]), (&b"SAVE-B"[..], &old[64..]));
    }

    #[test]
    fn a_save_carried_over_to_a_new_extension_is_written_there_at_the_cores_size() {
        // A `.srm` longer than the core's save and no `.sav` yet: the `.sav` appears at the first flush, as before.
        let _l = globals();
        let g = Game::new("carry-over", "sav");
        let old = other_cores_save(256);
        std::fs::write(g.dir.join("Game.srm"), &old).unwrap();
        let (core, _) = g.start();
        drop(core);
        let sav = std::fs::read(g.battery_save()).unwrap();
        assert_eq!(sav, &old[..64]);
        assert_eq!(std::fs::read(g.dir.join("Game.srm")).unwrap(), old, "the .srm stays untouched");
    }

    #[test]
    fn periodic_older_saves_keep_the_whole_file() {
        let _l = globals();
        let g = Game::new("periodic-whole", "srm");
        let hist = g.dir.join("backup/pocket-ui-history");
        let limits = crate::save_history::Limits { min_free_bytes: 0, periodic_cooldown_secs: 0, ..Default::default() };
        let old = other_cores_save(256);
        std::fs::write(g.battery_save(), &old).unwrap();
        let (mut core, _) = g.start();
        core.set_history_roots(hist.clone(), g.dir.to_path_buf(), limits);
        set_sram(&mut core, b"SAVE-B");
        core.write_sram().unwrap();
        set_sram(&mut core, b"SAVE-C");
        core.write_sram().unwrap();
        core.wait_history();
        let dir = crate::save_history::game_dir(&hist, &g.dir, &g.battery_save());
        let entries = crate::save_history::list_entries(&hist, &g.dir, &g.battery_save());
        let periodic = entries.iter().find(|e| e.reason == crate::save_history::Reason::Periodic).expect("a periodic copy");
        let copy = std::fs::read(dir.join(&periodic.stored)).unwrap();
        assert_eq!((copy.len(), &copy[..6], &copy[64..]), (256, &b"SAVE-B"[..], &old[64..]));
    }

    #[test]
    fn save_history_captures_before_overwrite_and_restore_starts_from_restored_battery_save() {
        let _l = globals();
        let g = Game::new("save-history-roundtrip", "srm");
        let hist = g.dir.join("backup/pocket-ui-history");
        let states_root = g.dir.join("savestates");
        let gb_states = states_root.join("gb");
        std::fs::create_dir_all(&gb_states).unwrap();
        let auto = crate::slots::auto_path(&gb_states.join("Game"));
        let limits = crate::save_history::Limits { min_free_bytes: 0, ..Default::default() };

        // Session 1: write SAVE-A to disk.
        let (mut c1, r1) = g.start();
        assert_eq!(r1, Resume::NoState);
        c1.set_history_roots(hist.clone(), g.dir.to_path_buf(), limits);
        set_sram(&mut c1, b"SAVE-A");
        c1.write_sram().unwrap();
        c1.wait_history();
        drop(c1);
        assert_eq!(g.saved(), "SAVE-A");
        assert!(crate::save_history::list_entries(&hist, &g.dir, &g.battery_save()).is_empty(), "brand-new save had nothing to overwrite");

        // Session 2: overwrite with SAVE-B via background flush + write an Auto-State at SAVE-B.
        let (mut c2, _) = g.start();
        c2.set_history_roots(hist.clone(), g.dir.to_path_buf(), limits);
        set_sram(&mut c2, b"SAVE-B");
        assert!(c2.write_sram_in_background());
        c2.wait_history();
        c2.write_sram().unwrap();
        crate::state_file::lay_out(&auto, &c2.save_state().unwrap()).unwrap();
        drop(c2);
        assert_eq!(g.saved(), "SAVE-B");

        let entries = crate::save_history::list_entries(&hist, &g.dir, &g.battery_save());
        assert_eq!(entries.len(), 1, "pre-session SAVE-A was captured before overwrite");
        assert_eq!(entries[0].reason, crate::save_history::Reason::BeforeOverwrite);

        // Restore SAVE-A from history: SAVE-B becomes BeforeRestore and auto-state is parked to .retry (never deleted).
        let restored = crate::save_history::restore_battery(
            &hist,
            &g.dir,
            &states_root,
            "gb",
            "Game",
            &g.battery_save(),
            None,
            &entries[0].id,
            crate::save_history::now_secs() + 10,
            limits,
        )
        .unwrap();
        assert!(restored.before_id.is_some());
        assert_eq!(restored.parked_auto, 1);
        assert!(!auto.exists(), "active auto-state parked so next start boots fresh from restored save");
        let parked = std::fs::read_dir(auto.parent().unwrap())
            .unwrap()
            .flatten()
            .any(|e| e.file_name().to_string_lossy().contains(".parked-"));
        assert!(parked, "old auto-state kept under unique .parked-* file, never deleted");

        // Session 3: starting the game loads SAVE-A cleanly without resuming the older SAVE-B auto-state!
        let mut c3 = Core::load(&g.core, &g.rom, &g.dir, &g.dir, &[]).unwrap();
        assert_eq!(g.resume(&mut c3), Resume::NoState);
        assert_eq!(sram(&mut c3), "SAVE-A");
        // saves_blocked prevents history capture.
        c3.set_history_roots(hist.clone(), g.dir.to_path_buf(), limits);
        c3.block_saves(true);
        set_sram(&mut c3, b"SAVE-C");
        assert!(!c3.write_sram_in_background());
        assert!(c3.write_sram().is_err());
        c3.wait_history();
        assert_eq!(crate::save_history::list_entries(&hist, &g.dir, &g.battery_save()).len(), 2, "blocked session wrote no new history");
    }
}

/// PPSSPP's cheats (`Core::set_cheats`) with a core that boots and writes its cheat file as 2.0.2 does.
#[cfg(test)]
pub(crate) mod psp_cheat_tests {
    use super::*;
    use crate::testutil::TestDir;
    use std::collections::BTreeMap;

    const CHEAT_ENTRY: i32 = 8;
    const PLAYERS: &[u8] = b"_S ULUS-10000\n_C1 My own code\n_L 0x20000000 0x00000009\n";

    /// Every file and folder below `root` with its bytes and inode.
    fn tree(root: &Path) -> BTreeMap<PathBuf, (u64, Vec<u8>)> {
        use std::os::unix::fs::MetadataExt;
        let mut out = BTreeMap::new();
        let mut dirs = vec![root.to_path_buf()];
        while let Some(dir) = dirs.pop() {
            for e in std::fs::read_dir(dir).unwrap().flatten() {
                let m = e.path().symlink_metadata().unwrap();
                if m.is_dir() {
                    dirs.push(e.path());
                }
                out.insert(e.path(), (m.ino(), if m.is_file() { std::fs::read(e.path()).unwrap() } else { Vec::new() }));
            }
        }
        out
    }

    struct Psp {
        dir: TestDir,
        core: PathBuf,
        before: BTreeMap<PathBuf, (u64, Vec<u8>)>,
    }

    fn yes(_: &str) -> bool {
        true
    }

    fn codes(list: &[&str]) -> Vec<String> {
        list.iter().map(|c| c.to_string()).collect()
    }

    impl Psp {
        fn new(name: &str, defines: &[&str]) -> Psp {
            let dir = TestDir::new(&format!("psp-cheats-{name}"));
            let boot = include_str!("../tests/common/psp_boot.c");
            let source: String = boot.lines().filter(|l| !l.starts_with("void retro_cheat_")).map(|l| format!("{l}\n")).collect::<String>().replace("    enter(INIT);\n", "    enter(INIT);\n    take_files();\n");
            let source = source.replace("env(17, &changed);", "{ env(17, &changed); if (changed) read_options(); }");
            let source = source.replace("static void context_reset(void) {", "static void take_files(void);\nstatic void read_options(void);\nstatic void context_reset(void) {") + include_str!("../tests/common/psp_cheats.c");
            std::fs::write(dir.join("core.c"), source).unwrap();
            let core = dir.join("ppsspp_libretro.so");
            let out = std::process::Command::new("cc").args(["-shared", "-fPIC", "-w"]).args(defines).arg("-o").arg(&core).arg(dir.join("core.c")).arg("-lpthread").output().expect("a C compiler (cc)");
            assert!(out.status.success(), "cc: {}", String::from_utf8_lossy(&out.stderr));
            std::fs::write(dir.join("Game.iso"), b"game").unwrap();
            let saves = dir.join("saves");
            std::fs::create_dir_all(saves.join("PSP/Cheats")).unwrap();
            std::fs::create_dir_all(saves.join("PSP/SAVEDATA")).unwrap();
            std::fs::write(saves.join("PSP/Cheats/ULUS10000.ini"), PLAYERS).unwrap();
            let before = tree(&saves);
            Psp { dir, core, before }
        }

        fn load(&self) -> Core {
            Core::load(&self.core, &self.dir.join("Game.iso"), &self.dir, &self.dir.join("saves"), &[]).unwrap()
        }

        /// Loaded, booted and running.
        fn play(&self) -> Core {
            let core = self.load();
            self.boot(&core);
            core
        }

        fn boot(&self, core: &Core) {
            for _ in 0..200 {
                core.run(0);
                if core.boot_turn(std::time::Instant::now()) == Turn::Opened {
                    return;
                }
            }
            panic!("the stub never booted");
        }

        fn untouched(&self) {
            assert_eq!(tree(&self.dir.join("saves")), self.before, "the player's folder is as it was, to the inode");
        }
    }

    fn calls(core: &Core) -> u32 {
        unsafe { core.lib.get::<unsafe extern "C" fn(i32) -> u32>(b"psp_calls").unwrap()(CHEAT_ENTRY) }
    }

    fn works_by(core: &Core, text: &str) -> bool {
        let text = CString::new(text).unwrap();
        unsafe { core.lib.get::<unsafe extern "C" fn(*const c_char) -> i32>(b"psp_works_by").unwrap()(text.as_ptr()) != 0 }
    }

    fn number(core: &Core, name: &str) -> i32 {
        unsafe { core.lib.get::<unsafe extern "C" fn() -> i32>(name.as_bytes()).unwrap()() }
    }

    fn set(core: &Core, name: &str, value: i32) {
        unsafe { core.lib.get::<unsafe extern "C" fn(i32)>(name.as_bytes()).unwrap()(value) }
    }

    const ONE: &str = "0x20000010 0x00000001";
    const TWO: &str = "_L 0x20000020 0x00000002+_L 0x20000024 0x00000003";
    const THREE: &str = "0x20000030+0x00000004";

    #[test]
    fn an_unproven_psp_core_gets_no_cheat_call() {
        let _l = core_test_globals();
        let psp = Psp::new("unproven", &[]);
        let core = psp.play();
        // Built so that it would write past our file interface: only the list keeps the player's file.
        unsafe { core.lib.get::<unsafe extern "C" fn(i32)>(b"psp_own_way").unwrap()(1) };
        for wanted in [codes(&[ONE, TWO]), codes(&[]), codes(&[ONE]), codes(&[])] {
            let outcome = core.set_cheats(&wanted);
            assert_eq!(outcome, if wanted.is_empty() { CheatsSet::Off } else { CheatsSet::Locked });
            core.run(0);
        }
        assert_eq!(calls(&core), 0);
        psp.untouched();
        drop(core);

        // On the list, but it never took the file interface.
        let psp = Psp::new("no-interface", &["-DWITHOUT_VFS"]);
        let core = psp.play();
        assert_eq!(core.set_cheats_if(&codes(&[ONE]), yes), CheatsSet::Locked);
        assert_eq!(calls(&core), 0);
        psp.untouched();
    }

    #[test]
    fn a_changed_byte_takes_a_psp_core_off_the_list() {
        assert!(crate::cheats::psp_core_listed("cf6a3cc99fed1aad1ee94b4c44a2694a771a0a3cfbc6ef848c531b64e97766d6"));
        for other in ["cf6a3cc99fed1aad1ee94b4c44a2694a771a0a3cfbc6ef848c531b64e97766d7", "fc98ad2120a005b1aa877e23734d8e71ba8c5fdc0e1b81cd500c6fc9973333aa", "2.0.2", ""] {
            assert!(!crate::cheats::psp_core_listed(other), "{other:?}");
        }
    }

    #[test]
    fn the_last_psp_code_off_is_one_private_reset() {
        let _l = core_test_globals();
        let psp = Psp::new("last-off", &[]);
        let core = psp.load();
        assert_eq!(core.set_cheats_if(&codes(&[ONE]), yes), CheatsSet::Waits, "its game doesn't run yet");
        assert!(!core.cheats_due());
        psp.boot(&core);
        assert!(core.cheats_due(), "now it does");
        assert_eq!(core.set_cheats_if(&[], yes), CheatsSet::Off);
        assert_eq!(calls(&core), 0, "nothing was given, so nothing is taken back");

        assert_eq!(core.set_cheats_if(&codes(&[ONE, TWO, THREE]), yes), CheatsSet::On);
        assert_eq!(calls(&core), 4, "one reset, three codes");
        for line in ["_L 0x20000010 0x00000001\n", "_L 0x20000020 0x00000002\n_L 0x20000024 0x00000003\n", "_L 0x20000030 0x00000004\n"] {
            assert!(works_by(&core, line), "{line:?} is lost");
        }
        assert!(!works_by(&core, "My own code"), "the player's file rests");
        psp.untouched();

        // Off right after a Load: the core takes the moment up first.
        let gate = core.gate.clone().unwrap();
        gate.hand_over();
        assert_eq!(core.set_cheats_if(&[], yes), CheatsSet::Waits);
        assert_eq!((calls(&core), core.cheats_due()), (4, false));
        gate.reopen();
        assert!(core.cheats_due());

        assert_eq!(core.set_cheats_if(&[], yes), CheatsSet::Off);
        assert_eq!(calls(&core), 5, "exactly one reset");
        assert!(works_by(&core, "_S ULUS10000\n") && !works_by(&core, "_L "), "no code is left");
        assert_eq!(core.set_cheats_if(&[], yes), CheatsSet::Off);
        assert_eq!(calls(&core), 5, "and no other");
        // On again in the same game.
        assert_eq!(core.set_cheats_if(&codes(&[THREE]), yes), CheatsSet::On);
        assert!(works_by(&core, "0x00000004") && !works_by(&core, "0x00000001"));
        psp.untouched();
        let left = crate::vfs::private_cheats().unwrap();
        assert_eq!(left.len(), 1);
        drop(core);
        assert!(crate::vfs::private_cheats().unwrap().is_empty(), "nothing stays in the temporary folder");
    }

    #[test]
    fn a_half_given_psp_code_is_unclear_until_a_new_start() {
        let _l = core_test_globals();
        let psp = Psp::new("half", &[]);
        let core = psp.play();
        // The second code leads the core out of its cheat folder, which is refused.
        assert_eq!(core.set_cheats_if(&codes(&[ONE, "0xE5CA9E00 0x00000001", THREE]), yes), CheatsSet::Unclear);
        let given = calls(&core);
        assert_eq!(given, 3, "the reset and two codes; the third isn't given any more");
        assert!(core.cheats_unclear() && core.cheats_turned_unclear() && !core.cheats_turned_unclear(), "said once");
        let first = crate::vfs::private_cheats().unwrap();
        assert!(first.iter().any(|f| String::from_utf8_lossy(f).contains("0x20000010")), "the first code goes on working");
        for wanted in [codes(&[]), codes(&[ONE]), codes(&[])] {
            assert_eq!(core.set_cheats_if(&wanted, yes), CheatsSet::Unclear, "never called off");
        }
        assert_eq!(calls(&core), given, "not one more call");
        psp.untouched();
        drop(core);

        let core = psp.play();
        assert!(!core.cheats_unclear());
        assert_eq!(core.set_cheats_if(&[], yes), CheatsSet::Off);
        assert_eq!(calls(&core), 0);
        assert!(!crate::vfs::cheats_redirected(), "without codes the player's own file counts again");
        psp.untouched();
    }

    #[test]
    fn a_refusal_later_in_the_game_makes_working_psp_codes_unclear() {
        let _l = core_test_globals();
        let psp = Psp::new("later", &[]);
        let core = psp.play();
        assert_eq!(core.set_cheats_if(&codes(&[ONE]), yes), CheatsSet::On);
        assert!(!core.cheats_turned_unclear());
        unsafe { core.lib.get::<unsafe extern "C" fn(*const c_char)>(b"psp_disc").unwrap()(c"../../SAVEDATA/X".as_ptr()) };
        works_by(&core, "");
        assert!(core.cheats_turned_unclear());
        assert_eq!(core.set_cheats_if(&[], yes), CheatsSet::Unclear);
        assert_eq!(calls(&core), 2);
        psp.untouched();
    }

    #[test]
    fn psp_codes_that_dont_arrive_whole_are_all_taken_back() {
        let _l = core_test_globals();
        let psp = Psp::new("incomplete", &[]);
        let core = psp.play();
        assert_eq!(core.set_cheats_if(&codes(&[ONE, "0xD10BF011 0x00000001"]), yes), CheatsSet::Incomplete);
        assert_eq!(calls(&core), 4, "reset, two codes, reset");
        assert!(!works_by(&core, "_L "));
        assert_eq!(core.set_cheats_if(&codes(&[ONE]), yes), CheatsSet::Incomplete);
        assert_eq!(core.set_cheats_if(&[], yes), CheatsSet::Off);
        assert_eq!(calls(&core), 4, "no other hand-over in this process");
        psp.untouched();
    }

    #[test]
    fn psp_codes_chosen_before_the_start_keep_the_players_file_out_from_the_first_frame() {
        let _l = core_test_globals();
        let psp = Psp::new("ahead", &[]);
        cheats_at_start();
        let core = psp.load();
        assert!(!crate::vfs::cheats_redirected(), "not on the list: the player's own file is read as ever");
        assert!(works_by(&core, "My own code"));
        psp.boot(&core);
        drop(core);
        cheats_at_start_if(yes);
        let core = psp.load();
        assert!(crate::vfs::cheats_redirected());
        assert!(!works_by(&core, "My own code"));
        assert_eq!(calls(&core), 0);
        psp.boot(&core);
        assert_eq!(core.set_cheats_if(&codes(&[ONE]), yes), CheatsSet::On);
        psp.untouched();
        drop(core);
        // Said for one start only.
        let core = psp.play();
        assert!(!crate::vfs::cheats_redirected());
        drop(core);
    }

    /// PPSSPP's own switch for cheats, off by default: on as long as codes are, whatever the player's option says, and unseen.
    #[test]
    fn psp_codes_switch_the_cores_cheats_on_only_while_they_are_on() {
        let _l = core_test_globals();
        let psp = Psp::new("option", &[]);
        let core = psp.play();
        let shown = || core.options_snapshot().1.iter().find(|o| o.key == PSP_CHEATS_OPTION).unwrap().current.clone();
        let given = || {
            core.run(0);
            number(&core, "psp_cheats_on") != 0
        };
        assert_eq!((given(), core.set_cheats(&codes(&[ONE]))), (false, CheatsSet::Locked));
        assert!(!given(), "nothing for a core that isn't given codes");
        assert_eq!(core.set_cheats_if(&codes(&[ONE]), yes), CheatsSet::On);
        assert_eq!((given(), shown().as_str()), (true, "disabled"));
        assert_eq!(core.set_cheats_if(&[], yes), CheatsSet::Off);
        assert!(!given());
        // The player's own choice comes back.
        assert!(core.set_option(PSP_CHEATS_OPTION, "enabled"));
        assert!(given());
        assert_eq!(core.set_cheats_if(&codes(&[ONE]), yes), CheatsSet::On);
        assert!(given());
        assert!(core.set_option(PSP_CHEATS_OPTION, "disabled"));
        assert!(given(), "the codes are on");
        assert_eq!(core.set_cheats_if(&[], yes), CheatsSet::Off);
        assert!(!given());
    }

    /// A boot that never said it is ready: after its time the player may ask it for things, but nobody knows of a game yet.
    #[test]
    fn a_psp_core_that_never_showed_to_run_gets_no_codes() {
        let _l = core_test_globals();
        let psp = Psp::new("timed-out", &[]);
        let core = psp.load();
        set(&core, "psp_no_sound", 1);
        let began = std::time::Instant::now();
        for _ in 0..60 {
            core.run(0);
            assert_eq!(core.boot_turn(began), Turn::Going);
        }
        assert_eq!(core.boot_turn(began + crate::resume_gate::BOOT_LIMIT), Turn::TimedOut { handed: false });
        assert!(core.may_report());
        assert_eq!(core.set_cheats_if(&codes(&[ONE]), yes), CheatsSet::Waits);
        core.run(0);
        core.boot_turn(began + crate::resume_gate::BOOT_LIMIT);
        assert_eq!((core.cheats_due(), calls(&core)), (false, 0));
        set(&core, "psp_no_sound", 0);
        for _ in 0..5 {
            core.run(0);
            core.boot_turn(began + crate::resume_gate::BOOT_LIMIT);
        }
        assert!(core.cheats_due(), "it runs after all");
        assert_eq!(core.set_cheats_if(&codes(&[ONE]), yes), CheatsSet::On);
        psp.untouched();
    }

    #[test]
    fn a_reset_that_leaves_psp_codes_behind_is_unclear() {
        let _l = core_test_globals();
        let psp = Psp::new("full", &[]);
        let core = psp.play();
        assert_eq!(core.set_cheats_if(&codes(&[ONE]), yes), CheatsSet::On);
        set(&core, "psp_full", 1);
        assert_eq!(core.set_cheats_if(&[], yes), CheatsSet::Unclear);
        assert_eq!(calls(&core), 3, "one reset, not tried again");
        set(&core, "psp_full", 0);
        assert_eq!(core.set_cheats_if(&[], yes), CheatsSet::Unclear);
        assert_eq!(calls(&core), 3);
        psp.untouched();
    }

    #[test]
    fn a_psp_core_that_ends_in_a_cheat_call_is_called_no_more() {
        let _l = core_test_globals();
        let psp = Psp::new("ends", &[]);
        let core = psp.play();
        unsafe { core.lib.get::<unsafe extern "C" fn(i32, i32, i32)>(b"psp_ends").unwrap()(CHEAT_ENTRY, 2, 0) };
        assert_ne!(core.set_cheats_if(&codes(&[ONE, TWO]), yes), CheatsSet::On);
        assert!(core.ended());
        core.set_cheats_if(&[], yes);
        assert_eq!((calls(&core), number(&core, "psp_late")), (2, 0), "the reset, and the code it ended in");
    }

    #[test]
    fn a_core_without_a_cheat_file_is_reset_once_too() {
        let _l = core_test_globals();
        let dir = TestDir::new("cheats-other-core");
        std::fs::write(dir.join("Game.gb"), b"game").unwrap();
        let source = "static unsigned calls; unsigned cheat_calls(void) { return calls; }\nvoid retro_cheat_reset(void) { calls++; }\nvoid retro_cheat_set(unsigned i, bool on, const char *c) { calls++; }\n";
        std::fs::write(dir.join("stub.c"), format!("{}{source}", resume_tests::STUB)).unwrap();
        let path = dir.join("other_libretro.so");
        assert!(std::process::Command::new("cc").args(["-shared", "-fPIC", "-w", "-o"]).arg(&path).arg(dir.join("stub.c")).status().unwrap().success());
        let core = Core::load(&path, &dir.join("Game.gb"), &dir, &dir, &[]).unwrap();
        let calls = || unsafe { core.lib.get::<unsafe extern "C" fn() -> u32>(b"cheat_calls").unwrap()() };
        assert_eq!((core.set_cheats(&[]), calls()), (CheatsSet::Off, 0));
        assert_eq!((core.set_cheats(&codes(&["01FF57D8"])), calls()), (CheatsSet::On, 2));
        assert_eq!((core.set_cheats(&[]), calls()), (CheatsSet::Off, 3));
        assert_eq!((core.set_cheats(&[]), calls()), (CheatsSet::Off, 3));
    }

    /// A stand-in for YabaSanshiro and Yabause: it reads a code as their `CheatAddARCode` does and notes what it
    /// understood. Like YabaSanshiro's it has no list before `stub_graphics` (its first `context_reset`), and `stub_left`
    /// says how many codes it still had when it was reset.
    fn saturn_stand_in(dir: &TestDir, name: &str) -> Core {
        let source = r#"
static char got[512]; static unsigned count, left; static int graphics;
void stub_graphics(void) { graphics = 1; }
unsigned stub_left(void) { return left; }
const char *cheats_got(void) { return got; }
void retro_cheat_reset(void) { got[0] = 0; count = 0; }
void retro_cheat_set(unsigned i, bool on, const char *code) {
    unsigned long address = 0; unsigned short value = 0;
#ifdef NEEDS_GRAPHICS
    if (!graphics) return;
#endif
    sscanf(code, "%08lX %04hX", &address, &value);
    sprintf(got + strlen(got), "%08lX=%04X;", address, value);
    count++;
}
"#;
        std::fs::write(dir.join("Game.gb"), b"game").unwrap();
        let stub = resume_tests::STUB.replace("void retro_reset(void) {", "static void note_left(void);\nvoid retro_reset(void) {\n    note_left();");
        std::fs::write(dir.join("stub.c"), format!("{stub}{source}static void note_left(void) {{ left = count; }}\n")).unwrap();
        let path = dir.join(&format!("{name}_libretro.so"));
        let mut cc = std::process::Command::new("cc");
        cc.args(["-shared", "-fPIC", "-w"]).arg(format!("-DLIB_NAME=\"{name}\""));
        if name == "YabaSanshiro" {
            cc.arg("-DNEEDS_GRAPHICS");
        }
        assert!(cc.arg("-o").arg(&path).arg(dir.join("stub.c")).status().unwrap().success());
        Core::load(&path, &dir.join("Game.gb"), dir, dir, &[]).unwrap()
    }

    /// A stand-in for bsnes and bsnes-hd: as their `decodeSNES` it takes one code per call, in lower case, and
    /// drops anything else without a word.
    fn bsnes_stand_in(dir: &TestDir, name: &str) -> Core {
        let source = r#"
static char got[512];
const char *cheats_got(void) { return got; }
void retro_cheat_reset(void) { got[0] = 0; }
void retro_cheat_set(unsigned i, bool on, const char *code) {
    size_t n = strlen(code);
    const char *mark = n == 8 ? "........" : n == 9 && code[4] == '-' ? "....-...." : n == 9 && code[6] == '=' ? "......=.." : NULL;
    if (!mark) return;
    for (size_t at = 0; at < n; at++)
        if (mark[at] == '.' && !strchr("0123456789abcdef", code[at])) return;
    strcat(got, code); strcat(got, ";");
}
"#;
        std::fs::write(dir.join("Game.gb"), b"game").unwrap();
        std::fs::write(dir.join("stub.c"), format!("{}{source}", resume_tests::STUB)).unwrap();
        let path = dir.join("bsnes_libretro.so");
        let mut cc = std::process::Command::new("cc");
        cc.args(["-shared", "-fPIC", "-w"]).arg(format!("-DLIB_NAME=\"{name}\""));
        assert!(cc.arg("-o").arg(&path).arg(dir.join("stub.c")).status().unwrap().success());
        Core::load(&path, &dir.join("Game.gb"), dir, dir, &[]).unwrap()
    }

    #[test]
    fn bsnes_gets_every_snes_code_the_way_it_reads_one() {
        let _l = core_test_globals();
        // Joined and in capitals, as most of the database is; Game Genie; the database's `ADDRESS:VALUE`.
        let list = codes(&["7E0DBF63+7E0019AB", "DD32-6DAD", "7E0DBE:0F"]);
        for name in ["bsnes", "bsnes-hd beta"] {
            let dir = TestDir::new("cheats-bsnes");
            let core = bsnes_stand_in(&dir, name);
            assert_eq!(core.set_cheats(&list), CheatsSet::On);
            assert_eq!(got(&core), "7e0dbf63;7e0019ab;dd32-6dad;7e0dbe=0f;", "{name}");
        }
    }

    /// The graphics a hardware core's player makes before the first frame.
    fn graphics(core: &Core) {
        let ready = unsafe { *core.lib.get::<unsafe extern "C" fn()>(b"stub_graphics").unwrap() };
        core.first_context().unwrap().start(|| unsafe { ready() }).unwrap();
    }

    fn got(core: &Core) -> String {
        let got = unsafe { std::ffi::CStr::from_ptr(core.lib.get::<unsafe extern "C" fn() -> *const std::ffi::c_char>(b"cheats_got").unwrap()()) };
        got.to_string_lossy().into_owned()
    }

    #[test]
    fn a_saturn_core_gets_every_pair_of_a_code_with_its_whole_value() {
        let _l = core_test_globals();
        let list = codes(&["1605C942+270F", "160E1000+0001+160E1002+0002", "160b9cb200fb+160be37e00fb", "36017CD907"]);
        let pairs = "1605C942=270F;160E1000=0001;160E1002=0002;160B9CB2=00FB;160BE37E=00FB;36017CD9=0007;";
        for name in ["YabaSanshiro", "Yabause"] {
            let dir = TestDir::new("cheats-saturn-core");
            let core = saturn_stand_in(&dir, name);
            if name == "YabaSanshiro" {
                graphics(&core);
            }
            assert_eq!(core.set_cheats(&list), CheatsSet::On);
            assert_eq!(got(&core), pairs, "{name}");
        }
        // Any other core gets each code as the database writes it.
        let dir = TestDir::new("cheats-saturn-other");
        let core = saturn_stand_in(&dir, "Other");
        assert_eq!(core.set_cheats(&list), CheatsSet::On);
        assert_eq!(got(&core), "1605C942=0270;160E1000=0000;160B9CB2=00FB;36017CD9=0007;");
    }

    #[test]
    fn yabasanshiro_gets_its_cheats_once_its_graphics_are_there() {
        let _l = core_test_globals();
        let dir = TestDir::new("cheats-saturn-late");
        let core = saturn_stand_in(&dir, "YabaSanshiro");
        let list = codes(&["1605C942+270F"]);
        assert_eq!((core.set_cheats(&list), core.cheats_due()), (CheatsSet::Waits, false), "it would drop them now");
        graphics(&core);
        assert!(core.cheats_due(), "now it takes them");
        assert_eq!((core.set_cheats(&list), core.cheats_due()), (CheatsSet::On, false));
        assert_eq!(got(&core), "1605C942=270F;");
    }

    #[test]
    fn yabause_is_emptied_before_a_restart_and_given_its_cheats_again() {
        let _l = core_test_globals();
        let dir = TestDir::new("cheats-saturn-reset");
        let mut core = saturn_stand_in(&dir, "Yabause");
        let list = codes(&["1605C942+270F+1605C944+270F"]);
        assert_eq!(core.set_cheats(&list), CheatsSet::On);
        core.restart();
        let left = unsafe { core.lib.get::<unsafe extern "C" fn() -> u32>(b"stub_left").unwrap()() };
        assert_eq!((left, core.cheats_due()), (0, true), "codes left in a list it makes anew");
    }

    /// The way of a Saturn cheat on Android: the handheld view's list, the player's page, the switch, the core.
    #[test]
    fn a_saturn_cheat_goes_from_android_s_database_to_the_core() {
        let _l = core_test_globals();
        let dir = TestDir::new("cheats-saturn-android");
        let data = dir.join("data");
        let pack = crate::cheat_data::android_pack(&data);
        std::fs::create_dir_all(pack.parent().unwrap()).unwrap();
        let file = b"cheat0_desc = \"Money\"\ncheat0_code = \"1605C942+270F+1605C944+270F\"\n".to_vec();
        std::fs::write(&pack, crate::cheat_pack::build(&[("Sega - Saturn", vec![("Game.cht".into(), file)])])).unwrap();
        let core = saturn_stand_in(&dir, "YabaSanshiro");
        assert!(crate::cheats::android_player_core(&core.name), "the player has a Cheats page for it");
        graphics(&core);
        let text = crate::android_handheld::launch_cheats(&data, "saturn", &dir.join("Game.chd"), false);
        let mut menu = crate::cheats::CheatMenu::from_text("saturn", dir.join("on.json"), &text).expect("a Cheats page");
        assert!(menu.press(0));
        assert_eq!(core.set_cheats(&menu.codes()), CheatsSet::On);
        assert_eq!(got(&core), "1605C942=270F;1605C944=270F;");
    }
}

#[cfg(test)]
mod ffi_tests {
    //! The host side of the libretro ABI against a stub core built from C here: what a core may do with
    //! the pointers and sizes it gets, and what it may hand us.
    use super::*;
    use crate::testutil::TestDir;

    const STUB: &str = r#"
#include <stdbool.h>
#include <stddef.h>
#include <string.h>
#include <sys/mman.h>
#include <unistd.h>
typedef bool (*env_t)(unsigned, void *);
typedef void (*video_t)(const void *, unsigned, unsigned, size_t);
struct info { const char *name, *version, *exts; bool need_fullpath, block_extract; };
struct av { unsigned bw, bh, mw, mh; float aspect; double fps, rate; };
struct var { const char *key, *value; };
static env_t env;
static video_t video;
static struct var vars[] = { { "stub_speed", "Speed; slow|fast|turbo" }, { "gpsp_rtc_time_source", "RTC Time Source; deterministic|system" }, { NULL, NULL } };
void retro_set_environment(env_t f) { env = f; }
struct mic_api {
    unsigned version;
    void *(*open)(const unsigned *);
    void (*close)(void *);
    bool (*params)(void *, unsigned *);
    bool (*set)(void *, bool);
    bool (*get)(void *);
    int (*read)(void *, short *, size_t);
};
int stub_mic(short *pcm, size_t count) {
    struct mic_api api = { .version = 1 };
    if (!env(75 | 0x10000, &api)) return -1;
    unsigned rate = 48000, actual = 0;
    void *mic = api.open(&rate);
    if (!mic || !api.params(mic, &actual) || actual != rate || api.get(mic)) return -2;
    if (!api.set(mic, true) || !api.get(mic)) return -3;
    int n = api.read(mic, pcm, count);
    api.close(mic);
    return n;
}
void retro_set_video_refresh(video_t f) { video = f; }
typedef size_t (*batch_t)(const short *, size_t);
static batch_t batch;
void retro_set_audio_sample(void *f) {}
void retro_set_audio_sample_batch(batch_t f) { batch = f; }
void retro_set_input_poll(void *f) {}
typedef short (*input_t)(unsigned, unsigned, unsigned, unsigned);
static input_t input;
void retro_set_input_state(input_t f) { input = f; }
/* Couch co-op: the ports the host plugged pads into, and what a port reads. */
static unsigned plugged[8] = { 99, 99, 99, 99, 99, 99, 99, 99 };
void retro_set_controller_port_device(unsigned port, unsigned device) { if (port < 8) plugged[port] = device; }
unsigned stub_plugged(unsigned port) { return plugged[port]; }
short stub_read(unsigned port, unsigned device, unsigned index, unsigned id) { return input(port, device, index, id); }
struct ctype { const char *desc; unsigned id; };
struct cinfo { const struct ctype *types; unsigned num; };
bool stub_controller_info(void) {
    static const struct ctype pads[2] = { { "RetroPad", 1 }, { "DualShock", 517 } };
    static const struct ctype plain[1] = { { "Gamepad", 1 } };
    static const struct cinfo info[4] = { { pads, 2 }, { pads, 2 }, { plain, 1 }, { NULL, 0 } };
    return env(35, (void *)info);
}
void retro_init(void) {}
void retro_deinit(void) {}
void retro_get_system_info(struct info *i) { memset(i, 0, sizeof *i); i->name = "stub"; i->exts = "gb"; i->need_fullpath = true; }
void retro_get_system_av_info(struct av *a) { memset(a, 0, sizeof *a); a->bw = a->mw = 160; a->bh = a->mh = 144; a->fps = 60; a->rate = 48000; }
bool retro_load_game(const void *g) { return env(16, vars); }
void retro_unload_game(void) {}
static unsigned char state[80];
void retro_reset(void) { memset(state, 0, sizeof state); }
/* GET_AUDIO_VIDEO_ENABLE as the core saw it during its last frame and its last serialize/unserialize (-1: not answered). */
static int av_run = -1, av_state = -1;
static int ask_av(void) { int f = -1; return env(47 | 0x10000, &f) ? f : -1; }
static unsigned char pixels[160 * 144 * 2];
/* PPSSPP (stub_upper_bound): until its renderer is up, three frames here, the size is a fixed placeholder and
   retro_serialize refuses; an unserialize then is kept and applied when the renderer is up. After that the size is the
   measured state rounded up, `bound_size`. The state is a header ("PSPS", length) and the machine, zero-padded to the
   size; the core refuses what has no header. */
static int upper_bound, frames_run, deferred;
static size_t bound_size = 41943040;
static unsigned char kept[8 + sizeof state];
static int ready(void) { return frames_run >= 3; }
static int apply_bound(const void *d, size_t n) {
    if (n < sizeof kept || memcmp(d, "PSPS", 4)) return 0;
    memcpy(state, (const char *)d + 8, sizeof state);
    return 1;
}
void stub_upper_bound(void) { upper_bound = 1; }
void stub_bound_size(size_t n) { bound_size = n; }
int stub_deferred(void) { return deferred; }
void retro_run(void) {
    static const short tone[4] = { 1, 2, 3, 4 };
    av_run = ask_av();
    frames_run++;
    if (upper_bound && deferred && ready()) { deferred = 0; apply_bound(kept, sizeof kept); }
    /* The game moves on one step a frame (in its state), and shows how far it is in its first pixel. */
    state[0]++;
    pixels[0] = state[0];
    /* Draws and plays whatever it is told, as a core that doesn't ask would. */
    video(pixels, 160, 144, 320);
    if (batch) batch(tone, 2);
}
int stub_av_run(void) { return av_run; }
int stub_av_state(void) { return av_state; }
static bool variable_size;
/* Flycast: the size it reports moves with the machine (53 MB at the start, 36 MB at quit), and a state that grew since the
   size was asked is refused by retro_serialize. */
static size_t extra, asked_extra;
void stub_size_shrinks(void) { extra = 0; }
void stub_size_grows(void) { extra = 40; }
void stub_grows_after_asked(void) { asked_extra = 40; }
static size_t serialize_n;
size_t stub_serialize_calls(void) { return serialize_n; }
static size_t size_calls;
size_t stub_size_calls(void) { return size_calls; }
size_t retro_serialize_size(void) { size_calls++; if (upper_bound) return ready() ? bound_size : 134217728; size_t n = sizeof state + extra; if (asked_extra) { extra = asked_extra; asked_extra = 0; } return n; }
bool retro_serialize(void *d, size_t n) {
    serialize_n++;
    av_state = ask_av();
    if (upper_bound) {
        if (!ready() || n < bound_size) return false;
        memset(d, 0, n); memcpy(d, "PSPS", 4); ((unsigned *)d)[1] = sizeof state; memcpy((char *)d + 8, state, sizeof state);
        return true;
    }
    if (n < sizeof state + extra) return false; memset(d, 0, n); memcpy(d, state, sizeof state); return true; }
/* Trusts the size, as many cores do; only a core with states of varying size reads fewer bytes. */
static size_t last_n, calls_n;
size_t stub_last_unserialize_len(void) { return last_n; }
size_t stub_unserialize_calls(void) { return calls_n; }
bool retro_unserialize(const void *d, size_t n) {
    last_n = n; calls_n++; av_state = ask_av();
    if (upper_bound) {
        if (!ready()) { if (n >= sizeof kept) memcpy(kept, d, sizeof kept); deferred = 1; return true; }
        return apply_bound(d, n);
    }
    memcpy(state, d, variable_size && n < sizeof state ? n : sizeof state); return true; }
/* gpSP's clock selection: deterministic base is in the moment, time source is a frontend option.
   The injected wall clock avoids sleeping and crossing a real second in the regression. */
static unsigned wall_time = 1000;
void stub_wall_time(unsigned now) { wall_time = now; }
unsigned stub_cartridge_time(void) {
    struct var v = { "gpsp_rtc_time_source", NULL };
    if (env(15, &v) && v.value && !strcmp(v.value, "system")) return wall_time;
    return state[0];
}
/* Test hooks. */
typedef void (*log_t)(unsigned, const char *, ...);
void stub_log(unsigned level, const char *long_text) {
    struct { log_t log; } cb;
    if (!env(27, &cb)) return;
    if (long_text) cb.log(level, "%s", long_text);
    else cb.log(level, "%s %d %.2f %d %d %d %ld %s|\n", "text", 1, 2.5, 3, 4, 5, 6L, "seventh");
}
void stub_variable_size(void) { unsigned long long quirks = 1 << 2; variable_size = true; env(44, &quirks); }
/* ENDIAN_DEPENDENT only: says nothing about the size. */
void stub_endian_quirk(void) { unsigned long long quirks = 1 << 5; env(44, &quirks); }
/* Reads its own length, as DOSBox Pure does, without telling the host. */
void stub_quietly_variable(void) { variable_size = true; }
const char *stub_get(const char *key) { struct var v = { key, NULL }; return env(15, &v) ? v.value : NULL; }
void stub_declare(void) { env(16, vars); }
bool stub_updated(void) { bool u = false; env(17, &u); return u; }
typedef void (*frame_time_t)(long long);
static long long last_usec = -1;
static void on_frame_time(long long usec) { last_usec = usec; }
bool stub_frame_time(void) { struct { frame_time_t cb; long long reference; } ft = { on_frame_time, 16667 }; return env(21, &ft); }
long long stub_last_usec(void) { return last_usec; }
/* RetroAchievements: work RAM through retro_get_memory_data, and a memory map lent for the call only. */
static unsigned char wram[0x800];
void *retro_get_memory_data(unsigned id) { return id == 2 ? wram : NULL; }
size_t retro_get_memory_size(unsigned id) { return id == 2 ? sizeof wram : 0; }
void *stub_wram(void) { return wram; }
/* The fixed per-call buffer of Snes9x, Nestopia and PicoDrive; keep the submitted codes to prove a long group loses nothing. */
static char applied_cheats[8192];
static bool cheat_overflow;
void retro_cheat_reset(void) { applied_cheats[0] = 0; cheat_overflow = false; }
void retro_cheat_set(unsigned i, bool on, const char *code) {
    (void)i; if (!on) return;
    if (strlen(code) >= 256) cheat_overflow = true;
    if (applied_cheats[0]) strcat(applied_cheats, "+");
    strncat(applied_cheats, code, sizeof applied_cheats - strlen(applied_cheats) - 1);
}
const char *stub_cheats(void) { return applied_cheats; }
bool stub_cheat_overflow(void) { return cheat_overflow; }
struct desc { unsigned long long flags; void *ptr; size_t offset, start, select, disconnect, len; const char *addrspace; };
bool stub_memory_map(void) {
    struct desc d[2] = { { 0, wram, 0, 0, 0, 0, 0x400, "W" }, { 0, wram + 0x400, 0, 0x6000, 0, 0, 0x400, NULL } };
    struct { const struct desc *d; unsigned n; } map = { d, 2 };
    bool ok = env(36 | 0x10000, &map);
    memset(d, 0xee, sizeof d);
    return ok;
}
bool stub_supports_achievements(void) { bool yes = true; return env(42 | 0x10000, &yes); }
/* A frame whose last line is only as long as the picture, right before an unmapped page. */
void stub_frame(unsigned w, unsigned h, size_t pitch, unsigned bpp) {
    unsigned format = bpp == 4 ? 1 : 2;
    env(10, &format);
    size_t page = (size_t)sysconf(_SC_PAGESIZE), need = (h - 1) * pitch + w * bpp, span = (need + page - 1) / page * page;
    unsigned char *m = mmap(NULL, span + page, PROT_READ | PROT_WRITE, MAP_PRIVATE | MAP_ANON, -1, 0);
    mprotect(m + span, page, PROT_NONE);
    unsigned char *buf = m + span - need;
    for (size_t i = 0; i < need; i++) buf[i] = (unsigned char)i;
    video(buf, w, h, pitch);
    munmap(m, span + page);
}
"#;

    fn globals() -> std::sync::MutexGuard<'static, ()> {
        crate::hw_render::TEST_GLOBALS.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The stub core in a folder of its own (a core's globals are per file), removed afterwards.
    struct Stub {
        dir: crate::testutil::TestDir,
        core: PathBuf,
    }

    impl Stub {
        fn new(name: &str) -> Stub {
            let dir = TestDir::new(&format!("ffi-{name}"));
            std::fs::write(dir.join("stub.c"), STUB).unwrap();
            let core = dir.join("stub_libretro.so");
            let out = std::process::Command::new("cc")
                .args(["-shared", "-fPIC", "-o"])
                .arg(&core)
                .arg(dir.join("stub.c"))
                .output()
                .expect("the FFI tests build a stub core and need a C compiler (cc)");
            assert!(out.status.success(), "cc: {}", String::from_utf8_lossy(&out.stderr));
            Stub { dir, core }
        }

        fn load(&self) -> Core {
            Core::load(&self.core, &self.dir.join("Game.gb"), &self.dir, &self.dir, &[]).unwrap()
        }
    }


    /// One of the stub's test hooks.
    unsafe fn hook<T: Copy>(core: &Core, name: &str) -> T {
        *core.lib.get::<T>(name.as_bytes()).unwrap()
    }

    /// Allocates strings of the sizes involved, so freed memory gets reused.
    fn churn() -> Vec<CString> {
        (0..4096).map(|i| CString::new(["XXXX", "YYYYY", "ZZZZZZ"][i % 3]).unwrap()).collect()
    }

    #[test]
    fn clock_regression_gpsp_old_deterministic_moment_follows_wall_time() {
        let _l = globals();
        let stub = Stub::new("gpsp-clock");
        let gpsp = stub.dir.join("gpsp_libretro.so");
        std::fs::copy(&stub.core, &gpsp).unwrap();
        let old = {
            let core = Core::load(&gpsp, &stub.dir.join("Game.gba"), &stub.dir, &stub.dir,
                &[("gpsp_rtc_time_source", "deterministic")]).unwrap();
            core.save_state().unwrap()
        };
        let mut core = Core::load(&gpsp, &stub.dir.join("Game.gba"), &stub.dir, &stub.dir, &[]).unwrap();
        unsafe {
            let now: unsafe extern "C" fn(u32) = hook(&core, "stub_wall_time");
            let clock: unsafe extern "C" fn() -> u32 = hook(&core, "stub_cartridge_time");
            now(2000);
            core.load_state(&old).expect("existing deterministic moment still loads");
            assert_eq!(clock(), 2000, "Continue includes time while the game was off");
            now(2600);
            core.load_state(&old).unwrap();
            assert_eq!(clock(), 2600, "loading that same slot later cannot freeze the clock again");
            core.run(0);
            assert_ne!(core.save_state().unwrap()[0], 0, "the game has progressed");
            now(3200);
            core.restart();
            assert_eq!(core.save_state().unwrap()[0], 0, "Start over really resets the game");
            assert_eq!(clock(), 3200, "Start over resets the console, not the cartridge's real clock");
            now(3800);
            core.load_state(&old).unwrap();
            assert_eq!(clock(), 3800, "Continue from an old slot after Start over still follows wall time");
        }
    }

    #[test]
    fn input_diagnostics_observe_what_the_loaded_core_actually_reads() {
        let _l=globals();let stub=Stub::new("input-probe");let core=stub.load();
        core.input_probe(true);core.run(1<<3);
        unsafe {
            let read:unsafe extern "C" fn(u32,u32,u32,u32)->i16=hook(&core,"stub_read");
            assert_eq!(read(0,DEVICE_JOYPAD,0,3),1);
            assert_eq!(read(0,DEVICE_JOYPAD,0,JOYPAD_MASK),8);
            read(1,DEVICE_JOYPAD,0,3);
        }
        assert_eq!(core.take_input_probe(),(2,8),"Start reached the actual C core's callback");
        assert_eq!(core.take_input_probe(),(0,0),"reading a diagnostic interval resets only its observations");
        core.input_probe(false);
        unsafe {let read:unsafe extern "C" fn(u32,u32,u32,u32)->i16=hook(&core,"stub_read");assert_eq!(read(0,DEVICE_JOYPAD,0,3),1);}
        assert_eq!(core.take_input_probe(),(0,0),"normal playback does not collect callback diagnostics");
    }

    #[test]
    fn long_snes_cheat_groups_apply_every_code_without_overflowing_the_core() {
        let _l = globals();
        let stub = Stub::new("long-cheats");
        let mut core = stub.load();
        for name in ["Snes9x", "Nestopia", "PicoDrive"] {
            core.name = name.into();
            let code = vec!["7E1F8A03"; 40].join("+");
            core.set_cheats(std::slice::from_ref(&code));
            unsafe {
                let applied: unsafe extern "C" fn() -> *const c_char = hook(&core, "stub_cheats");
                let overflow: unsafe extern "C" fn() -> bool = hook(&core, "stub_cheat_overflow");
                assert!(!overflow(), "{name}: a database group must never overflow the core's 256-byte buffer");
                assert_eq!(CStr::from_ptr(applied()).to_str().unwrap(), code, "every member of the cheat remains active");
                core.set_cheats(&[]);
                assert_eq!(CStr::from_ptr(applied()).to_bytes(), b"", "All off clears every member too");
            }
        }
    }

    #[test]
    fn a_cheat_too_long_for_the_core_s_buffer_is_left_out() {
        let _l = globals();
        let stub = Stub::new("over-long-cheat");
        let mut core = stub.load();
        core.name = "PicoDrive".into();
        let long = "F".repeat(300);
        core.set_cheats(&[format!("FF0000:0001+{long}+FF0002:0002"), long.clone()]);
        unsafe {
            let applied: unsafe extern "C" fn() -> *const c_char = hook(&core, "stub_cheats");
            let overflow: unsafe extern "C" fn() -> bool = hook(&core, "stub_cheat_overflow");
            assert!(!overflow(), "never more than the buffer holds");
            assert_eq!(CStr::from_ptr(applied()).to_str().unwrap(), "FF0000:0001+FF0002:0002");
        }
    }

    /// B6: libretro lets a core keep the string GET_VARIABLE returned (many compare it with the next one, or
    /// read it later). A change from the pause menu, or the core declaring its options again, must not free it.
    #[test]
    fn option_values_handed_to_the_core_stay_valid() {
        let _l = globals();
        let stub = Stub::new("options");
        let core = stub.load();
        unsafe {
            let get: unsafe extern "C" fn(*const c_char) -> *const c_char = hook(&core, "stub_get");
            let declare: unsafe extern "C" fn() = hook(&core, "stub_declare");
            let key = c"stub_speed".as_ptr();
            let first = get(key);
            assert_eq!(CStr::from_ptr(first), c"slow");
            assert!(core.set_option("stub_speed", "fast"), "the pause menu changes the option");
            let second = get(key);
            assert_eq!(CStr::from_ptr(second), c"fast");
            declare();
            let third = get(key);
            let _reuse = churn();
            assert_eq!(CStr::from_ptr(first), c"slow", "the value read before the menu changed it");
            assert_eq!(CStr::from_ptr(second), c"fast", "the value read before SET_VARIABLES came again");
            assert_eq!(CStr::from_ptr(third), c"fast");
        }
    }

    /// ScummVM reads its settings again when GET_VARIABLE_UPDATE says so, and on its first frame that touches a
    /// system object that does not exist yet (a crash). As in RetroArch, the options the core read while loading
    /// are no update; a change after that is.
    #[test]
    fn no_option_update_right_after_load() {
        let _l = globals();
        let stub = Stub::new("update");
        let core = stub.load();
        unsafe {
            let updated: unsafe extern "C" fn() -> bool = hook(&core, "stub_updated");
            assert!(!updated(), "declared and read during load: nothing new on the first frame");
            assert!(core.set_option("stub_speed", "fast"));
            assert!(updated(), "the pause menu changed it");
            assert!(!updated());
        }
    }

    /// TIC-80's states hold only its 1 KB of persistent memory, not the game (a load changes nothing on screen):
    /// a system can switch them off, and then nothing saves, loads or rewinds.
    #[test]
    fn states_can_be_switched_off() {
        let _l = globals();
        let stub = Stub::new("nostates");
        let mut core = stub.load();
        assert!(core.has_states());
        let state = core.save_state().expect("the stub has states");
        core.disable_states();
        assert!(!core.has_states());
        assert!(core.save_state().is_none());
        assert!(!core.save_state_into(&mut Vec::new()));
        assert!(core.load_state(&state).is_err());
    }

    /// Flycast receives input only after its Maple ports have all been configured.
    #[test]
    fn android_flycast_has_a_controller_and_vmu_ports_before_start() {
        let _l = globals();
        let stub = Stub::new("android-flycast-ports");
        let source = STUB
            .replace("static const struct cinfo info[4] = { { pads, 2 }, { pads, 2 }, { plain, 1 }, { NULL, 0 } };",
                     "static const struct cinfo info[5] = { { plain, 1 }, { plain, 1 }, { plain, 1 }, { plain, 1 }, { NULL, 0 } };")
            .replace("bool retro_load_game(const void *g) { return env(16, vars); }",
                     "bool retro_load_game(const void *g) { stub_controller_info(); return env(16, vars); }")
            + "\nshort stub_connected_start(void) { for (int p=0;p<4;p++) if (plugged[p] != 1) return 0; return input(0,1,0,3); }\n";
        std::fs::write(stub.dir.join("flycast.c"), source).unwrap();
        let library = stub.dir.join("libflycast_libretro.so");
        assert!(std::process::Command::new("cc").args(["-shared", "-fPIC", "-o"]).arg(&library).arg(stub.dir.join("flycast.c")).status().unwrap().success());
        let core = Core::load(&library, &stub.dir.join("Game.cdi"), &stub.dir, &stub.dir, &[]).unwrap();
        core.run(1 << joypad::START);
        unsafe {
            let start: unsafe extern "C" fn() -> i16 = hook(&core, "stub_connected_start");
            assert_eq!(start(), 1, "Flycast must see Start: otherwise its game waits forever for a disconnected controller");
            let plugged: unsafe extern "C" fn(c_uint) -> c_uint = hook(&core, "stub_plugged");
            for port in 0..4 { assert_eq!(plugged(port), DEVICE_JOYPAD, "all Maple ports must finish initial setup"); }
        }
    }

    #[test]
    fn ds_mic_delivers_noise_only_while_the_assigned_button_is_held() {
        let _l = globals();
        let mut stub = Stub::new("ds-mic");
        let mut pcm = [1i16; 2048];
        let capture = |core: &Core, pcm: &mut [i16]| unsafe {
            let read: unsafe extern "C" fn(*mut i16, usize) -> i32 = hook(core, "stub_mic");
            read(pcm.as_mut_ptr(), pcm.len())
        };
        assert_eq!(capture(&stub.load(), &mut pcm), -1, "other systems have no microphone");
        for name in ["dsperate_libretro.so", "libdsperate_libretro.so", "melondsds_libretro.so"] {
            let path = stub.dir.join(name);
            std::fs::rename(&stub.core, &path).unwrap();
            stub.core = path;
            let core = stub.load();
            let mut mapping = crate::controls::Mapping::defaults_on("nds", false);
            mapping.assign(2, Some(joypad::L3 as u8));
            let mut ds = crate::ds_pad::Pad::default();
            for held in [false, true, true, false] {
                let frame = ds.apply("nds", &mapping, if held { 1 << 2 } else { 0 }, [0; 4]);
                core.run(mapping.translate(frame.raw) | frame.buttons);
                if name.starts_with("melon") {
                    let read: unsafe extern "C" fn(u32, u32, u32, u32) -> i16 = unsafe { hook(&core, "stub_read") };
                    assert_eq!(unsafe { read(0, DEVICE_JOYPAD, 0, JOYPAD_MASK) } as u16, if held { 1 << joypad::L3 } else { 0 });
                } else {
                    assert_eq!(capture(&core, &mut pcm), pcm.len() as i32);
                    if held {
                        assert!(pcm.iter().any(|&v| v < -8000) && pcm.iter().any(|&v| v > 8000));
                        assert!(pcm.windows(2).filter(|p| p[0].signum() != p[1].signum()).count() > 500);
                    } else {
                        assert!(pcm.iter().all(|&v| v == 0));
                    }
                }
            }
        }
    }

    #[test]
    fn remapped_ds_actions_reach_the_core_as_stylus_touch_and_layout() {
        let _l = globals();
        let stub = Stub::new("ds-actions");
        let core = stub.load();
        let mut mapping = crate::controls::Mapping::defaults_on("nds", false);
        mapping.assign(2, Some(crate::ds_pad::STYLUS));
        mapping.assign(9, Some(crate::ds_pad::LAYOUT));
        let mut ds = crate::ds_pad::Pad::default();
        ds.apply("nds", &mapping, 1 << 2, [0; 4]);
        ds.apply("nds", &mapping, 0, [0; 4]);
        let f = ds.apply("nds", &mapping, (1 << 7) | (1 << 8), [0; 4]);
        core.set_analog(f.axes);
        core.run(mapping.translate(f.raw) | f.buttons);
        unsafe {
            let read: unsafe extern "C" fn(c_uint,c_uint,c_uint,c_uint)->i16 = hook(&core,"stub_read");
            assert_eq!(read(0, DEVICE_ANALOG, 1, 0), 32767, "DS pointer right, both players' shared input contract");
            assert_eq!(read(0, DEVICE_JOYPAD, 0, joypad::R2 as c_uint), 1, "touch held");
            assert_eq!(read(0, DEVICE_JOYPAD, 0, joypad::A as c_uint), 0, "touch does not also press DS A");
            assert_eq!(read(0, DEVICE_JOYPAD, 0, joypad::RIGHT as c_uint), 0, "pointer does not move the player");
            // A tap swaps the screens in the player (`ds_pad::swap_options`): the core never sees R3 for it.
            let t = std::time::Instant::now();
            let hold = crate::ds_pad::LAYOUT_HOLD;
            let f = ds.apply_at("nds", &mapping, 1 << 9, [0; 4], t);
            core.run(mapping.translate(f.raw) | f.buttons);
            assert_eq!(read(0, DEVICE_JOYPAD, 0, joypad::R3 as c_uint), 0, "a fresh press is not yet the next layout");
            let f = ds.apply_at("nds", &mapping, 0, [0; 4], t + hold / 4);
            assert!(f.swap, "a tap swaps");
            core.run(mapping.translate(f.raw) | f.buttons);
            assert_eq!(read(0, DEVICE_JOYPAD, 0, joypad::R3 as c_uint), 0, "a tap never cycles");
            // Held: R3 from LAYOUT_HOLD on. A 120 Hz display tick can have no due DS frame. The next core
            // frame must still see the held layout button; melonDS detects its edge.
            let t = t + hold;
            ds.apply_at("nds", &mapping, 1 << 9, [0; 4], t);
            ds.apply_at("nds", &mapping, 1 << 9, [0; 4], t + hold);
            let f = ds.apply_at("nds", &mapping, 1 << 9, [0; 4], t + hold);
            core.set_analog(f.axes); core.run(mapping.translate(f.raw) | f.buttons);
            assert_eq!(read(0, DEVICE_JOYPAD, 0, joypad::R3 as c_uint), 1, "layout reaches the next emulated frame");
            let f = ds.apply_at("nds", &mapping, 1 << 9, [0; 4], t + 2 * hold);
            core.run(mapping.translate(f.raw) | f.buttons);
            assert_eq!(read(0, DEVICE_JOYPAD, 0, joypad::R3 as c_uint), 1, "native held-button contract");
            let f = ds.apply_at("nds", &mapping, 0, [0; 4], t + 2 * hold);
            assert!(!f.swap, "a hold does not also swap");
            core.run(mapping.translate(f.raw) | f.buttons);
            assert_eq!(read(0, DEVICE_JOYPAD, 0, joypad::R3 as c_uint), 0, "release reaches the core");
        }
    }

    /// A PlayStation game starts with a DualShock in the ports the core lists, on Linux and Android alike; a system
    /// without sticks leaves player 1's port to the core. Android's player is built without `hostsys`, so the rule both
    /// follow has to name the systems `hostsys` marks `analog`.
    #[test]
    fn a_playstation_game_starts_with_a_dualshock() {
        let _l = globals();
        for (system, first, second) in [("psx", 517, 517), ("snes", 99, 1)] {
            let stub = Stub::new(&format!("pads-{system}"));
            let core = stub.load();
            unsafe {
                let info: unsafe extern "C" fn() -> bool = hook(&core, "stub_controller_info");
                let plugged: unsafe extern "C" fn(c_uint) -> c_uint = hook(&core, "stub_plugged");
                assert!(info());
                assert!(core.plug_pads(system).1, "{system}: players 2 and 3 have a pad");
                assert_eq!((plugged(0), plugged(1)), (first, second), "{system}: player 1 and 2");
            }
        }
        for known in crate::hostsys::SYSTEMS {
            for name in known.names {
                assert_eq!(crate::controls::analog_pad(name), known.analog, "{name}");
            }
        }
    }

    /// Couch co-op: players 2 to 4 read their own pad and sticks from ports 1 to 3; the ports the core lists get a pad
    /// plugged in (the analog one where player 1 has one), the others are left alone.
    #[test]
    fn players_two_to_four_have_their_own_ports() {
        let _l = globals();
        let stub = Stub::new("players");
        let core = stub.load();
        unsafe {
            let info: unsafe extern "C" fn() -> bool = hook(&core, "stub_controller_info");
            let plugged: unsafe extern "C" fn(c_uint) -> c_uint = hook(&core, "stub_plugged");
            let read: unsafe extern "C" fn(c_uint, c_uint, c_uint, c_uint) -> i16 = hook(&core, "stub_read");
            assert!(info());
            assert_eq!(core.plug_other_players(true), ["player 2: DualShock (device 517)", "player 3: Gamepad (device 1)"]);
            assert_eq!((plugged(1), plugged(2), plugged(3)), (517, 1, 99), "port 4 isn't listed: left as the core has it");
            assert_eq!(plugged(0), 99, "player 1's port is `use_analog_pad`'s");
            core.plug_other_players(false);
            assert_eq!(plugged(1), 1, "no analog pad for a system without sticks");
            core.set_player(1, (1 << joypad::A) | (1 << joypad::UP), [100, -200, 300, -400]);
            core.set_player(3, 1 << joypad::START, [0; 4]);
            core.run(1 << joypad::B);
            assert_eq!(read(1, DEVICE_JOYPAD, 0, joypad::A as c_uint), 1);
            assert_eq!(read(1, DEVICE_JOYPAD, 0, joypad::B as c_uint), 0, "player 1's B stays player 1's");
            assert_eq!(read(1, DEVICE_JOYPAD, 0, JOYPAD_MASK), ((1 << joypad::A) | (1 << joypad::UP)) as i16);
            assert_eq!(read(1, DEVICE_ANALOG | (1 << 8), 1, 1), -400, "a DualShock reads the right stick's y");
            assert_eq!(read(1, DEVICE_JOYPAD, 0, 40), 0, "an id past the buttons");
            assert_eq!(read(3, DEVICE_JOYPAD, 0, joypad::START as c_uint), 1);
            assert_eq!(read(2, DEVICE_JOYPAD, 0, JOYPAD_MASK), 0);
            assert_eq!(read(4, DEVICE_JOYPAD, 0, JOYPAD_MASK), 0, "no fifth player");
            assert_eq!(read(0, DEVICE_JOYPAD, 0, JOYPAD_MASK), 1 << joypad::B);
            assert_eq!(read(1, DEVICE_POINTER, 0, 2), 0, "the touch screen is player 1's");
            core.set_player(0, 0xffff, [0; 4]);
            core.set_player(7, 0xffff, [0; 4]);
            assert_eq!(read(0, DEVICE_JOYPAD, 0, JOYPAD_MASK), 1 << joypad::B, "player 1 only through run");
            core.set_player(1, 0, [0; 4]);
            core.set_player(3, 0, [0; 4]);
        }
    }

    #[test]
    fn audio_buffer_feedback_registers_caps_occupancy_and_allows_environment_queries() {
        let _l=globals();let stub=Stub::new("audio-feedback");let core=stub.load();
        static LAST: std::sync::atomic::AtomicU32=std::sync::atomic::AtomicU32::new(0);
        unsafe extern "C" fn report(active:bool,fill:c_uint,low:bool) {
            let mut dupe=false;
            assert!(environment(ENV_GET_CAN_DUPE,&mut dupe as *mut _ as *mut c_void));
            LAST.store(fill | ((active as u32)<<16) | ((low as u32)<<17),std::sync::atomic::Ordering::Relaxed);
        }
        let mut registration=AudioBufferCallback {callback:Some(report)};
        unsafe {assert!(environment(ENV_SET_AUDIO_BUFFER_STATUS_CALLBACK,&mut registration as *mut _ as *mut c_void));}
        core.audio_buffer_status(true,150,true);
        assert_eq!(LAST.load(std::sync::atomic::Ordering::Relaxed),100|(1<<16)|(1<<17));
        registration.callback=None;
        unsafe {assert!(environment(ENV_SET_AUDIO_BUFFER_STATUS_CALLBACK,&mut registration as *mut _ as *mut c_void));}
        core.audio_buffer_status(false,0,false);
        assert_ne!(LAST.load(std::sync::atomic::Ordering::Relaxed),0,"unregistered callbacks are not called");
    }

    /// TIC-80 refuses to load without RETRO_ENVIRONMENT_SET_FRAME_TIME_CALLBACK; it gets the frame time before every frame.
    #[test]
    fn frame_time_callback_hears_of_every_frame() {
        let _l = globals();
        let stub = Stub::new("frametime");
        let core = stub.load();
        unsafe {
            let register: unsafe extern "C" fn() -> bool = hook(&core, "stub_frame_time");
            let last: unsafe extern "C" fn() -> i64 = hook(&core, "stub_last_usec");
            assert!(register(), "the host takes the callback");
            assert_eq!(last(), -1);
            core.run(0);
            assert_eq!(last(), 16667, "the core's own reference frame time");
        }
    }

    /// B13: the last line of a frame only has to be as long as the picture, and cores may end their buffer
    /// there. Before an unmapped page, so reading further crashes.
    #[test]
    fn a_frame_is_read_only_as_far_as_the_picture_goes() {
        let _l = globals();
        let stub = Stub::new("frame");
        let core = stub.load();
        for bpp in [2, 4] {
            unsafe {
                let frame: unsafe extern "C" fn(c_uint, c_uint, usize, c_uint) = hook(&core, "stub_frame");
                frame(160, 144, 1024, bpp);
            }
            let f = SHARED.with_borrow_mut(|s| s.frame.take()).expect("a frame");
            assert_eq!((f.width, f.height, f.pitch), (160, 144, 1024));
            let last = 143 * 1024 + 160 * bpp as usize - 1;
            assert_eq!((f.data[last], f.data[5 * 1024 + 7]), ((last % 256) as u8, 7), "{bpp} bytes per pixel");
            assert!(f.data.len() >= 144 * 1024, "whole lines for the readers");
            assert_eq!(f.to_rgb().len(), 160 * 144 * 3);
        }
    }

    /// B14: a NULL `data` for a command whose data we read or write (a broken core) is refused, not a crash.
    #[test]
    fn null_data_is_refused() {
        let _l = globals();
        let stub = Stub::new("null");
        let core = stub.load();
        // The 17 commands that crashed in the analysis, then the others that read or write `data`.
        let crashed = [1, 6, 9, 10, 14, 15, 24, 27, 30, 31, 32, 37, 54, 55, 68, 69, 45 | 0x10000];
        let others = [3, 16, 53, 56, 67, 3 | 0x800000];
        unsafe {
            for cmd in crashed.into_iter().chain(others) {
                assert!(!environment(cmd, std::ptr::null_mut()), "command {cmd} ({cmd:#x})");
            }
            let mut var: Variable = std::mem::zeroed();
            let no_key = &mut var as *mut Variable as *mut c_void;
            assert!(!environment(ENV_GET_VARIABLE, no_key), "GET_VARIABLE without a key");
            // Where NULL has a meaning, it keeps it.
            assert!(environment(ENV_SET_VARIABLE, std::ptr::null_mut()), "asks whether SET_VARIABLE is supported");
            assert!(environment(ENV_GET_INPUT_BITMASKS, std::ptr::null_mut()), "cores ask for bitmasks with NULL");
            assert!(environment(ENV_SET_DISK_CONTROL_INTERFACE, std::ptr::null_mut()), "no disc control");
        }
        let speed = core.option_value("stub_speed");
        assert_eq!(speed.as_deref(), Some("slow"), "a NULL SET_VARIABLES leaves the options alone");
    }

    /// The pause menu's Disc row: a core with three discs is asked to open the tray, set the disc and close it again,
    /// in that order; a disc past the last, a one-disc game and a core without disc control are refused.
    #[test]
    fn a_disc_is_put_in_through_the_cores_disc_control() {
        use std::sync::atomic::{AtomicU32, Ordering::SeqCst};
        static AT: AtomicU32 = AtomicU32::new(0);
        static COUNT: AtomicU32 = AtomicU32::new(3);
        static TRAY: Mutex<Vec<String>> = Mutex::new(Vec::new());
        unsafe extern "C" fn eject(open: bool) -> bool {
            TRAY.lock().unwrap().push(if open { "open" } else { "close" }.into());
            true
        }
        unsafe extern "C" fn ejected() -> bool {
            false
        }
        unsafe extern "C" fn index() -> c_uint {
            AT.load(SeqCst)
        }
        unsafe extern "C" fn set(i: c_uint) -> bool {
            TRAY.lock().unwrap().push(format!("disc {i}"));
            AT.store(i, SeqCst);
            true
        }
        unsafe extern "C" fn count() -> c_uint {
            COUNT.load(SeqCst)
        }
        let _l = globals();
        let stub = Stub::new("disc");
        let core = stub.load();
        assert_eq!(core.disc(), None, "no disc control: no row");
        assert!(!core.set_disc(0));
        let mut dc = DiskControl { set_eject_state: eject, get_eject_state: ejected, get_image_index: index, set_image_index: set, get_num_images: count };
        unsafe { assert!(environment(ENV_SET_DISK_CONTROL_INTERFACE, &mut dc as *mut DiskControl as *mut c_void)) };
        assert_eq!(core.disc(), Some((0, 3)));
        assert!(core.set_disc(2));
        assert_eq!(*TRAY.lock().unwrap(), ["open", "disc 2", "close"]);
        assert_eq!(core.disc(), Some((2, 3)));
        assert_eq!(core.next_disc(), Some(1), "disc next wraps around to the first");
        assert!(!core.set_disc(3), "there is no fourth disc");
        COUNT.store(1, SeqCst);
        assert!(!core.set_disc(0), "a game with one disc has nothing to change");
        assert_eq!(core.next_disc(), None);
        unsafe { assert!(environment(ENV_SET_DISK_CONTROL_INTERFACE, std::ptr::null_mut())) };
    }

    /// 0.11: the answers to opening the tray, setting the disc and closing the tray were thrown away,
    /// and the disc read back was never asked, so a refusing core still showed "Disc 2 of 3". Each step's refusal is
    /// its own error now, a refused disc closes the tray on the old one, and only a read-back disc counts.
    #[test]
    fn a_refused_or_unconfirmed_disc_change_is_never_reported_as_done() {
        use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::SeqCst};
        static AT: AtomicU32 = AtomicU32::new(0);
        static OPEN: AtomicBool = AtomicBool::new(false);
        // Which step refuses: 1 open, 2 set, 3 close, 4 the core ignores the disc it said yes to.
        static REFUSE: AtomicU32 = AtomicU32::new(0);
        static TRAY: Mutex<Vec<String>> = Mutex::new(Vec::new());
        unsafe extern "C" fn eject(open: bool) -> bool {
            TRAY.lock().unwrap().push(if open { "open" } else { "close" }.into());
            let step = REFUSE.load(SeqCst);
            if (open && step == 1) || (!open && step == 3) {
                return false;
            }
            OPEN.store(open, SeqCst);
            true
        }
        unsafe extern "C" fn ejected() -> bool {
            OPEN.load(SeqCst)
        }
        unsafe extern "C" fn index() -> c_uint {
            AT.load(SeqCst)
        }
        unsafe extern "C" fn set(i: c_uint) -> bool {
            TRAY.lock().unwrap().push(format!("disc {i}"));
            match REFUSE.load(SeqCst) {
                2 => false,
                4 => true,
                _ => {
                    AT.store(i, SeqCst);
                    true
                }
            }
        }
        unsafe extern "C" fn count() -> c_uint {
            3
        }
        let _l = globals();
        let stub = Stub::new("disc-refuse");
        let core = stub.load();
        let mut dc = DiskControl { set_eject_state: eject, get_eject_state: ejected, get_image_index: index, set_image_index: set, get_num_images: count };
        unsafe { assert!(environment(ENV_SET_DISK_CONTROL_INTERFACE, &mut dc as *mut DiskControl as *mut c_void)) };
        let try_step = |step: u32| {
            REFUSE.store(step, SeqCst);
            AT.store(0, SeqCst);
            OPEN.store(false, SeqCst);
            TRAY.lock().unwrap().clear();
            let r = core.change_disc(1);
            (r, TRAY.lock().unwrap().clone(), core.disc())
        };
        let (r, tray, _) = try_step(1);
        assert_eq!((r, tray), (Err(DiscChange::Open), vec!["open".to_string()]), "no disc set behind a closed tray");
        let (r, tray, now) = try_step(2);
        assert_eq!(r, Err(DiscChange::Insert));
        assert_eq!(tray, ["open", "disc 1", "close"], "the tray closes again on the old disc");
        assert_eq!((now, OPEN.load(SeqCst)), (Some((0, 3)), false));
        let (r, _, _) = try_step(3);
        assert_eq!(r, Err(DiscChange::Close));
        let (r, tray, now) = try_step(4);
        assert_eq!((r, now), (Err(DiscChange::Unconfirmed), Some((0, 3))), "every step said yes, the core kept disc 1");
        assert_eq!(tray, ["open", "disc 1", "close"]);
        assert!(!core.set_disc(1) && core.next_disc().is_none(), "the bool and next forms say no too");
        let (r, _, now) = try_step(0);
        assert_eq!((r, now), (Ok(1), Some((1, 3))));
        unsafe { assert!(environment(ENV_SET_DISK_CONTROL_INTERFACE, std::ptr::null_mut())) };
    }

    /// B15: a state shorter than the core's state size (an empty or cut-off file, another core version) is
    /// refused: a core that trusts the size would read past its end.
    #[test]
    fn a_state_of_the_wrong_size_is_refused() {
        let _l = globals();
        let stub = Stub::new("state");
        let core = stub.load();
        let state = core.save_state().unwrap();
        assert_eq!(state.len(), 80);
        assert_eq!(core.load_state(&[]), Err("the file is empty".into()));
        assert_eq!(core.load_state(&state[..40]), Err("wrong size (40 of 80 bytes)".into()), "a cut-off one");
        assert_eq!(core.load_state(&state), Ok(()));
        assert_eq!(core.load_state(&[state.as_slice(), &[0; 8]].concat()), Ok(()), "longer: for the core to judge");
        // A core whose states vary in size (SET_SERIALIZATION_QUIRKS) checks them itself.
        unsafe { hook::<unsafe extern "C" fn()>(&core, "stub_variable_size")() };
        assert_eq!(core.load_state(&state[..40]), Ok(()));
        assert!(core.load_state(&[]).is_err(), "still nothing to load");
    }

    /// DOSBox Pure's state size grows while a game runs (a state of 364903 bytes against a size of 391727 a little
    /// later) without it saying so (SET_SERIALIZATION_QUIRKS); it reads its own length. Such a system says it.
    #[test]
    fn a_core_can_be_known_to_vary_in_state_size() {
        let _l = globals();
        let stub = Stub::new("varies");
        let core = stub.load();
        let state = core.save_state().unwrap();
        unsafe { hook::<unsafe extern "C" fn()>(&core, "stub_quietly_variable")() };
        assert!(core.load_state(&state[..40]).is_err(), "the host doesn't know yet");
        core.states_vary_in_size();
        assert_eq!(core.load_state(&state[..40]), Ok(()), "shorter states go to the core");
        assert!(core.load_state(&[]).is_err(), "still nothing to load");
    }

    /// GET_AUDIO_VIDEO_ENABLE: a frame run for nobody (run-ahead, fast-forward) says so, and what the core makes
    /// anyway is dropped; the next ordinary frame has both again. Run-ahead's states are "fast savestates".
    #[test]
    fn frames_for_nobody_are_dropped_and_the_core_is_told() {
        let _l = globals();
        let stub = Stub::new("avenable");
        let mut core = stub.load();
        let (av_run, av_state): (unsafe extern "C" fn() -> i32, unsafe extern "C" fn() -> i32) = unsafe { (hook(&core, "stub_av_run"), hook(&core, "stub_av_state")) };
        let (frame, samples, ..) = core.run(0);
        assert!(frame.is_some() && samples.len() == 4, "an ordinary frame");
        assert_eq!(unsafe { av_run() }, 3, "video and audio");
        let (frame, samples, ..) = core.run_with(0, 0);
        assert!(frame.is_none() && samples.is_empty(), "nothing kept");
        assert_eq!(unsafe { av_run() }, 0);
        let (frame, samples, ..) = core.run_with(0, AV_VIDEO);
        assert!(frame.is_some() && samples.is_empty());
        assert_eq!(unsafe { av_run() }, 1);
        let (frame, samples, ..) = core.run(0);
        assert!(frame.is_some() && samples.len() == 4, "back to normal");
        // States: ordinary ones (slots, rewind) are not quick; run-ahead's are, both ways.
        let mut buf = Vec::new();
        assert!(core.save_state_into(&mut buf));
        assert_eq!(unsafe { av_state() }, 3);
        assert!(core.save_quick(&mut buf));
        assert_eq!(unsafe { av_state() }, 3 | 4, "fast savestates while saving");
        assert!(core.load_quick(&buf));
        assert_eq!(unsafe { av_state() }, 3 | 4, "and while loading");
        assert!(core.load_state(&buf).is_ok());
        assert_eq!(unsafe { av_state() }, 3);
        // NULL asks whether we answer it.
        assert!(unsafe { environment(ENV_GET_AUDIO_VIDEO_ENABLE, std::ptr::null_mut()) });
    }

    /// `Core::recycle`: a frame and its sound handed back are the buffers the next frame is copied into, so a frame
    /// past 128 KiB is not a fresh `mmap` (and its page faults) 60 times a second. Without the hand-back, every frame
    /// still arrives whole.
    #[test]
    fn handed_back_frame_and_sound_buffers_are_reused() {
        let _l = globals();
        let stub = Stub::new("recycle");
        let core = stub.load();
        let (frame, samples, ..) = core.run(0);
        let (frame, samples) = (frame.unwrap(), samples);
        assert_eq!(samples, [1, 2, 3, 4]);
        let (picture, sound) = (frame.data.as_ptr(), samples.as_ptr());
        let first = frame.data[0];
        core.recycle(Some(frame), samples);
        let (frame, samples, ..) = core.run(0);
        let frame = frame.unwrap();
        assert_eq!(frame.data.as_ptr(), picture, "the handed-back picture buffer");
        assert_eq!(samples.as_ptr(), sound, "the handed-back sound buffer");
        assert_eq!((frame.data[0], frame.data.len(), frame.width, frame.height), (first.wrapping_add(1), 160 * 144 * 2, 160, 144));
        assert_eq!(samples, [1, 2, 3, 4], "this frame's sound only");
        // Kept by the caller (not handed back): the next frame has a buffer of its own, and both stay intact.
        let (next, ..) = core.run(0);
        let next = next.unwrap();
        assert_ne!(next.data.as_ptr(), frame.data.as_ptr());
        assert_eq!((frame.data[0], next.data[0]), (first.wrapping_add(1), first.wrapping_add(2)));
        // A frame nobody sees leaves the spare for the next one that is seen.
        core.recycle(Some(next), Vec::new());
        let (none, ..) = core.run_with(0, 0);
        assert!(none.is_none());
        core.recycle(None, Vec::new());
        assert!(core.run(0).0.is_some_and(|f| f.data[0] == first.wrapping_add(4)));
    }

    #[test]
    fn hardened_rewind_reset_drops_the_old_format_even_at_the_same_length() {
        let _l = globals();
        let stub = Stub::new("rewind-reset");
        let mut core = stub.load();
        let mut history = crate::rewind::Rewind::new(4096, 8);
        let mut buf = Vec::new();
        for _ in 0..3 {
            core.run(0);
            buf.clear();
            assert_eq!(core.capture_rewind(&mut history, &mut buf, usize::MAX), Captured::State);
            history.push(&buf);
        }
        core.reset();
        assert!(core.rewind_frame(&mut history).is_none());
        assert_eq!(core.save_state().unwrap()[0], 0);
        assert!(history.is_empty());
    }

    /// Rewind's captures come in buffers zeroed elsewhere: the core has to see what it sees for every other save.
    #[test]
    fn a_rewind_capture_is_the_state_a_save_slot_gets() {
        let _l = globals();
        for grown in [false, true] {
            let stub = Stub::new(if grown { "rewind-bytes-grown" } else { "rewind-bytes" });
            let mut core = stub.load();
            core.apply_state_policy("testpattern");
            let mut history = crate::rewind::Rewind::new(1 << 20, 8);
            // Empty, shorter than the state, as long, longer.
            for len in [0usize, 24, 80, 300] {
                core.run(0);
                if grown && len == 80 {
                    // The length kept from before is refused; the second try must not see what the first one wrote.
                    unsafe { hook::<unsafe extern "C" fn()>(&core, "stub_size_grows")() };
                }
                let mut buf = vec![0u8; len];
                assert_eq!(core.capture_rewind(&mut history, &mut buf, usize::MAX), Captured::State);
                assert_eq!(buf, core.save_state().unwrap(), "from a buffer of {len} zeros");
                assert_eq!(buf.len(), if grown && len >= 80 { 120 } else { 80 });
            }
        }
    }

    /// Forward and back through a real core library, as both players do it: every frame that comes back is the one shown.
    #[test]
    fn the_recorder_brings_back_the_frames_the_core_showed() {
        use crate::rewind_pace::Load;
        use crate::rewind_recorder::{frame_hash, Back, Played, Recorder};
        let _l = globals();
        let stub = Stub::new("rewind-recorder");
        let mut core = stub.load();
        core.apply_state_policy("testpattern");
        let mut r = Recorder::checking();
        for _ in 0..3 {
            for _ in 0..90 {
                let shown = core.run(0).0;
                let load = Load { work_ms: 0.0, period_ms: 1000.0, fast_forward: false };
                r.played(&core, Played { ran: 1, load, rendered: true, ahead: None }, || shown.map(|f| frame_hash(&f.data)));
                // The stub runs far faster than a real frame; wait for the worker between frames as a 60 Hz game does.
                r.settle();
            }
            let before = r.checked().same;
            loop {
                match r.back(&mut core) {
                    Back::Step((frame, ..)) => r.compare(|| frame.map(|f| frame_hash(&f.data))),
                    Back::Hold => {}
                    Back::End => break,
                }
            }
            assert!(r.checked().same >= before + 5, "{:?}", r.checked());
        }
        assert_eq!(r.checked().different, 0);
        assert!(!core.saves_blocked());
    }

    #[test]
    fn a_state_over_the_limit_is_told_before_anything_is_allocated() {
        let _l = globals();
        let stub = Stub::new("rewind-limit");
        let mut core = stub.load();
        core.apply_state_policy("ppsspp");
        unsafe { hook::<unsafe extern "C" fn()>(&core, "stub_upper_bound")() };
        let bound = |n: usize| unsafe { hook::<unsafe extern "C" fn(usize)>(&core, "stub_bound_size")(n) };
        let saves = || unsafe { hook::<unsafe extern "C" fn() -> usize>(&core, "stub_serialize_calls")() };
        let limit = crate::rewind_pace::MAX_STATE;
        let mut history = crate::rewind::Rewind::new(crate::play_speed::REWIND_BYTES, 8);
        let mut buf = Vec::new();
        for n in [128 << 20, limit + 1] {
            // The first one is what the core names before its third frame.
            if n == limit + 1 {
                (0..3).for_each(|_| drop(core.run(0)));
            }
            bound(n);
            let before = saves();
            assert_eq!(core.capture_rewind(&mut history, &mut buf, limit), Captured::TooLarge(n));
            assert_eq!((buf.capacity(), saves()), (0, before), "{n} bytes: no buffer, and the core is not asked to save");
        }
        bound(limit);
        assert_eq!(core.capture_rewind(&mut history, &mut buf, limit), Captured::State);
        assert_eq!(buf.len(), limit);
    }

    #[test]
    fn hardened_rewind_checks_growth_before_the_next_capture() {
        let _l = globals();
        let stub = Stub::new("rewind-growth");
        let mut core = stub.load();
        let mut history = crate::rewind::Rewind::new(4096, 8);
        for _ in 0..3 {
            core.run(0);
            history.push(&core.save_state().unwrap());
        }
        unsafe { hook::<unsafe extern "C" fn()>(&core, "stub_size_grows")() };
        let frame = core.rewind_frame(&mut history);
        assert_eq!(unsafe { hook::<unsafe extern "C" fn() -> usize>(&core, "stub_unserialize_calls")() }, 0);
        assert!(history.is_empty() && frame.is_none() && !core.saves_blocked());
        assert_eq!(core.save_state().unwrap()[0], 3);
    }

    #[test]
    fn hardened_rewind_pads_both_upper_bound_adapters_even_with_variable_quirk() {
        let _l = globals();
        for id in ["ppsspp", "flycast"] {
            let stub = Stub::new(id);
            let mut core = stub.load();
            core.apply_state_policy(id);
            let bound = unsafe { hook::<unsafe extern "C" fn(usize)>(&core, "stub_bound_size") };
            unsafe {
                hook::<unsafe extern "C" fn()>(&core, "stub_upper_bound")();
                bound(1 << 20);
            }
            for _ in 0..3 { core.run(0); }
            for variable in [false, true] {
                if variable { core.states_vary_in_size(); }
                let mut history = crate::rewind::Rewind::new(8 << 20, 8);
                unsafe { bound(1 << 20) };
                let bytes = core.save_state().unwrap();
                history.push(&bytes);
                core.run(0);
                history.push(&core.save_state().unwrap());
                unsafe { bound(2 << 20) };
                let frame = core.rewind_frame(&mut history).unwrap().0.unwrap();
                assert_eq!(frame.data[0], bytes[8] + 1);
                assert_eq!(unsafe { hook::<unsafe extern "C" fn() -> usize>(&core, "stub_last_unserialize_len")() }, 2 << 20, "{id}");
            }
        }
    }

    #[test]
    fn hardened_rewind_discards_a_longer_capture_after_shrink() {
        let _l = globals();
        let stub = Stub::new("rewind-shrink");
        let core = stub.load();
        let mut bytes = Vec::new();
        let mut history = crate::rewind::Rewind::new(4096, 8);
        unsafe { hook::<unsafe extern "C" fn()>(&core, "stub_size_grows")() };
        assert!(core.save_state_into(&mut bytes));
        history.push(&bytes);
        unsafe { hook::<unsafe extern "C" fn()>(&core, "stub_size_shrinks")() };
        assert!(core.save_state_into(&mut bytes));
        history.push(&bytes);
        assert_eq!(bytes.len(), 80);
        assert!(history.step_back().is_none());
    }

    /// A fixed format asks once per game. A refused buffer is measured again, and a variable format
    /// is asked every time. Restoring any state checks the current size.
    #[test]
    fn rewind_states_ask_the_size_once_per_game() {
        let _l = globals();
        let stub = Stub::new("size-once");
        let mut core = stub.load();
        core.apply_state_policy("testpattern");
        let (calls, grows): (unsafe extern "C" fn() -> usize, unsafe extern "C" fn()) = unsafe { (hook(&core, "stub_size_calls"), hook(&core, "stub_size_grows")) };
        let before = unsafe { calls() };
        let mut buf = Vec::new();
        for _ in 0..30 {
            core.run(0);
            assert!(core.save_state_into(&mut buf));
            assert_eq!(buf.len(), 80);
        }
        assert_eq!(unsafe { calls() } - before, 1, "asked once for 30 states");
        let kept = buf.clone();
        core.run(0);
        assert!(core.load_own_state(&kept).is_ok());
        assert_eq!(unsafe { calls() } - before, 2, "restore checks the current size");
        assert_eq!(core.run(0).0.unwrap().data[0], kept[0].wrapping_add(1), "the game went back to the state");
        // The state grew (a core breaking the rule): the kept size is refused, the size asked again, the state saved whole.
        unsafe { grows() };
        assert!(core.save_state_into(&mut buf));
        assert_eq!((buf.len(), unsafe { calls() } - before), (120, 3));
        assert!(core.save_state_into(&mut buf));
        assert_eq!(unsafe { calls() } - before, 3, "and kept again");
        // States of varying size (QUIRK_CORE_VARIABLE_SIZE): asked every time, as before.
        let variable: unsafe extern "C" fn() = unsafe { hook(&core, "stub_variable_size") };
        unsafe { variable() };
        for _ in 0..3 {
            assert!(core.save_state_into(&mut buf));
        }
        assert_eq!(unsafe { calls() } - before, 6);
        // Switched off: nothing is asked or loaded.
        drop(core);
        let mut off = stub.load();
        off.disable_states();
        assert!(!off.save_state_into(&mut buf) && off.load_own_state(&kept).is_err());
    }

    /// Run-ahead (`run_ahead`) through the real host side: the picture shown is two frames ahead, the game
    /// itself (its state) is where the real frames left it, one frame of sound per refresh, and the pictures
    /// ahead match the real frames that come later.
    #[test]
    fn run_ahead_shows_frames_ahead_and_leaves_the_game_where_it_was() {
        use crate::run_ahead::RunAhead;
        let _l = globals();
        let stub = Stub::new("runahead");
        let mut core = stub.load();
        core.apply_state_policy("testpattern");
        let mut ra = RunAhead::new();
        ra.set_core(&stub.core, "gbc");
        ra.configure(2);
        ra.admit(core.has_states(), false, core.serialization_quirks());
        for f in 1..=20u8 {
            let (mut shown, mut heard, mut real) = (None, 0, 0);
            let ran = ra.step(&mut core, 1, 0, 0, 16.7, |(frame, samples, ..), keep| {
                if keep.video {
                    shown = frame.map(|f| f.data[0]);
                }
                if keep.audio {
                    heard += samples.len();
                }
                real += keep.real as u32;
            });
            assert!(ran);
            assert_eq!((shown, heard, real), (Some(f + 2), 4, 1), "refresh {f}");
            assert_eq!(core.save_state().unwrap()[0], f, "the game is at frame {f}");
        }
        assert_eq!((ra.same, ra.different), (4, 0), "every 4th frame compared");
        // The state size was asked for once: later saves reuse the buffer (`save_quick`).
        assert_eq!(ra.stats.size_calls, 1);
        assert_eq!(ra.state()[0], 20, "the state rewind keeps is the real game's");
    }

    /// SET_SERIALIZATION_QUIRKS by libretro.h's numbers: CORE_VARIABLE_SIZE is bit 2; bit 5 (ENDIAN_DEPENDENT) says
    /// nothing about sizes, so a short state is still refused.
    #[test]
    fn quirks_are_read_by_their_real_bits() {
        let _l = globals();
        let stub = Stub::new("quirks");
        let core = stub.load();
        let state = core.save_state().unwrap();
        unsafe { hook::<unsafe extern "C" fn()>(&core, "stub_endian_quirk")() };
        assert_eq!(core.serialization_quirks(), 1 << 5);
        assert!(core.load_state(&state[..40]).is_err(), "endian-dependent is no variable size");
        unsafe { hook::<unsafe extern "C" fn()>(&core, "stub_variable_size")() };
        assert_eq!(core.serialization_quirks(), QUIRK_CORE_VARIABLE_SIZE);
        assert_eq!(core.load_state(&state[..40]), Ok(()));
    }

    /// FAKE-08's states can write outside its memory (`state_policy::core_no_states`). Once the policy is applied, as both
    /// players do before the first resume, the core is never asked to write or read a state by any path (Continue, a slot,
    /// rewind, run-ahead, Earlier's size check), a state file left from before stays exactly as it was and none is taken
    /// for the start. The same stub under its own name keeps its states, so the calls are counted where they happen.
    #[test]
    fn a_core_without_safe_states_is_never_asked_for_one() {
        let _l = globals();
        let stub = Stub::new("no-safe-states");
        fn calls(c: &Core) -> (usize, usize) {
            unsafe {
                (hook::<unsafe extern "C" fn() -> usize>(c, "stub_serialize_calls")(), hook::<unsafe extern "C" fn() -> usize>(c, "stub_unserialize_calls")())
            }
        }
        // A start of each core: load, a few frames, the players' policy (core named from its file), Continue.
        let start = |library: &Path, base: &Path| {
            let mut core = Core::load(library, &stub.dir.join("Game.gb"), &stub.dir, &stub.dir, &[]).unwrap();
            for _ in 0..3 {
                core.run(0);
            }
            core.apply_state_policy(&crate::frozen_phone::core_of(library));
            let resumed = resume_at(&mut core, &crate::slots::auto_path(base));
            (core, resumed)
        };
        let fake08 = stub.dir.join("libfake08_libretro.so");
        std::fs::copy(&stub.core, &fake08).unwrap();
        for (library, name) in [(&fake08, "Cart"), (&stub.core, "Game")] {
            let base = stub.dir.join(name);
            let auto = crate::slots::auto_path(&base);
            crate::state_file::lay_out(&auto, &[0u8; 80]).unwrap();
            let before = std::fs::read(&auto).unwrap();
            let (mut core, resumed) = start(library, &base);
            let unsafe_states = library == &fake08;
            let mut scratch = vec![0u8; 80];
            let tried = [
                core.save_state().is_some(),
                core.save_state_into(&mut scratch),
                core.save_quick(&mut scratch),
                core.load_quick(&[0u8; 80]),
                core.load_state(&[0u8; 80]).is_ok(),
                core.state_size().is_some(),
                core.has_states(),
            ];
            if unsafe_states {
                assert_eq!(resumed, Resume::NoState, "no Continue from a state");
                assert_eq!(std::fs::read(&auto).unwrap(), before, "the old state stays as it was, where it was");
                assert!(!crate::slots::taken_auto_path(&auto).exists() && !crate::slots::retry_auto_path(&auto).exists());
                assert_eq!(tried, [false; 7], "no save, load, rewind, run-ahead or size check");
                assert_eq!(calls(&core), (0, 0), "the core never serialized or unserialized");
            } else {
                assert_eq!(resumed, Resume::Resumed);
                assert_eq!(tried, [true; 7]);
                let (saved, loaded) = calls(&core);
                assert!(saved > 0 && loaded > 0, "the counters see a core with states: {saved} {loaded}");
            }
        }
    }

    /// Flycast's state size moves (53 MB at the start, 36 MB at quit): a shorter state of a core that pads goes to the core in
    /// a buffer of the size now, zero-filled, with that size as its length; one under the minimum is refused unseen.
    #[test]
    fn a_shorter_state_of_a_padding_core_gets_a_full_buffer() {
        let _l = globals();
        let stub = Stub::new("padded");
        let mut core = stub.load();
        fn calls(c: &Core) -> usize {
            unsafe { hook::<unsafe extern "C" fn() -> usize>(c, "stub_unserialize_calls")() }
        }
        fn last(c: &Core) -> usize {
            unsafe { hook::<unsafe extern "C" fn() -> usize>(c, "stub_last_unserialize_len")() }
        }
        let state = core.save_state().unwrap();
        assert_eq!(state.len(), 80);
        unsafe { hook::<unsafe extern "C" fn()>(&core, "stub_size_grows")() };
        assert_eq!(core.state_size(), Some(120));
        assert_eq!(core.load_state(&state), Err("wrong size (80 of 120 bytes)".into()), "an ordinary core refuses it");
        assert_eq!(calls(&core), 0);
        core.pad_short_states(40);
        assert_eq!(core.load_state(&state), Ok(()), "a state from the smaller machine loads");
        assert_eq!((calls(&core), last(&core)), (1, 120), "the core was given the full size");
        assert_eq!(core.load_state(&state[..40]), Ok(()), "the minimum itself");
        assert_eq!(last(&core), 120);
        for n in [0, 1, 8, 39] {
            assert!(core.load_state(&state[..n]).is_err(), "{n} bytes are under the minimum");
        }
        assert_eq!(calls(&core), 2, "the core never saw those");
        assert_eq!(core.load_state(&[state.as_slice(), &[0; 80]].concat()), Ok(()), "longer: for the core to judge");
        assert_eq!(last(&core), 160);
    }

    /// PPSSPP's `retro_serialize_size` is an upper bound, not the length of the state: 128 MiB until its renderer is up
    /// (and `retro_serialize` refuses then), later the measured state rounded up to 8 MiB (Bomberman: 41943040). The
    /// state written at quit is shorter than what the next start asks, so Continue was refused as "wrong size (41943040
    /// of 134217728 bytes)" on Android (Odin 2 Mini, 2026-11-11), and with a state that grew past a rounding step also
    /// on Linux. The policy both players apply (`apply_state_policy`) hands it over padded; a damaged state, a cut-off
    /// one and one without the core's header are still refused.
    #[test]
    fn a_core_with_an_upper_bound_size_continues_from_its_shorter_state() {
        let _l = globals();
        let hooks = |c: &Core| unsafe {
            (
                hook::<unsafe extern "C" fn()>(c, "stub_upper_bound"),
                hook::<unsafe extern "C" fn(usize)>(c, "stub_bound_size"),
                hook::<unsafe extern "C" fn() -> usize>(c, "stub_unserialize_calls"),
                hook::<unsafe extern "C" fn() -> usize>(c, "stub_last_unserialize_len"),
            )
        };
        const PLACEHOLDER: usize = 134_217_728;
        const MEASURED: usize = 41_943_040;
        // The session that quits: renderer up, 40 MiB of state, the game at frame 5.
        let writer = Stub::new("bound-writer");
        let w = writer.load();
        unsafe { hooks(&w).0() };
        assert_eq!(w.state_size(), Some(PLACEHOLDER));
        assert!(w.save_state().is_none(), "before the renderer is up the core can't save: Save & quit says so");
        for _ in 0..5 {
            w.run(0);
        }
        assert_eq!(w.state_size(), Some(MEASURED));
        let saved = w.save_state().expect("saves once the renderer is up");
        assert_eq!(saved.len(), MEASURED);
        assert_eq!(saved[8], 5);

        // The next start (Android: the core was run once for its picture info, no renderer yet) asks 128 MiB.
        let reader = Stub::new("bound-reader");
        let mut core = reader.load();
        let (upper, bound, calls, last) = hooks(&core);
        unsafe { upper() };
        assert_eq!(core.state_size(), Some(PLACEHOLDER));
        assert_eq!(core.load_state(&saved), Err(format!("wrong size ({MEASURED} of {PLACEHOLDER} bytes)")), "as it was");
        assert_eq!(unsafe { calls() }, 0);
        core.apply_state_policy("ppsspp");
        // Continue itself, from a file on the card, as the player starts it.
        let auto = crate::slots::auto_path(&reader.dir.join("Game"));
        crate::state_file::lay_out(&auto, &saved).unwrap();
        assert_eq!(resume_at(&mut core, &auto), Resume::Resumed, "Continue works from the shorter state");
        assert_eq!((unsafe { calls() }, unsafe { last() }), (1, PLACEHOLDER), "the core was given the whole size it asked");
        for _ in 0..3 {
            core.run(0);
        }
        assert_eq!(core.save_state().unwrap()[8], 6, "the game went on from frame 5 (applied once the renderer was up)");

        // What is wrong stays refused. Renderer up: the core judges what the player hands it.
        let calls_before = unsafe { calls() };
        for n in [0, 1, 8, 1000, (1 << 20) - 1] {
            assert!(core.load_state(&saved[..n]).is_err(), "{n} bytes are under the minimum");
        }
        assert_eq!(unsafe { calls() }, calls_before, "the core never saw those");
        let foreign = vec![0xABu8; 2 << 20];
        assert_eq!(core.load_state(&foreign), Err("the core refused it".to_string()), "no header of the core's");
        let mut damaged = saved.clone();
        damaged[0] ^= 0xFF;
        assert!(core.load_state(&damaged).is_err(), "a damaged header");
        // The state grew past a rounding step since it was written (Linux: asked after the renderer is up).
        unsafe { bound(MEASURED + (8 << 20)) };
        assert_eq!(core.load_state(&saved), Ok(()), "a 40 MiB state at a 48 MiB size loads padded");
        assert_eq!(unsafe { last() }, MEASURED + (8 << 20));
        // A core that is not on the list still takes only the exact size.
        let plain = Stub::new("bound-plain");
        let mut other = plain.load();
        let (u, _, _, _) = hooks(&other);
        unsafe { u() };
        other.apply_state_policy("snes9x");
        assert_eq!(other.load_state(&saved), Err(format!("wrong size ({MEASURED} of {PLACEHOLDER} bytes)")));
    }

    /// A RetroArch container ("RASTATE") whose MEM section claims more than the file holds would make Flycast read past its
    /// buffer, padding or not: refused before the core is called.
    #[test]
    fn a_rastate_with_a_section_longer_than_the_file_is_refused() {
        let _l = globals();
        let stub = Stub::new("rastate");
        let mut core = stub.load();
        fn calls(c: &Core) -> usize {
            unsafe { hook::<unsafe extern "C" fn() -> usize>(c, "stub_unserialize_calls")() }
        }
        let section = |name: &[u8; 4], claimed: u32, real: usize| {
            let mut v = b"RASTATE\x01".to_vec();
            v.extend_from_slice(name);
            v.extend_from_slice(&claimed.to_le_bytes());
            v.extend(std::iter::repeat_n(7u8, real));
            v
        };
        unsafe { hook::<unsafe extern "C" fn()>(&core, "stub_size_grows")() };
        core.pad_short_states(40);
        assert!(rastate_sections_fit(b"not a container"));
        assert!(rastate_sections_fit(&section(b"MEM ", 64, 64)));
        assert!(rastate_sections_fit(&[section(b"ACHV", 5, 8), section(b"MEM ", 40, 40)[8..].to_vec()].concat()), "an aligned section before MEM");
        assert!(!rastate_sections_fit(&section(b"MEM ", 65, 64)), "MEM claims more than the file holds");
        assert!(!rastate_sections_fit(&section(b"MEM ", u32::MAX, 64)));
        assert!(!rastate_sections_fit(&section(b"ACHV", 100, 64)), "a section before MEM runs off the end");
        assert!(!rastate_sections_fit(&section(b"ACHV", 4, 4)), "no MEM section");
        assert!(!rastate_sections_fit(b"RASTATE\x01"));
        assert_eq!(core.load_state(&section(b"MEM ", 1 << 20, 64)), Err("the state is damaged".into()));
        assert_eq!(calls(&core), 0, "the core never saw it");
        assert_eq!(core.load_state(&section(b"MEM ", 64, 64)), Ok(()), "a sound container goes in padded");
        assert_eq!(calls(&core), 1);
    }

    /// Flycast measures the size and writes in two stops: a state that grew in between is asked for again once.
    #[test]
    fn a_state_that_grew_since_the_size_was_asked_is_saved_after_all() {
        let _l = globals();
        let stub = Stub::new("grew");
        let core = stub.load();
        unsafe { hook::<unsafe extern "C" fn()>(&core, "stub_grows_after_asked")() };
        let state = core.save_state().expect("the second try has the new size");
        assert_eq!(state.len(), 120);
    }

    /// B16: the core's log lines are printf-style with any arguments (strings, doubles, more than six); a
    /// warning or error ends up in `last_error`, which the player may see.
    /// RetroAchievements reads memory through the map a core lends during SET_MEMORY_MAPS: kept as a copy, and the
    /// memory functions come along.
    #[test]
    fn a_memory_map_is_copied_and_achievements_are_supported() {
        let _g = globals();
        let stub = Stub::new("memmap");
        let core = stub.load();
        assert!(core.achievement_memory().descriptors.is_empty(), "no map yet");
        unsafe {
            assert!(hook::<unsafe extern "C" fn() -> bool>(&core, "stub_supports_achievements")());
            assert!(hook::<unsafe extern "C" fn() -> bool>(&core, "stub_memory_map")());
        }
        let mem = core.achievement_memory();
        let wram = unsafe { hook::<unsafe extern "C" fn() -> *mut c_void>(&core, "stub_wram")() } as usize;
        assert_eq!(mem.descriptors.len(), 2);
        assert_eq!((mem.descriptors[0].ptr, mem.descriptors[0].len, mem.descriptors[0].start), (wram, 0x400, 0));
        assert_eq!((mem.descriptors[1].ptr, mem.descriptors[1].start, mem.descriptors[1].addrspace), (wram + 0x400, 0x6000, 0));
        assert_eq!(unsafe { CStr::from_ptr(mem.descriptors[0].addrspace as *const c_char) }.to_str(), Ok("W"));
        let (data, size) = (mem.data.expect("retro_get_memory_data"), mem.size.expect("retro_get_memory_size"));
        assert_eq!(unsafe { (data(2) as usize, size(2), size(0)) }, (wram, 0x800, 0));
        drop(core);
        assert!(Stub::new("memmap2").load().achievement_memory().descriptors.is_empty(), "a new game starts without the old map");
    }

    #[test]
    fn log_lines_are_formatted_with_all_their_arguments() {
        let _l = globals();
        let stub = Stub::new("log");
        let _core = stub.load();
        let last = || SHARED.with_borrow(|s| s.last_error.clone());
        unsafe {
            let log: unsafe extern "C" fn(c_uint, *const c_char) = hook(&_core, "stub_log");
            log(3, std::ptr::null());
            assert_eq!(last(), "text 1 2.50 3 4 5 6 seventh|");
            let long = CString::new("x".repeat(2000)).unwrap();
            log(2, long.as_ptr());
            assert_eq!(last(), "x".repeat(511), "cut to the buffer");
            log(1, c"just info".as_ptr());
            assert_eq!(last(), "x".repeat(511), "info lines are no errors");
        }
    }
}

/// A step of pocket-core's start for its first-frame log line (`startup::mark`); the Android player's library has no
/// `startup` module and keeps no such line.
fn start_mark(label: &'static str) {
    #[cfg(not(all(target_os = "android", not(feature = "handheld"))))]
    crate::startup::mark(label);
    #[cfg(all(target_os = "android", not(feature = "handheld")))]
    let _ = label;
}
